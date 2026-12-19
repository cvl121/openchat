//! Local recall: a full-text index over the user's conversations and a small
//! library of documents, searched on every send so the model can be handed the
//! passages that bear on the question, whichever provider answers it.
//!
//! The index is derived data. The conversations (chats/Assistant/*.jsonl) and
//! the files under documents/ are the truth; index/memory.db can be deleted at
//! any time and is rebuilt from them. Nothing here talks to the network.
//!
//! Retrieval is lexical: SQLite FTS5 ranked by BM25, from the SQLite compiled
//! into the app, so there is no model to download. Words are matched without
//! regard to case or accents, and English ones by their stem ("migrations"
//! finds "migration"). Text in scripts written without spaces (Japanese,
//! Chinese, Thai) is indexed character by character and searched by phrase
//! (text.rs says how, and where that differs from the JavaScript app).
//!
//! This is the Rust twin of src/main/memory.js. What that module kept at
//! module level (the database handle, the sync under way, the timer) is in one
//! `Memory`, built for one data folder and shared as `Arc<Memory>`. Its calls
//! block: they are made from blocking threads. Syncing runs on a thread the
//! `Memory` owns, so that `schedule_sync` returns at once and `recall` can
//! stop waiting for a long catch-up and search what there is.

mod database;
mod indexing;
mod search;
mod text;

pub use search::{Context, Exclude, Hit, SearchOptions};
pub use text::{CHUNK_CHARS, ChatMessage, ParsedChat, Role, chunk_text, index_text, parse_chat_lines, query_terms, segment_text, tokens};

use database::{Fail, Outcome, db_path, open_database, remove_database_files};
use indexing::{Stat, index_chat, index_document, is_chat_file, list_files};
use openchat_core::data_folder::{listed_child, safe_child};
use openchat_core::document_types::is_document_file;
use openchat_core::filenames::sanitize_filename;
use openchat_core::text::fold_text;
use openchat_core::{DataFolder, Result, t};
use rusqlite::Connection;
use serde::Serialize;
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::io::Write;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const MAX_DOCUMENT_BYTES: u64 = 5 * 1024 * 1024;

/// How long `schedule_sync` waits when its caller has no reason for another delay.
pub const SYNC_DELAY: Duration = Duration::from_millis(1500);

/// How long a send waits for the index to catch up, at most. Only a first run over a long history needs more.
pub const CATCH_UP: Duration = Duration::from_millis(1500);

/// File-dialog filter for the document picker.
pub fn document_extensions() -> Vec<String> {
    openchat_core::document_types::document_extensions().iter().map(|extension| (*extension).to_owned()).collect()
}

/// What the index holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Status {
    pub conversations: i64,
    pub documents: i64,
    pub passages: i64,
    /// A sync is under way.
    pub indexing: bool,
}

/// A document of the library.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DocumentInfo {
    pub file: String,
    pub size: i64,
    /// Milliseconds since 1970.
    pub mtime: f64,
    /// How many passages of it are indexed.
    pub passages: i64,
}

/// What `add_document` made: the name the document has in the library.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AddedDocument {
    pub file: String,
}

/// A lock that a panic elsewhere does not take away: what it guards is
/// either whole or replaced at the next use.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn closed() -> Fail {
    Fail { message: "Memory was closed".to_owned(), corrupt: false }
}

/// The thread that syncs, and the flag that tells it to end.
struct Worker {
    handle: JoinHandle<()>,
    stop: Arc<AtomicBool>,
}

/// What has been asked of the worker, and what it has answered.
#[derive(Default)]
struct Jobs {
    /// Calls for a sync so far, and how many of them a finished run has answered.
    requested: u64,
    served: u64,
    /// The same for rebuilds.
    rebuilds: u64,
    rebuilds_served: u64,
    /// A sync is under way.
    running: bool,
    /// When the scheduled sync is to start.
    due: Option<Instant>,
    /// The timer asked for the run: nobody waits for it, so its failure is logged.
    timed: bool,
    /// How the last few runs went, oldest first.
    answers: VecDeque<Answer>,
    worker: Option<Worker>,
}

/// How a run went, and which calls it answers: those up to these numbers.
struct Answer {
    served: u64,
    rebuilds_served: u64,
    outcome: Outcome<usize>,
}

impl Jobs {
    /// Everything asked for so far, a rebuild included, is answered with `outcome`.
    fn answer_all(&mut self, outcome: Outcome<usize>) {
        self.served = self.requested;
        self.rebuilds_served = self.rebuilds;
        self.answer(outcome);
    }

    /// Note how the run went that brought `served` and `rebuilds_served` to where they are.
    fn answer(&mut self, outcome: Outcome<usize>) {
        // A caller reads its answer as soon as it wakes: a few are plenty to keep
        if self.answers.len() >= 16 {
            self.answers.pop_front();
        }
        self.answers.push_back(Answer { served: self.served, rebuilds_served: self.rebuilds_served, outcome });
    }

    /// The outcome of the run that answered `ticket`, once there is one.
    fn answer_to(&self, ticket: Ticket) -> Option<Outcome<usize>> {
        let (answered, by) = match ticket {
            Ticket::Sync(number) => (self.served >= number, self.answers.iter().find(|answer| answer.served >= number)),
            Ticket::Rebuild(number) => {
                (self.rebuilds_served >= number, self.answers.iter().find(|answer| answer.rebuilds_served >= number))
            }
        };
        answered.then(|| by.map_or(Ok(0), |answer| answer.outcome.clone()))
    }
}

struct Inner {
    data: DataFolder,
    /// The index file, open from its first use until `close`.
    db: Mutex<Option<Connection>>,
    /// Callers waiting for `db` while a sync has it.
    waiting: AtomicUsize,
    jobs: Mutex<Jobs>,
    /// Signalled whenever `jobs` changes.
    changed: Condvar,
}

/// A request made of the worker, to wait for.
#[derive(Clone, Copy)]
enum Ticket {
    Sync(u64),
    Rebuild(u64),
}

/// Recall over one data folder. `Send + Sync`: share it as `Arc<Memory>`.
pub struct Memory {
    inner: Arc<Inner>,
}

impl Memory {
    /// Recall over `data`. Nothing is opened, read or started until it is used.
    pub fn new(data: DataFolder) -> Self {
        Self {
            inner: Arc::new(Inner {
                data,
                db: Mutex::new(None),
                waiting: AtomicUsize::new(0),
                jobs: Mutex::default(),
                changed: Condvar::new(),
            }),
        }
    }

    /// The data folder this index is of.
    pub fn data(&self) -> &DataFolder {
        &self.inner.data
    }

    /// Release the index file and end the syncing thread (quit, tests). A
    /// sync under way stops after the file it is on, and whoever waits for it
    /// is told it did not finish. Both come back on the next use.
    pub fn close(&self) {
        let worker = {
            let mut jobs = lock(&self.inner.jobs);
            let worker = jobs.worker.take();
            if let Some(worker) = &worker {
                worker.stop.store(true, Ordering::SeqCst);
            }
            // Whoever waits for a run is answered here: the worker, once told to stop, answers nobody
            if jobs.running || jobs.requested > jobs.served || jobs.rebuilds > jobs.rebuilds_served {
                jobs.answer_all(Err(closed()));
            }
            jobs.running = false;
            jobs.due = None;
            jobs.timed = false;
            self.inner.changed.notify_all();
            worker
        };
        if let Some(worker) = worker {
            let _ = worker.handle.join();
        }
        *lock(&self.inner.db) = None;
    }

    /// Drop a deleted conversation from the index at once: it must not be recalled again.
    pub fn forget_chat(&self, file: &str) -> Result<()> {
        Ok(self.inner.forget("chat", file)?)
    }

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
        let mut jobs = lock(&self.inner.jobs);
        jobs.due = Some(Instant::now() + delay);
        self.ensure_worker(&mut jobs);
        self.inner.changed.notify_all();
    }

    /// Throw the index away and build it again from the files.
    pub fn rebuild_index(&self) -> Result<Status> {
        let ticket = self.ask(true);
        self.wait(ticket, None).unwrap_or(Ok(0))?;
        self.status()
    }

    /// How much the index holds, and whether a sync is under way (or has been asked for and is about to be).
    pub fn status(&self) -> Result<Status> {
        let indexing = {
            let jobs = lock(&self.inner.jobs);
            jobs.running || jobs.requested > jobs.served || jobs.rebuilds > jobs.rebuilds_served
        };
        let mut db = self.inner.lock_db();
        // Looking at the numbers must not create an index nobody asked for
        if db.is_none() && !db_path(&self.inner.data).exists() {
            return Ok(Status { conversations: 0, documents: 0, passages: 0, indexing });
        }
        let conn = self.inner.database(&mut db)?;
        let count = |sql: &str| -> Outcome<i64> { Ok(conn.query_row(sql, [], |row| row.get(0))?) };
        Ok(Status {
            conversations: count("SELECT COUNT(*) n FROM sources WHERE kind = 'chat'")?,
            documents: count("SELECT COUNT(*) n FROM sources WHERE kind = 'doc'")?,
            passages: count("SELECT COUNT(*) n FROM chunks")?,
            indexing,
        })
    }

    // -----------------------------------------------------------------------
    // Documents

    /// The documents of the library, by name.
    pub fn list_documents(&self) -> Result<Vec<DocumentInfo>> {
        let mut indexed: HashMap<String, i64> = HashMap::new();
        {
            let mut db = self.inner.lock_db();
            if db.is_some() || db_path(&self.inner.data).exists() {
                let conn = self.inner.database(&mut db)?;
                let rows = (|| -> Outcome<Vec<(String, i64)>> {
                    let found = conn
                        .prepare("SELECT s.ref, COUNT(c.id) n FROM sources s LEFT JOIN chunks c ON c.source_id = s.id WHERE s.kind = 'doc' GROUP BY s.id")?
                        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
                        .collect::<rusqlite::Result<_>>()?;
                    Ok(found)
                })()?;
                indexed.extend(rows);
            }
        }
        let mut documents: Vec<DocumentInfo> = list_files(&self.inner.data.documents_dir(), is_document_file)
            .into_iter()
            .map(|listed| DocumentInfo {
                passages: indexed.get(&listed.file).copied().unwrap_or(0),
                file: listed.file,
                size: listed.stat.size,
                mtime: listed.stat.mtime,
            })
            .collect();
        // Without regard to case or accents, as the JavaScript's localeCompare
        // sorts them; there is no collation table here to do the rest of what
        // that one does (punctuation before digits, scripts in their own order)
        documents.sort_by(|a, b| fold_text(&a.file).cmp(&fold_text(&b.file)).then_with(|| a.file.cmp(&b.file)));
        Ok(documents)
    }

    /// Copy a text file into the document library and index it. The copy is the
    /// library's own: later changes to the original are not followed.
    pub fn add_document(&self, source: &Path) -> Result<AddedDocument> {
        let data = &self.inner.data;
        // Leading dots are skipped by list_files() (so .DS_Store / AppleDouble stay
        // hidden), so normalize dotfile documents like .eslintrc.json before storing.
        let base = source.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        let sanitized = sanitize_filename(&base);
        let name = if sanitized.starts_with('.') { format!("_{}", sanitized.trim_start_matches('.')) } else { sanitized };
        let unsupported = || openchat_core::Error::new(t!("errors.documentUnsupported", name = name));
        if !is_document_file(&name) {
            return Err(unsupported());
        }
        let meta = fs::metadata(source)?;
        if !meta.is_file() {
            return Err(unsupported());
        }
        if meta.len() > MAX_DOCUMENT_BYTES {
            return Err(t!("errors.documentTooLarge", name = name, mb = MAX_DOCUMENT_BYTES / 1024 / 1024).into());
        }
        let buffer = fs::read(source)?;
        // A NUL byte means this is not text, whatever the extension says
        if buffer[..buffer.len().min(8192)].contains(&0) {
            return Err(unsupported());
        }
        let documents = data.documents_dir();
        fs::create_dir_all(&documents)?;
        // The file and its entry in the index are made in one step: a sync
        // that comes in between would take the file for one it does not know
        // and index it a second time
        let mut db = self.inner.lock_db();
        let file = free_document_name(&documents, &name);
        let dest = safe_child(&documents, &file)?;
        fs::OpenOptions::new().write(true).create_new(true).open(&dest)?.write_all(&buffer)?;
        let stat = Stat::of(&dest)?;
        let conn = self.inner.database(&mut db)?;
        index_document(conn, data, &file, stat)?;
        Ok(AddedDocument { file })
    }

    /// Take a document out of the library (to the trash) and out of the index.
    pub fn remove_document(&self, file: &str) -> Result<bool> {
        let full = listed_child(&self.inner.data.documents_dir(), file)?;
        if full.exists() {
            self.inner.data.remove_file(&full)?;
        }
        let name = full.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        self.inner.forget("doc", &name)?;
        Ok(true)
    }

    // -----------------------------------------------------------------------
    // Search

    /// `search` on an index that has caught up with the files: a reply that has just
    /// landed is found, and a message that was just deleted is not. When catching up
    /// takes longer than `CATCH_UP` it goes on in the background and the search runs
    /// on what there is; `search` itself leaves out whatever has changed since.
    pub fn recall(&self, options: &SearchOptions) -> Result<Vec<Hit>> {
        self.recall_within(options, CATCH_UP)
    }

    /// `recall`, waiting for the index to catch up for `wait` at most.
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
    pub fn search(&self, options: &SearchOptions) -> Result<Vec<Hit>> {
        Ok(self.inner.search(options)?)
    }

    // -----------------------------------------------------------------------
    // The worker

    /// Ask the worker for a sync (or a rebuild), starting it if need be.
    fn ask(&self, rebuild: bool) -> Ticket {
        let mut jobs = lock(&self.inner.jobs);
        let ticket = if rebuild {
            // A rebuild syncs everything anyway
            jobs.due = None;
            jobs.rebuilds += 1;
            Ticket::Rebuild(jobs.rebuilds)
        } else {
            jobs.requested += 1;
            Ticket::Sync(jobs.requested)
        };
        self.ensure_worker(&mut jobs);
        self.inner.changed.notify_all();
        ticket
    }

    /// Wait until the worker has answered `ticket`, for `limit` at most. None
    /// when it has not by then: the run goes on in the background.
    fn wait(&self, ticket: Ticket, limit: Option<Duration>) -> Option<Outcome<usize>> {
        let deadline = limit.map(|limit| Instant::now() + limit);
        let mut jobs = lock(&self.inner.jobs);
        loop {
            if let Some(outcome) = jobs.answer_to(ticket) {
                return Some(outcome);
            }
            jobs = match deadline {
                None => self.inner.changed.wait(jobs).unwrap_or_else(PoisonError::into_inner),
                Some(deadline) => {
                    let left = deadline.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        return None;
                    }
                    self.inner.changed.wait_timeout(jobs, left).unwrap_or_else(PoisonError::into_inner).0
                }
            };
        }
    }

    fn ensure_worker(&self, jobs: &mut Jobs) {
        if jobs.worker.as_ref().is_some_and(|worker| !worker.handle.is_finished()) {
            return;
        }
        let stop = Arc::new(AtomicBool::new(false));
        let (inner, flag) = (self.inner.clone(), stop.clone());
        match thread::Builder::new().name("openchat-memory".to_owned()).spawn(move || work(&inner, &flag)) {
            Ok(handle) => jobs.worker = Some(Worker { handle, stop }),
            Err(err) => {
                // Nobody will run what was asked for: say so instead of letting the callers wait
                jobs.answer_all(Err(Fail::new(err.to_string())));
                jobs.due = None;
            }
        }
    }
}

impl Drop for Memory {
    fn drop(&mut self) {
        self.close();
    }
}

/// A name not yet taken in the documents folder: "notes.md", "notes (2).md", …
fn free_document_name(documents: &Path, name: &str) -> String {
    let (stem, ext) = name.rfind('.').map_or((name, ""), |dot| name.split_at(dot));
    let mut candidate = name.to_owned();
    let mut n = 2;
    while documents.join(&candidate).exists() {
        candidate = format!("{stem} ({n}){ext}");
        n += 1;
    }
    candidate
}

impl Inner {
    /// The index, for a caller that is not the worker: the worker, between
    /// two files, lets such a caller go first (see `give_way`).
    fn lock_db(&self) -> MutexGuard<'_, Option<Connection>> {
        self.waiting.fetch_add(1, Ordering::SeqCst);
        let db = lock(&self.db);
        self.waiting.fetch_sub(1, Ordering::SeqCst);
        db
    }

    /// The open index in `slot`, opened (and made, or made again) if it is not.
    fn database<'a>(&self, slot: &'a mut Option<Connection>) -> Outcome<&'a Connection> {
        if slot.is_none() {
            *slot = Some(open_database(&self.data)?);
        }
        slot.as_ref().ok_or_else(closed)
    }

    fn forget(&self, kind: &str, name: &str) -> Outcome<()> {
        let mut db = self.lock_db();
        if db.is_none() && !db_path(&self.data).exists() {
            return Ok(());
        }
        database::forget(self.database(&mut db)?, kind, name)
    }

    fn search(&self, options: &SearchOptions) -> Outcome<Vec<Hit>> {
        let (kinds, terms) = search::scope(options);
        if kinds.is_empty() || terms.is_empty() {
            return Ok(Vec::new());
        }
        let mut db = self.lock_db();
        if db.is_none() && !db_path(&self.data).exists() {
            return Ok(Vec::new());
        }
        search::search(self.database(&mut db)?, &self.data, options, &kinds, &terms)
    }

    /// Close the index and delete its files.
    fn wipe(&self) -> Outcome<()> {
        let mut db = lock(&self.db);
        *db = None;
        remove_database_files(&self.data)
    }

    /// Let callers that wait for the index have it before the next file is
    /// indexed: a first run over a long history must not stall a send. (A
    /// mutex alone would not do it: the thread that lets go of one and asks
    /// for it again usually gets it back.)
    fn give_way(&self, stop: &AtomicBool) {
        while self.waiting.load(Ordering::SeqCst) > 0 && !stop.load(Ordering::SeqCst) {
            thread::sleep(Duration::from_micros(200));
        }
    }

    /// One pass over the files: how many were indexed.
    fn run_sync(&self, stop: &AtomicBool) -> Outcome<usize> {
        let (chats, documents) = {
            let mut db = lock(&self.db);
            if stop.load(Ordering::SeqCst) {
                return Err(closed());
            }
            let conn = self.database(&mut db)?;
            let chats = list_files(&self.data.assistant_chats_dir(), is_chat_file);
            let documents = list_files(&self.data.documents_dir(), is_document_file);
            // Files that are gone take their passages with them
            for (kind, present) in [("chat", &chats), ("doc", &documents)] {
                let names: HashSet<&str> = present.iter().map(|listed| listed.file.as_str()).collect();
                let known: Vec<String> = conn
                    .prepare("SELECT ref FROM sources WHERE kind = ?1")?
                    .query_map([kind], |row| row.get(0))?
                    .collect::<rusqlite::Result<_>>()?;
                for name in known.iter().filter(|name| !names.contains(name.as_str())) {
                    database::forget(conn, kind, name)?;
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
                return Err(closed());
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

    /// A sync, after throwing the index away when `wipe` says so.
    fn run(&self, wipe: bool, stop: &AtomicBool) -> Outcome<usize> {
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

/// The syncing thread: waits for a call (or for the scheduled time), runs,
/// answers, and waits again, until `stop`.
fn work(inner: &Inner, stop: &AtomicBool) {
    let mut jobs = lock(&inner.jobs);
    loop {
        loop {
            if stop.load(Ordering::SeqCst) {
                return;
            }
            if jobs.due.is_some_and(|due| Instant::now() >= due) {
                // The scheduled time has come: one more call for a sync, from nobody who waits
                jobs.due = None;
                jobs.requested += 1;
                jobs.timed = true;
            }
            if jobs.requested > jobs.served || jobs.rebuilds > jobs.rebuilds_served {
                break;
            }
            jobs = match jobs.due {
                Some(due) => {
                    inner
                        .changed
                        .wait_timeout(jobs, due.saturating_duration_since(Instant::now()))
                        .unwrap_or_else(PoisonError::into_inner)
                        .0
                }
                None => inner.changed.wait(jobs).unwrap_or_else(PoisonError::into_inner),
            };
        }

        jobs.running = true;
        let rebuilds = jobs.rebuilds;
        let mut wipe = rebuilds > jobs.rebuilds_served;
        let rebuilding = wipe;
        let mut total: Outcome<usize> = Ok(0);
        let mut upto;
        loop {
            upto = jobs.requested;
            drop(jobs);
            let run = catch_unwind(AssertUnwindSafe(|| inner.run(wipe, stop))).unwrap_or_else(|_| {
                // Whatever it was in the middle of, the index is opened afresh
                // the next time, and whoever waits is told instead of left waiting
                *lock(&inner.db) = None;
                Err(Fail::new("indexing stopped unexpectedly"))
            });
            wipe = false;
            jobs = lock(&inner.jobs);
            if stop.load(Ordering::SeqCst) {
                // close() has answered whoever was waiting
                return;
            }
            total = total.and_then(|sum| run.map(|changed| sum + changed));
            // Calls made while a run was under way are folded into one
            // follow-up run. A rebuild is not: it starts over, below.
            if total.is_err() || jobs.requested == upto || jobs.rebuilds > rebuilds {
                break;
            }
        }
        jobs.running = false;
        // A failure is everyone's who was waiting. Otherwise the calls that
        // came in before a rebuild was asked for are left to the rebuild.
        jobs.served = if total.is_ok() && jobs.rebuilds > rebuilds { upto } else { jobs.requested };
        if rebuilding {
            jobs.rebuilds_served = rebuilds;
        }
        if std::mem::take(&mut jobs.timed)
            && let Err(err) = &total
        {
            eprintln!("[memory] sync failed: {err}");
        }
        jobs.answer(total);
        inner.changed.notify_all();
    }
}

// The app keeps one `Arc<Memory>` and calls it from any thread
const _: fn() = || {
    fn shared<T: Send + Sync>() {}
    shared::<Memory>();
};
