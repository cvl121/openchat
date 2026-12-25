//! Local recall: a full-text index over the user's conversations and a small
//! library of documents, searched before a message is sent so the model can be
//! handed the passages that bear on the question, whichever provider answers it.
//!
//! The index is derived data. The conversations (`chats/Assistant/*.jsonl`) and
//! the files under `documents/` are the truth; `index/memory.db` can be deleted at
//! any time and is rebuilt from them. Nothing is stored only in the index, and
//! nothing in this crate talks to the network.
//!
//! Retrieval is lexical: SQLite FTS5 ranked by BM25, from the SQLite compiled
//! into the app, so there is no model to download and no embedding. Words are
//! matched without regard to case or accents, and English ones by their stem
//! ("migrations" finds "migration"). Text in scripts written without spaces
//! (Japanese, Chinese, Thai) is indexed character by character and searched by
//! phrase (`text.rs` says how).
//!
//! Everything goes through one [`Memory`], built for one data folder and shared
//! as `Arc<Memory>`. Its calls block: the app makes them from blocking threads.
//! Syncing runs on a thread the `Memory` owns, so that [`Memory::schedule_sync`]
//! returns at once and [`Memory::recall`] can stop waiting for a long catch-up
//! and search what there is.
//!
//! # Privacy and safety rules
//!
//! What a search returns is put into the prompt by the page and sent to the provider with the
//! user's message. Text from one conversation reaches the provider while the user is in
//! another, so:
//!
//! - **Recall is off until the user turns it on.** The setting is `memory.enabled`, with
//!   `memory.conversations` and `memory.documents` for what to search; it is off in the
//!   default settings (`openchat-store`). This crate does not read the settings. The switch
//!   is checked in the page: `recallPassages` in `src/renderer/js/views/chat/prompt.js` asks
//!   for nothing while recall is off. The command the page calls, `memory_search` in
//!   `src-tauri/src/commands/recall.rs`, does not check it: it runs [`Memory::recall`] with the
//!   options it is given. On the Rust side the setting is read in two places only, both about
//!   when to index and neither about searching: at startup (`src-tauri/src/lib.rs`) and after
//!   a data-folder import (`src-tauri/src/commands/storage.rs`), a sync is scheduled only when
//!   recall is on.
//! - **Nothing is used from a file that has changed since it was indexed** (other than a
//!   conversation that has only grown). What the index holds of such a file may be text the
//!   user has edited or deleted since. [`Memory::recall`] brings the index up to date before
//!   it searches, and the search itself checks every file it is about to return something
//!   from (`files::source_is_current`), so the rule holds when the sync did not finish in
//!   time or failed.
//! - **A deleted conversation or document leaves the index in the same step.** The app calls
//!   [`Memory::forget_chat`] when it deletes a conversation; [`Memory::remove_document`] does
//!   both itself. A file removed behind the app's back is dropped by the next sync, and by a
//!   search that comes upon it first.
//! - **Only this app's conversations are read**: `chats/Assistant/`, never another folder
//!   under `chats/`.
//!
//! # Words used in this crate
//!
//! - **Conversation, chat.** The interface and these comments say "conversation". "Chat" is
//!   the same thing where a name is fixed: the folder `chats/`, the kind `"chat"` in the index
//!   and in what the page receives, and identifiers that follow them (`index_chat`,
//!   `forget_chat`).
//! - **Document, doc.** A text file of the library, under `documents/`. `"doc"` is its kind
//!   in the index and in what the page receives.
//! - **Source.** One indexed file, a conversation or a document: a row of the table `sources`.
//!   Its **kind** says which of the two it is.
//! - **Ref.** A source's file name within its folder. It is the column `sources.ref` and the
//!   field `ref` of a hit as the page receives it; in Rust the field is called `file`.
//! - **Chunk.** A piece of text of about 1200 characters at most (`chunking.rs`): the unit
//!   that is indexed. A short message is one chunk, a long one several.
//! - **Passage.** A chunk in the index, with what it takes to find it again: a row of the
//!   table `chunks`. It is also what a search returns ([`Hit`]), and what the settings count
//!   ([`Status::passages`]).
//! - **`seq`.** Where a passage is from. In a conversation: the message's index among the
//!   messages of its file, counted from 0 as the store counts them, which is how the page
//!   finds the message. In a document: the number of the piece.
//! - **`part`.** Which chunk of its message a passage is, from 0. Passages with the same
//!   `seq` are the parts of one long message.
//! - **`lead`.** A reply is indexed with the question it answers in front of it, so that a
//!   search for the subject finds the answer. `lead` is where the reply's own text starts in
//!   that stored text, in UTF-16 code units; 0 when there is no question in front.
//! - **`tail`.** The last 64 bytes of what was indexed of a conversation file, in hex. With
//!   the indexed size it tells a file that has only grown from one that was rewritten.
//! - **Term.** A word of the question that is searched for (`text::query_terms`).
//! - **Sync, rebuild.** A sync is one pass over the files that indexes what changed. A rebuild
//!   deletes the index first.
//!
//! # The modules
//!
//! The public face:
//! - this file: [`Memory`], every call the app makes, and [`Status`].
//! - `options`: [`SearchOptions`], what a search is asked for, as the page sends it.
//! - `hit`: [`Hit`], what a search returns, as the page receives it.
//! - `documents`: the document library (list, add, remove) and its types.
//!
//! Keeping the index up to date:
//! - `worker`: the thread that syncs; how a call asks it for a sync and waits for the answer.
//! - `sync_pass`: one pass over the files.
//! - `indexing`: bringing the passages of one conversation or one document up to date.
//! - `files`: listing the files, and telling whether one has changed since it was indexed.
//! - `chat_file`: reading a conversation file into messages.
//! - `chunking`: cutting a text into chunks.
//!
//! Searching:
//! - `search`: which passages bear on a question (the relevance gate around BM25).
//! - `text`: words: how text is split for the index, and which words of a question count.
//!
//! Underneath:
//! - `database`: the index file, its schema, and every SQL statement.
//! - `state`: what `Memory` and its worker share, and the rules for the two locks.
//! - `kind`: conversation or document.
//! - `error`: a failure inside the index, and whether it means the file is damaged.

mod chat_file;
mod chunking;
mod database;
mod documents;
mod error;
mod files;
mod hit;
mod indexing;
mod kind;
mod options;
mod search;
mod state;
mod sync_pass;
mod text;
mod worker;

pub use documents::{AddedDocument, DocumentInfo, document_extensions};
pub use hit::{Context, Hit};
pub use options::{Exclude, SearchOptions};

use database::{count_passages, count_sources};
use kind::Kind;
use openchat_core::data_folder::listed_child;
use openchat_core::{DataFolder, Result};
use serde::Serialize;
use state::Inner;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

/// How long a send waits for the index to catch up, at most. Only a first run over a long
/// history needs more.
const CATCH_UP: Duration = Duration::from_millis(1500);

/// What the index holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Status {
    /// How many conversations are indexed.
    pub conversations: i64,
    /// How many documents are indexed.
    pub documents: i64,
    /// How many passages the two hold together.
    pub passages: i64,
    /// A sync is under way.
    pub indexing: bool,
}

/// Recall over one data folder. `Send + Sync`: share it as `Arc<Memory>`.
pub struct Memory {
    inner: Arc<Inner>,
}

impl Memory {
    /// Recall over `data`. Nothing is opened, read or started until it is used.
    pub fn new(data: DataFolder) -> Self {
        Self { inner: Arc::new(Inner::new(data)) }
    }

    /// Release the index file and end the syncing thread (quit, tests). A
    /// sync under way stops after the file it is on, and whoever waits for it
    /// is told it did not finish. Both come back on the next use.
    pub fn close(&self) {
        self.stop_worker();
        self.inner.close_database();
    }

    // -----------------------------------------------------------------------
    // Keeping the index up to date

    /// Bring the index in line with the files on disk, and say how many files
    /// were indexed. Cheap when nothing changed (one stat per file). Calls
    /// made while a run is under way are folded into one follow-up run.
    pub fn sync_index(&self) -> Result<usize> {
        let ticket = self.ask(false);
        Ok(self.wait(ticket, None).unwrap_or(Ok(0))?)
    }

    /// Sync in `delay` from now, off the path of whatever asked (the start of
    /// the app, an import). Returns at once; a call replaces the one before it.
    pub fn schedule_sync(&self, delay: Duration) {
        self.schedule(delay);
    }

    /// Throw the index away and build it again from the files. Returns what it holds then.
    pub fn rebuild_index(&self) -> Result<Status> {
        let ticket = self.ask(true);
        self.wait(ticket, None).unwrap_or(Ok(0))?;
        self.status()
    }

    /// Drop a deleted conversation from the index at once: it must not be recalled again.
    /// `file` is its name in `chats/Assistant/`; one that is not indexed is not an error.
    pub fn forget_chat(&self, file: &str) -> Result<()> {
        let full = listed_child(&self.inner.data.assistant_chats_dir(), file)?;
        let name = full.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        Ok(self.inner.forget(Kind::Chat, &name)?)
    }

    /// How much the index holds, and whether a sync is under way (or has been asked for and is
    /// about to be). Makes no index when there is none: the counts are zero then.
    pub fn status(&self) -> Result<Status> {
        let indexing = self.inner.is_indexing();
        let mut db = self.inner.lock_db();
        // Looking at the numbers must not create an index nobody asked for
        if !self.inner.has_index(&db) {
            return Ok(Status { conversations: 0, documents: 0, passages: 0, indexing });
        }
        let conn = self.inner.database(&mut db)?;
        Ok(Status {
            conversations: count_sources(conn, Kind::Chat)?,
            documents: count_sources(conn, Kind::Doc)?,
            passages: count_passages(conn)?,
            indexing,
        })
    }

    // -----------------------------------------------------------------------
    // Documents

    /// The documents of the library, by name: every document file in `documents/`, indexed
    /// yet or not. Makes no index when there is none.
    pub fn list_documents(&self) -> Result<Vec<DocumentInfo>> {
        self.inner.list_documents()
    }

    /// Copy a text file into the document library and index it. The copy is the
    /// library's own: later changes to the original are not followed.
    ///
    /// `source` is the file to copy, anywhere on disk. The copy keeps its name, made safe
    /// for a file name, without a leading dot (a file that starts with one would not be
    /// listed), and numbered when the library has a document of that name: "notes (2).md".
    /// Fails, with a message for the user, when the file is not of a text format the library
    /// takes, is larger than 5 MB, or holds a NUL byte in its first 8192 bytes.
    pub fn add_document(&self, source: &Path) -> Result<AddedDocument> {
        self.inner.add_document(source)
    }

    /// Take a document out of the library (to the trash) and out of the index. `file` is its
    /// name in `documents/`; fails when the name leads out of that folder. Always `true`
    /// otherwise, also when there was no such document.
    pub fn remove_document(&self, file: &str) -> Result<bool> {
        self.inner.remove_document(file)
    }

    // -----------------------------------------------------------------------
    // Search

    /// `search` on an index that has caught up with the files: a reply that has just
    /// landed is found, and a message that was just deleted is not. When catching up
    /// takes longer than 1.5 seconds it goes on in the background and the search runs
    /// on what there is; `search` itself leaves out whatever has changed since.
    ///
    /// This is the call behind the page's search. It does not ask whether the user has turned
    /// recall on: the page does, before it calls (see the crate's documentation).
    pub fn recall(&self, options: &SearchOptions) -> Result<Vec<Hit>> {
        self.recall_within(options, CATCH_UP)
    }

    /// `recall`, waiting for the index to catch up for `wait` at most. A sync that fails is
    /// written to the log and the search runs all the same; an index found damaged by the
    /// search is rebuilt, once, and searched again. Public so that the wait can be tested.
    pub fn recall_within(&self, options: &SearchOptions, wait: Duration) -> Result<Vec<Hit>> {
        let ticket = self.ask(false);
        if let Some(Err(err)) = self.wait(ticket, Some(wait)) {
            eprintln!("[memory] sync failed: {err}");
        }
        match self.inner.search(options) {
            Err(fail) if fail.corrupt => {
                // Runtime corruption on a leaf/FTS page: rebuild the derived index once
                self.rebuild_index()?;
                Ok(self.inner.search(options)?)
            }
            other => Ok(other?),
        }
    }

    /// Passages that bear on `options.query`, best first. `Hit::file` is the
    /// conversation or document file; `seq` the message index (or the passage
    /// number in a document); `context` the other half of a conversation hit
    /// (shortened): the question a reply answered, or the start of the reply
    /// to a question. `options.exclude` leaves out messages of one
    /// conversation from an index on: the ones the prompt already carries.
    ///
    /// Nothing is returned from a file that has changed since it was indexed
    /// (other than a conversation that has only grown): what the index holds
    /// of it may be text the user has since edited or deleted.
    ///
    /// The index is searched as it is, without a sync first, and none is made when there is
    /// none. The app calls `recall`; this half of it is public so that it can be tested alone.
    pub fn search(&self, options: &SearchOptions) -> Result<Vec<Hit>> {
        Ok(self.inner.search(options)?)
    }
}

impl Drop for Memory {
    fn drop(&mut self) {
        self.close();
    }
}

// The app keeps one `Arc<Memory>` and calls it from any thread
const _: fn() = || {
    fn shared<T: Send + Sync>() {}
    shared::<Memory>();
};
