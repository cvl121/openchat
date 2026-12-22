//! A sync: one pass over the conversations and the documents that brings the index in line
//! with them. The worker thread runs it (`worker.rs`); nothing else does.
//!
//! A pass first takes out of the index every source whose file is gone, then goes through the
//! files in order (conversations, then documents, each by name) and indexes the ones that
//! have changed (`indexing.rs`). It holds the index for one file at a time and lets waiting
//! callers in between files (`state.rs` says how), so a first pass over a long history does
//! not hold up a send.

use crate::database::{forget, source_names};
use crate::error::{IndexError, IndexResult};
use crate::files::{is_chat_file, list_files};
use crate::indexing::{index_chat, index_document};
use crate::kind::Kind;
use crate::state::Inner;
use openchat_core::document_types::is_document_file;
use openchat_core::sync::lock;
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};

impl Inner {
    /// One pass over the files: how many were indexed. A file that cannot be indexed,
    /// whatever the reason, is written to the log and passed over. The pass itself fails only
    /// in its first step (opening the index and taking out the files that are gone), or when
    /// `stop` is set (then with "Memory was closed").
    fn run_sync(&self, stop: &AtomicBool) -> IndexResult<usize> {
        let (chats, documents) = {
            let mut db = lock(&self.db);
            if stop.load(Ordering::SeqCst) {
                return Err(IndexError::closed());
            }
            let conn = self.database(&mut db)?;
            let chats = list_files(&self.data.assistant_chats_dir(), is_chat_file);
            let documents = list_files(&self.data.documents_dir(), is_document_file);
            // Files that are gone take their passages with them
            for (kind, present) in [(Kind::Chat, &chats), (Kind::Doc, &documents)] {
                let names: HashSet<&str> = present.iter().map(|listed| listed.file.as_str()).collect();
                let known: Vec<String> = source_names(conn, kind)?;
                for name in known.iter().filter(|name| !names.contains(name.as_str())) {
                    forget(conn, kind, name)?;
                }
            }
            (chats, documents)
        };
        let mut changed = 0;
        let files = chats.iter().map(|listed| (true, listed)).chain(documents.iter().map(|listed| (false, listed)));
        for (is_chat, listed) in files {
            // One file at a time, the index free in between: a first run over
            // a long history must not hold up a search or a status request
            self.give_way(stop);
            let mut db = lock(&self.db);
            if stop.load(Ordering::SeqCst) {
                return Err(IndexError::closed());
            }
            let indexed = self.database(&mut db).and_then(|conn| {
                if is_chat {
                    index_chat(conn, &self.data, &listed.file, listed.stat)
                } else {
                    index_document(conn, &self.data, &listed.file, listed.stat)
                }
            });
            match indexed {
                Ok(true) => changed += 1,
                Ok(false) => {}
                Err(err) => eprintln!("[memory] could not index {}: {err}", listed.file),
            }
        }
        Ok(changed)
    }

    /// A sync, after throwing the index away when `wipe` says so (a rebuild). Returns how
    /// many files were indexed.
    pub(crate) fn run(&self, wipe: bool, stop: &AtomicBool) -> IndexResult<usize> {
        if wipe {
            self.wipe()?;
        }
        match self.run_sync(stop) {
            Err(fail) if fail.corrupt => {
                // Runtime corruption (e.g. damaged FTS5/leaf page): drop and rebuild once
                self.wipe()?;
                self.run_sync(stop)
            }
            other => other,
        }
    }
}
