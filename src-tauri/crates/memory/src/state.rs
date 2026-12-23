//! What a `Memory` and its worker thread share: the data folder, the open index file, and
//! the queue of requests to the worker.
//!
//! # The two locks
//!
//! - `jobs` guards the queue (`worker.rs` is the only module that takes it).
//! - `db` guards the connection to the index file. Whoever reads or writes the index holds it
//!   for as long as that takes; there is one connection, so nothing ever happens to the index
//!   from two threads at once.
//!
//! No code holds both at the same time. The worker lets go of `jobs` before it starts a pass
//! and takes it again after, and every other caller is done with `jobs` before it asks for
//! `db`. So there is no order between them to get wrong.
//!
//! # Who gets `db`
//!
//! The worker holds `db` for one file at a time and lets go of it between files. That alone
//! would not let anyone else in, because a thread that releases a mutex and asks for it again
//! usually gets it back. So every caller other than the worker takes the lock through
//! [`Inner::lock_db`], which counts it as waiting, and the worker calls [`Inner::give_way`]
//! before each file and holds off while that count is not zero. The worker itself takes the
//! lock directly (`lock(&inner.db)`), never through `lock_db`: the count is of the callers it
//! has to let in first, and it is not one of them.

use crate::database::{db_path, forget, open_database, remove_database_files};
use crate::error::{IndexError, IndexResult};
use crate::hit::Hit;
use crate::kind::Kind;
use crate::options::SearchOptions;
use crate::search;
use crate::worker::Jobs;
use openchat_core::DataFolder;
use openchat_core::sync::lock;
use rusqlite::Connection;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard};
use std::thread;
use std::time::Duration;

/// The state behind a `Memory`, which its worker thread holds too.
pub(crate) struct Inner {
    /// The data folder this index is of.
    pub data: DataFolder,
    /// The index file, open from its first use until `close`.
    pub db: Mutex<Option<Connection>>,
    /// Callers waiting for `db` while a sync has it.
    pub waiting: AtomicUsize,
    /// What has been asked of the worker, and what it has answered.
    pub jobs: Mutex<Jobs>,
    /// Signalled whenever `jobs` changes.
    pub changed: Condvar,
}

impl Inner {
    /// The state for `data`: no index open, nothing asked for, no worker.
    pub fn new(data: DataFolder) -> Self {
        Self { data, db: Mutex::new(None), waiting: AtomicUsize::new(0), jobs: Mutex::default(), changed: Condvar::new() }
    }

    /// The index, for a caller that is not the worker: the worker, between
    /// two files, lets such a caller go first (see `give_way`).
    pub fn lock_db(&self) -> MutexGuard<'_, Option<Connection>> {
        self.waiting.fetch_add(1, Ordering::SeqCst);
        let db = lock(&self.db);
        self.waiting.fetch_sub(1, Ordering::SeqCst);
        db
    }

    /// Let callers that wait for the index have it before the next file is
    /// indexed: a first run over a long history must not stall a send. (A
    /// mutex alone would not do it: the thread that lets go of one and asks
    /// for it again usually gets it back.)
    pub fn give_way(&self, stop: &AtomicBool) {
        while self.waiting.load(Ordering::SeqCst) > 0 && !stop.load(Ordering::SeqCst) {
            thread::sleep(Duration::from_micros(200));
        }
    }

    /// Whether there is an index at all, open (`slot`) or on disk. A call that only looks
    /// something up, or takes something out, asks this first and does nothing when there is
    /// none: it must not create an index nobody asked for.
    pub fn has_index(&self, slot: &Option<Connection>) -> bool {
        slot.is_some() || db_path(&self.data).exists()
    }

    /// The open index in `slot`, opened (and made, or made again) if it is not.
    pub fn database<'a>(&self, slot: &'a mut Option<Connection>) -> IndexResult<&'a Connection> {
        if slot.is_none() {
            *slot = Some(open_database(&self.data)?);
        }
        slot.as_ref().ok_or_else(IndexError::closed)
    }

    /// Close the index file. It is opened again at its next use.
    pub fn close_database(&self) {
        *lock(&self.db) = None;
    }

    /// Close the index and delete its files.
    pub fn wipe(&self) -> IndexResult<()> {
        let mut db = lock(&self.db);
        *db = None;
        remove_database_files(&self.data)
    }

    /// Take the source of this kind and file name out of the index, with its passages.
    pub fn forget(&self, kind: Kind, name: &str) -> IndexResult<()> {
        let mut db = self.lock_db();
        if !self.has_index(&db) {
            return Ok(());
        }
        forget(self.database(&mut db)?, kind, name)
    }

    /// `search::search` on the index as it is, without bringing it up to date first. Empty,
    /// and no index is opened or made, when the options name nothing to search for or nowhere
    /// to search.
    pub fn search(&self, options: &SearchOptions) -> IndexResult<Vec<Hit>> {
        let (kinds, terms) = search::scope(options);
        if kinds.is_empty() || terms.is_empty() {
            return Ok(Vec::new());
        }
        let mut db = self.lock_db();
        if !self.has_index(&db) {
            return Ok(Vec::new());
        }
        search::search(self.database(&mut db)?, &self.data, options, &kinds, &terms)
    }
}
