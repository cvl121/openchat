//! Conversations on disk: `chats/<folder>/<file>.jsonl`.
//!
//! This module holds the types the page is handed, the state that puts operations on
//! conversation files in order ([`ChatState`]), and the basic operations: list, create, load,
//! append, rewrite, delete. Its submodules hold the rest:
//! - `format`: the file as text (taking one apart, summing one up for the list, appending a
//!   line), with no knowledge of locks or folders.
//! - `search`: finding a text in the messages of every conversation.
//! - `transfer`: export (Markdown, or the file itself) and import of a file from elsewhere.
//!
//! # Words
//!
//! The interface and these docs say "conversation". Identifiers, the commands (`chats_*`) and
//! the folder say "chat": that is the word of the file format, and the two mean the same thing.
//!
//! # The folder
//!
//! The app has one folder, `chats/Assistant/` (its commands pin every call to it, so that the
//! page can name no other). The methods take the folder's name all the same: it is part of the
//! file format's layout (the header's `character_name`, and the start of a file's name), and
//! the tests use folders of their own. A name is made safe for a path before it is used
//! (`chats_dir_for`). Other folders under `chats/` in a data folder are not this app's and are
//! never listed, searched or written to, because nothing names them.
//!
//! # The file
//!
//! One JSON object on each line. The first line is the header, every other line is one
//! message, oldest first. A message's place in the file, counting from 0 and leaving out the
//! header and the lines that are no messages, is its index: what a search hit, a summary's
//! `upToIndex` and a recalled source refer to.
//!
//! This is SillyTavern's chat format, which keeps the files exchangeable with it and with
//! every earlier version of this app. The format fixes the field names, and they are not the
//! words the interface uses: `mes` is a message's text, `swipes` are the alternatives of a
//! reply, `authorsNote` is the conversation's instructions.
//!
//! The store treats the header and each message as JSON values. It reads the few fields named
//! below as "read here" and writes back every field it was given, known or not, in the order
//! it came in. What the fields mean is the page's business; its side of this description is
//! `src/renderer/js/model.js`.
//!
//! The header. The first four keys are the format's and are written when a conversation is
//! created; the others are this app's, set by the page, and absent until used:
//!
//! | key              | holds                                                                 |
//! |------------------|-----------------------------------------------------------------------|
//! | `user_name`      | the user's name when the conversation was started (left out if none)  |
//! | `character_name` | the folder's name, `Assistant`; the Markdown export's heading         |
//! | `create_date`    | when it was created, ISO 8601 in UTC with milliseconds                |
//! | `chat_metadata`  | `{}`: kept because the format has it, never read                      |
//! | `title`          | the conversation's title; read here for search hits                   |
//! | `authorsNote`    | `{ text, depth }`: the conversation's instructions                    |
//! | `model`          | `{ provider, model }`: the model picked for this conversation         |
//! | `summary`        | `{ text, upToIndex }`: `text` stands in for messages `[0, upToIndex)` |
//! | `branchedFrom`   | `{ file, index }`: where this conversation was branched from          |
//!
//! A message:
//!
//! | key         | holds                                                                      |
//! |-------------|----------------------------------------------------------------------------|
//! | `name`      | who wrote it: the user's name or the assistant's; written into exports     |
//! | `is_user`   | true for the user's messages                                               |
//! | `mes`       | the text. Read here: a line with a string `mes` is a message, see below    |
//! | `send_date` | when it was sent, ISO 8601; any text, or empty, on an imported message     |
//! | `swipes`    | the alternatives of a reply, as texts; absent until there is a second one  |
//! | `swipe_id`  | the index in `swipes` of the alternative that `mes` holds                  |
//! | `extra`     | what the app keeps with a message: `attachments` (files in `uploads/`),    |
//! |             | `sources` (the recalled passages the reply was given), `cost`              |
//! | `is_system` | never set by this app; a file from elsewhere may mark a line with it       |
//!
//! # Who reads the first line how
//!
//! Three readers decide whether a file's first line is its header, and they do not decide
//! alike, on purpose:
//! - Loading and listing (`format::parse_chat`, `format::summarize`) read a file of the data
//!   folder and must never lose a conversation over a damaged line. The first line is the
//!   header unless it is an object whose `mes` is a string: then the file has no header and
//!   that line is its first message. A first line that is no JSON object counts as a bad line,
//!   and the header is empty.
//! - Import (`transfer::read_foreign_chat`) reads a file from elsewhere and must not invent
//!   messages. The first line that is JSON is the header when it has no `mes` key at all, and
//!   a line is a message only when its `mes` is a string.
//! - Recall (`openchat-memory`) indexes the same files and numbers the messages exactly as
//!   loading does, so that an index it stores is an index into a loaded conversation. A change
//!   to what loading counts as a message belongs there too.

mod format;
mod search;
mod transfer;

pub(crate) use format::is_chat_file;
pub use search::SearchHit;
pub use transfer::ImportedChat;

use crate::Store;
use crate::file_names::{file_names, short_id};
use crate::json_format::{Object, stringify};
use format::{append_line, chat_file_text, chat_timestamp, iso_now, parse_chat, preview_of, summarize};
use openchat_core::Result;
use openchat_core::data_folder::{listed_child, safe_child, write_file_atomic};
use openchat_core::filenames::sanitize_filename;
use openchat_core::sync::lock;
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::fs::{self, Metadata};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicU64;
use std::sync::{Condvar, Mutex, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// One row of the conversation list.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatListEntry {
    /// The conversation's file name: what every other call names the conversation by.
    pub file: String,
    /// The header line of the file.
    pub metadata: Object,
    /// How many messages the list takes the conversation to have: the lines of its file that
    /// are not blank, less the header. This is a count of lines, made without reading each
    /// one, so a line that [`Store::load_chat`] leaves out as unreadable (and reports in
    /// `bad_lines`) is counted here. For a file this app wrote the number equals
    /// `load_chat(..).messages.len()`. After an append or a rewrite through this store the row
    /// is brought up to date in place: one more per append, the number of messages given on a
    /// rewrite.
    pub message_count: u64,
    /// When the file last changed, in milliseconds since 1970. The list is ordered by it.
    pub mtime: f64,
    /// The start of the last message's text (120 characters at most; empty for a conversation
    /// without messages).
    pub preview: String,
}

/// A conversation that was just created: `{ file, metadata, messages: [] }`, the shape of a
/// loaded one, so the page shows it without loading it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct NewChat {
    /// The new conversation's file name.
    pub file: String,
    /// The header that was written.
    pub metadata: Object,
    /// Always empty.
    pub messages: Vec<Value>,
}

/// A conversation as it is on disk. `bad_lines` counts message lines that
/// could not be read as messages and were left out.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LoadedChat {
    /// The conversation's file name, as the caller gave it.
    pub file: String,
    /// The header line; empty when the file has none or it cannot be read.
    pub metadata: Object,
    /// The messages, oldest first. Each is a JSON object whose `mes` is a string.
    pub messages: Vec<Value>,
    /// How many lines were neither the header nor a message (not JSON, or JSON but no object)
    /// and were left out. They stay in the file until the conversation is rewritten.
    pub bad_lines: u64,
}

/// How long quitting waits for operations on conversations that are still under way, at most.
/// The app passes it to [`Store::flush_chat_writes`] on its way out. It is a bound so that a
/// write that is stuck can never keep the app from exiting.
pub const QUIT_FLUSH: Duration = Duration::from_millis(3000);

/// When a file last changed and how long it is: what tells a list-cache entry
/// that its file is still the one it was made from. Both, because the time
/// alone can be the same for two writes in quick succession.
type Stamp = (Option<SystemTime>, u64);

fn stamp(meta: &Metadata) -> Stamp {
    (meta.modified().ok(), meta.len())
}

/// The modification time in milliseconds since 1970, fraction included (what the page sorts and dates by).
fn mtime_ms(meta: &Metadata) -> f64 {
    let since = meta.modified().ok().and_then(|at| at.duration_since(UNIX_EPOCH).ok()).unwrap_or_default();
    since.as_secs() as f64 * 1e3 + f64::from(since.subsec_nanos()) / 1e6
}

/// A row of the conversation list as it was last worked out, with the stamp its file had
/// then. The row is good for as long as the file still has that stamp.
struct CachedListEntry {
    stamp: Stamp,
    entry: ChatListEntry,
}

/// What is remembered about conversations between calls: which were deleted in this session,
/// which are on their way to the trash right now, and the rows of the list that are still
/// good. Guarded by `ChatState::bookkeeping`; all of it is lost when the app quits, and none
/// of it is needed to read a data folder.
#[derive(Default)]
struct ChatBookkeeping {
    /// The tombstones: conversations deleted this session, by path ([`tombstone_key`]). A
    /// generation, compression or
    /// rename still in flight when its conversation is deleted finishes by
    /// persisting, and a rewrite or append to the missing path would bring
    /// the file straight back. Writes to a path in here are dropped instead.
    /// Lower-cased so a different spelling of the same path on a
    /// case-insensitive filesystem matches (conversation file names carry a random
    /// id, so no two conversations collide).
    ///
    /// A tombstone is lifted when a conversation is put at its path on purpose: a new one is
    /// created or imported there, a data-folder import copies one there, or the user takes
    /// the file back out of the trash (`Store::recheck_tombstone` notices that).
    tombstones: HashSet<String>,
    /// How many deletes of a path are under way (file still on its way to the trash). While
    /// the number is above zero the file may still be on disk, but the conversation is
    /// already gone: it is not listed and takes no writes.
    deletes_under_way: HashMap<String, u32>,
    /// The conversation list is rebuilt after every send and receive; without a cache
    /// that re-reads every conversation file each time. An entry holds for as
    /// long as its file's stamp does, so any append or rewrite from outside
    /// invalidates it; this module's own appends and rewrites bring it up to
    /// date in place.
    list_cache: HashMap<PathBuf, CachedListEntry>,
}

/// The key a path has among the tombstones and the deletes under way.
fn tombstone_key(full: &Path) -> String {
    full.to_string_lossy().to_lowercase()
}

/// The store's state for conversations: the locks that put operations on conversation files in
/// order, and what is remembered between calls.
///
/// # One operation at a time
///
/// Every operation on a conversation file runs whole under one lock (`io`), in the
/// thread that asked for it: an append can never land between a rewrite's
/// snapshot and its write, and every update of the list cache is applied in
/// the order the file actually changed. The calls block, so there is no queue and no worker
/// thread: the lock is the queue.
/// An operation counts as in flight from the moment it is asked for until it
/// returns, waiting for the lock included: that is what quitting waits for.
///
/// # The locks, and the order they are taken in
///
/// - `in_flight` is taken alone and for an instant: to count an operation in (`begin`), to
///   count it out (when the `InFlight` that `begin` returned is dropped), and by the two
///   methods a quit asks. No other lock is held while it is, and an operation's `InFlight` is
///   declared before its other guards, so it is dropped after them.
/// - `io` is held for as long as a conversation file is being read or written, and for
///   nothing else: not while a loaded file is taken apart, and not while a deleted file is on
///   its way to the trash, which can take a moment. It is one lock for all files, taken file
///   by file where an operation goes through many (the list, a search), so that others get
///   their turn in between. An operation that makes a new file (create, import) does not take
///   it: the name has a random part, so nothing else can be at work on that file yet.
/// - `bookkeeping` is taken alone, or while `io` is held; `io` is never taken while it is
///   held. It is held only to look something up or to change it, and for one check that the
///   file exists where that answer and the change must be one step. Never across reading or
///   writing a file.
///
/// What a writer does under `io` is always: ask whether the conversation still takes writes
/// (`Store::recheck_tombstone`), write, bring the list cache up to date. A delete marks the
/// conversation first, then waits for `io` once (a write under way finishes), then moves the
/// file with no lock held: from the mark on, every writer that gets `io` drops its write.
#[derive(Default)]
pub(crate) struct ChatState {
    /// Held while a conversation file is read or written. It guards no data: holding it is
    /// what makes file operations happen one at a time.
    io: Mutex<()>,
    /// Tombstones, deletes under way and the list cache.
    bookkeeping: Mutex<ChatBookkeeping>,
    /// How many operations have been asked for and have not returned yet.
    in_flight: Mutex<usize>,
    /// Signalled when `in_flight` falls to zero: what `Store::flush_chat_writes` waits on.
    idle: Condvar,
    /// A newer search supersedes any still-running one.
    search_generation: AtomicU64,
}

/// One operation in flight, until dropped.
struct InFlight<'a>(&'a ChatState);

impl ChatState {
    /// Count an operation in. It is counted out when the value returned is dropped, however
    /// the operation ends.
    fn begin(&self) -> InFlight<'_> {
        *lock(&self.in_flight) += 1;
        InFlight(self)
    }
}

impl Drop for InFlight<'_> {
    fn drop(&mut self) {
        let mut count = lock(&self.0.in_flight);
        *count -= 1;
        if *count == 0 {
            self.0.idle.notify_all();
        }
    }
}

impl Store {
    /// The folder `chats/<name>/`, the name made safe for a path. The folder need not exist.
    pub(crate) fn chats_dir_for(&self, folder: &str) -> Result<PathBuf> {
        safe_child(&self.data.chats_root(), &sanitize_filename(folder))
    }

    /// True while an operation on a conversation is under way or waiting its
    /// turn. Despite the name it counts every operation on a conversation file, not only
    /// writes: a list, a load, a search and an export are in flight too. A quit waits for all
    /// of them, because it cannot tell which of them a write is queued behind.
    pub fn has_pending_chat_writes(&self) -> bool {
        *lock(&self.chats.in_flight) > 0
    }

    /// Wait until no operation on a conversation is under way (reads as well as writes, see
    /// [`Store::has_pending_chat_writes`]), for at most
    /// `timeout`. Called on the way out of the app (quit, update install),
    /// where a write would otherwise be cut off with the process, so it never
    /// fails and never waits longer than the bound. True when nothing is
    /// under way any more, false when the bound ran out first.
    ///
    /// Nothing is flushed in the sense of a buffer: every write is on disk when its call
    /// returns. This only waits for the calls that have not returned.
    pub fn flush_chat_writes(&self, timeout: Duration) -> bool {
        let pending = lock(&self.chats.in_flight);
        let (pending, _) = self.chats.idle.wait_timeout_while(pending, timeout, |count| *count > 0).unwrap_or_else(PoisonError::into_inner);
        *pending == 0
    }

    /// Whether a write to this conversation has to be dropped: it has a tombstone, and the
    /// tombstone still stands.
    ///
    /// This is not a plain question: where it finds that the tombstone no longer stands, it
    /// takes it away. A file that is there although its delete has finished was put back by
    /// the user (out
    /// of the trash): it is a conversation like any other again, and dropping
    /// what is written in it would lose messages without a word.
    ///
    /// Called by a writer that holds `io`. A delete that has marked the conversation is seen
    /// here; one that has not marked it yet waits for `io` until this write is done.
    fn recheck_tombstone(&self, full: &Path) -> bool {
        let key = tombstone_key(full);
        let mut bookkeeping = lock(&self.chats.bookkeeping);
        if !bookkeeping.tombstones.contains(&key) {
            return false;
        }
        if bookkeeping.deletes_under_way.get(&key).is_some_and(|count| *count > 0) || !full.exists() {
            return true;
        }
        bookkeeping.tombstones.remove(&key);
        false
    }

    /// The conversations of one folder, newest first (by the time their file last changed). A
    /// folder that does not exist has none. A file that cannot be read is left out, as is one
    /// that is on its way to the trash.
    pub fn list_chats(&self, folder: &str) -> Result<Vec<ChatListEntry>> {
        let dir = self.chats_dir_for(folder)?;
        if !dir.exists() {
            return Ok(Vec::new());
        }
        let mut out = Vec::new();
        for file in file_names(&dir)? {
            if !is_chat_file(&file) {
                continue;
            }
            let full = dir.join(&file);
            // One file at a time, in flight and under the lock: other
            // operations get their turn between two files of a long list (and
            // a quit does not wait for the whole of it), and an append is seen
            // either whole (file and cache) or not at all
            let _op = self.chats.begin();
            let _io = lock(&self.chats.io);
            if lock(&self.chats.bookkeeping).deletes_under_way.get(&tombstone_key(&full)).is_some_and(|count| *count > 0) {
                continue;
            }
            // The stamp comes first so it can only be older than the content read, never newer
            let Ok(meta) = fs::metadata(&full) else { continue };
            if let Some(cached) = lock(&self.chats.bookkeeping).list_cache.get(&full)
                && cached.stamp == stamp(&meta)
            {
                out.push(cached.entry.clone());
                continue;
            }
            let Ok(buf) = fs::read(&full) else { continue };
            let (metadata, message_count, preview) = summarize(&buf);
            let entry = ChatListEntry { file, metadata, message_count, mtime: mtime_ms(&meta), preview };
            lock(&self.chats.bookkeeping).list_cache.insert(full, CachedListEntry { stamp: stamp(&meta), entry: entry.clone() });
            out.push(entry);
        }
        // Stable: files of the same instant stay in the order they were listed
        out.sort_by(|a, b| b.mtime.total_cmp(&a.mtime));
        Ok(out)
    }

    /// Create an empty conversation in `folder` and return it. Without a user
    /// name the header has none.
    ///
    /// The file is named `<folder> - <local time>-<8 random hex digits>.jsonl`; the random
    /// part keeps two conversations started in the same second apart. The folder is made if
    /// it is not there.
    pub fn create_chat(&self, folder: &str, user_name: Option<&str>) -> Result<NewChat> {
        let dir = self.chats_dir_for(folder)?;
        let _op = self.chats.begin();
        fs::create_dir_all(&dir)?;
        let file = format!("{} - {}-{}.jsonl", sanitize_filename(folder), chat_timestamp(), short_id());
        let mut metadata = Object::new();
        if let Some(user_name) = user_name {
            metadata.insert("user_name".to_owned(), json!(user_name));
        }
        metadata.insert("character_name".to_owned(), json!(folder));
        metadata.insert("create_date".to_owned(), json!(iso_now()));
        metadata.insert("chat_metadata".to_owned(), json!({}));
        let full = dir.join(&file);
        write_file_atomic(&full, chat_file_text::<Value>(&metadata, &[]).as_bytes())?;
        lock(&self.chats.bookkeeping).tombstones.remove(&tombstone_key(&full));
        Ok(NewChat { file, metadata, messages: Vec::new() })
    }

    /// Read a conversation. `bad_lines` counts message lines that could not
    /// be read as messages and were left out. Fails when the file is not there or cannot be
    /// read; a file that can be read never fails, however damaged its lines are.
    ///
    /// `file` is a name as [`Store::list_chats`] gives it, never a path. Whatever is given names
    /// a file inside the folder or nothing (`listed_child`): a path that would lead elsewhere
    /// is made into a plain name first, and then finds no file.
    pub fn load_chat(&self, folder: &str, file: &str) -> Result<LoadedChat> {
        let full = listed_child(&self.chats_dir_for(folder)?, file)?;
        let _op = self.chats.begin();
        // Taking a file of several megabytes apart is not done under the
        // lock: only reading it is
        let bytes = {
            let _io = lock(&self.chats.io);
            fs::read(&full)?
        };
        let (metadata, messages, bad_lines) = parse_chat(&String::from_utf8_lossy(&bytes));
        Ok(LoadedChat { file: file.to_owned(), metadata, messages, bad_lines })
    }

    /// Bring a conversation's list-cache entry up to date in place after a write that went through.
    fn update_list_cache(&self, full: &Path, meta: &Metadata, apply: impl FnOnce(&mut ChatListEntry)) {
        if let Some(cached) = lock(&self.chats.bookkeeping).list_cache.get_mut(full) {
            cached.stamp = stamp(meta);
            cached.entry.mtime = mtime_ms(meta);
            apply(&mut cached.entry);
        }
    }

    /// Add one message to the end of a conversation. `Ok(true)` also when the
    /// conversation was deleted this session: the write is dropped, not an
    /// error (see the tombstones of `ChatBookkeeping`).
    ///
    /// `Ok(true)` is the only success value: the page's command resolves to it, and the page
    /// cannot tell a dropped write from one that was made, nor does it need to. A file that
    /// is not there is made, with an empty header.
    pub fn append_message(&self, folder: &str, file: &str, message: &Value) -> Result<bool> {
        let full = listed_child(&self.chats_dir_for(folder)?, file)?;
        let _op = self.chats.begin();
        let _io = lock(&self.chats.io);
        if self.recheck_tombstone(&full) {
            return Ok(true); // chat was deleted: nothing to write to
        }
        let meta = append_line(&full, &stringify(message))?;
        // Update the list cache in place: the sidebar refreshes after every
        // send, and re-reading a multi-MB file just to bump the count and
        // preview is the hottest storage path in the app.
        self.update_list_cache(&full, &meta, |entry| {
            entry.message_count += 1;
            entry.preview = preview_of(message.get("mes"));
        });
        Ok(true)
    }

    /// Replace the whole conversation file with this header and these messages (after an
    /// edit, a new alternative, a deleted message, a new title). The write is atomic: the old
    /// file stays until the new one is complete. Lines of the old file that were no messages
    /// are gone afterwards.
    ///
    /// `Ok(true)` is the only success value (the page's command resolves to it), also when the
    /// conversation was deleted this session and the write is dropped: a rewrite would bring
    /// the file back.
    pub fn rewrite_chat(&self, folder: &str, file: &str, metadata: &Object, messages: &[Value]) -> Result<bool> {
        let full = listed_child(&self.chats_dir_for(folder)?, file)?;
        let _op = self.chats.begin();
        let text = chat_file_text(metadata, messages);
        let _io = lock(&self.chats.io);
        if self.recheck_tombstone(&full) {
            return Ok(true); // chat was deleted: a rewrite would bring it back
        }
        // A temporary file, synced, then renamed over the old one: a crash
        // leaves the old conversation or the new one, never an empty file
        write_file_atomic(&full, text.as_bytes())?;
        let meta = fs::metadata(&full)?;
        self.update_list_cache(&full, &meta, |entry| {
            entry.metadata = metadata.clone();
            entry.message_count = messages.len() as u64;
            entry.preview = preview_of(messages.last().and_then(|message| message.get("mes")));
        });
        Ok(true)
    }

    /// Delete a conversation (to the trash where there is one). Later writes to it are dropped
    /// for the rest of the session, so that a reply still streaming into it cannot bring it
    /// back. A conversation that is not there is not an error.
    ///
    /// `Ok(true)` is the only success value; the page's command resolves to it. When the file
    /// could not be removed the call fails and the conversation stays writable.
    pub fn delete_chat(&self, folder: &str, file: &str) -> Result<bool> {
        let full = listed_child(&self.chats_dir_for(folder)?, file)?;
        let key = tombstone_key(&full);
        let _op = self.chats.begin();
        {
            // Marked first: writes arriving while this waits its turn or the
            // file is on its way to the trash are dropped rather than recreating it
            let mut bookkeeping = lock(&self.chats.bookkeeping);
            bookkeeping.tombstones.insert(key.clone());
            *bookkeeping.deletes_under_way.entry(key.clone()).or_insert(0) += 1;
        }
        // A write that is under way finishes first: it must not bring the file
        // back. The lock is not kept while the file goes to the trash, which
        // can take a moment; the mark is what holds writes off by then.
        drop(lock(&self.chats.io));
        let removed = self.data.remove_file(&full);
        let mut bookkeeping = lock(&self.chats.bookkeeping);
        // Still on disk: it must stay writable (unless another delete succeeded)
        if removed.is_err() && full.exists() {
            bookkeeping.tombstones.remove(&key);
        }
        match bookkeeping.deletes_under_way.get_mut(&key) {
            Some(count) if *count > 1 => *count -= 1,
            _ => {
                bookkeeping.deletes_under_way.remove(&key);
            }
        }
        removed?;
        bookkeeping.list_cache.remove(&full);
        Ok(true)
    }

    /// A conversation file was put in place by something other than this
    /// module (a data folder import): it is a conversation like any other
    /// again, even if one of the same name was deleted earlier in this session.
    pub(crate) fn chat_file_arrived(&self, folder: &str, file: &str) -> Result<()> {
        let full = listed_child(&self.chats_dir_for(folder)?, file)?;
        let mut bookkeeping = lock(&self.chats.bookkeeping);
        bookkeeping.tombstones.remove(&tombstone_key(&full));
        bookkeeping.list_cache.remove(&full);
        Ok(())
    }
}
