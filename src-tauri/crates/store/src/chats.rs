//! Conversations on disk: chats/<folder>/<file>.jsonl. Line 1 is a JSON header
//! (title, metadata), every other line one message: the SillyTavern chat
//! format, which keeps files exchangeable with it.
//!
//! The app has one folder, chats/Assistant/ (its commands pin every call to
//! it). The methods take the folder's name all the same: it is part of the
//! file format's layout, and the tests use folders of their own.
//!
//! Reading and writing a conversation happens in the calling thread, one
//! operation at a time (see "One at a time" below).

use crate::js::{self, Object};
use crate::{Store, file_names, has_extension, lock, short_id};
use openchat_core::data_folder::{listed_child, safe_child, write_file_atomic};
use openchat_core::filenames::sanitize_filename;
use openchat_core::shared::{chat_provider_ids, is_cli_agent};
use openchat_core::text::{fold_text, truncate_chars};
use openchat_core::{Result, t};
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::fs::{self, Metadata, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// One row of the conversation list.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatListEntry {
    pub file: String,
    /// The header line of the file.
    pub metadata: Object,
    pub message_count: u64,
    /// When the file last changed, in milliseconds since 1970.
    pub mtime: f64,
    /// The start of the last message.
    pub preview: String,
}

/// A conversation that was just created: `{ file, metadata, messages: [] }`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct NewChat {
    pub file: String,
    pub metadata: Object,
    pub messages: Vec<Value>,
}

/// A conversation as it is on disk. `bad_lines` counts message lines that
/// could not be read as messages and were left out.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LoadedChat {
    pub file: String,
    pub metadata: Object,
    pub messages: Vec<Value>,
    pub bad_lines: u64,
}

/// One message a search found.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchHit {
    pub file: String,
    /// The message's place in the conversation as `load_chat` gives it.
    pub index: usize,
    /// The conversation's own title, when it has one.
    pub title: String,
    /// The message's `name`, as it is in the file (left out when the message has none).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<Value>,
    pub is_user: bool,
    pub snippet: String,
}

/// What an import made: the new conversation's file name, and how many lines
/// could not be read as messages and were left out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportedChat {
    pub file: String,
    pub bad_lines: u64,
}

/// How long quitting waits for conversation writes still under way, at most.
pub const QUIT_FLUSH: Duration = Duration::from_millis(3000);

/// How much of a conversation's last message the list shows.
const PREVIEW_CHARS: usize = 120;

const SEARCH_LIMIT: usize = 200;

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

struct Cached {
    stamp: Stamp,
    entry: ChatListEntry,
}

/// What is remembered about conversations between calls. Small, and never
/// held across file work.
#[derive(Default)]
struct Marks {
    /// Chats deleted this session, by path. A generation, compression or
    /// rename still in flight when its chat is deleted finishes by
    /// persisting, and a rewrite or append to the missing path would bring
    /// the file straight back. Writes to a path in here are dropped instead.
    /// Lower-cased so a different spelling of the same path on a
    /// case-insensitive filesystem matches (chat file names carry a random
    /// id, so no two chats collide).
    deleted: HashSet<String>,
    /// How many deletes of a path are under way (file still on its way to the trash).
    deletes_under_way: HashMap<String, u32>,
    /// The chat list is rebuilt after every send and receive; without a cache
    /// that re-reads every conversation file each time. An entry holds for as
    /// long as its file's stamp does, so any append or rewrite from outside
    /// invalidates it; this module's own appends and rewrites bring it up to
    /// date in place.
    list_cache: HashMap<PathBuf, Cached>,
}

fn tombstone_key(full: &Path) -> String {
    full.to_string_lossy().to_lowercase()
}

// --- One at a time ------------------------------------------------------------
// Every operation on a conversation file runs whole under one lock, in the
// thread that asked for it: an append can never land between a rewrite's
// snapshot and its write, and every update of the list cache is applied in
// the order the file actually changed. (The JavaScript app had a worker
// thread with a queue for the same reason; a blocking call needs neither.)
// An operation counts as in flight from the moment it is asked for until it
// returns, waiting for the lock included: that is what quitting waits for.

#[derive(Default)]
pub(crate) struct ChatState {
    io: Mutex<()>,
    marks: Mutex<Marks>,
    in_flight: Mutex<usize>,
    idle: Condvar,
    /// A newer search supersedes any still-running one.
    search_generation: AtomicU64,
}

/// One operation in flight, until dropped.
struct InFlight<'a>(&'a ChatState);

impl ChatState {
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

/// A conversation file, whatever the case of its extension (a file copied from elsewhere may say .JSONL).
fn is_chat_file(name: &str) -> bool {
    has_extension(name, ".jsonl")
}

/// The local time as conversation file names carry it: 2026-08-11@10h30m00s.
fn chat_timestamp() -> String {
    chrono::Local::now().format("%Y-%m-%d@%Hh%Mm%Ss").to_string()
}

/// The time as a header's `create_date` has it: 2026-08-11T08:30:00.000Z.
fn iso_now() -> String {
    chrono::Utc::now().format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
}

/// The start of a message's text for the list. By characters, never half of
/// one (a plane-2 Han character, an emoji).
fn preview_of(mes: Option<&Value>) -> String {
    match mes {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(text)) => truncate_chars(text, PREVIEW_CHARS).to_owned(),
        Some(other) => truncate_chars(&js::string(other), PREVIEW_CHARS).to_owned(),
    }
}

/// A conversation file taken apart: its header, its messages, and how many
/// lines were neither.
fn parse_chat(text: &str) -> (Object, Vec<Value>, u64) {
    let mut lines = text.split('\n').filter(|line| !js::is_blank(line));
    // The first line is the header. A damaged one must not take the
    // conversation with it (the file would then fail to open and drop out of
    // the list for good), and a file with no header at all starts straight
    // with a message.
    let mut metadata = Object::new();
    let mut messages = Vec::new();
    let mut bad_lines = 0;
    if let Some(first) = lines.next() {
        match js::parse(first) {
            Ok(Value::Object(head)) => {
                if head.get("mes").is_some_and(Value::is_string) {
                    messages.push(Value::Object(head));
                } else {
                    metadata = head;
                }
            }
            _ => bad_lines += 1,
        }
    }
    for line in lines {
        // Everything after this point takes a message to be an object with a
        // text. A line that is valid JSON but no object (null, a number) is as
        // unreadable as a broken one; a message without a text gets an empty
        // one. openchat-memory counts messages by the same rule.
        match js::parse(line) {
            Ok(Value::Object(mut message)) => {
                if !message.get("mes").is_some_and(Value::is_string) {
                    let text = match message.get("mes") {
                        None | Some(Value::Null) => String::new(),
                        Some(other) => js::stringify(other),
                    };
                    message.insert("mes".to_owned(), Value::String(text));
                }
                messages.push(Value::Object(message));
            }
            _ => bad_lines += 1,
        }
    }
    (metadata, messages, bad_lines)
}

/// List-row data without parsing every message: the header, the number of
/// messages, the start of the last one.
fn summarize(buf: &[u8]) -> (Object, u64, String) {
    // Lines are counted on the raw bytes and only the first and the last are
    // decoded: every conversation is summarized at launch, and decoding and
    // splitting each file whole is most of that cost.
    let blank = |line: &[u8]| line.iter().all(|byte| matches!(byte, b' ' | b'\t' | b'\r'));
    let mut count: u64 = 0;
    let mut first = None;
    let mut last = None;
    for line in buf.split(|byte| *byte == b'\n') {
        if !blank(line) {
            last = Some(line);
            first.get_or_insert(line);
            count += 1;
        }
    }
    let parsed = |line: &[u8]| js::parse(&String::from_utf8_lossy(line)).ok();
    // Same tolerance as parse_chat: an unreadable header is an empty one
    let mut metadata = Object::new();
    if let Some(Value::Object(head)) = first.and_then(parsed) {
        if head.get("mes").is_some_and(Value::is_string) {
            count += 1; // no header: the first line is a message too
        } else {
            metadata = head;
        }
    }
    let mut preview = String::new();
    if count > 1
        && let Some(Value::Object(message)) = last.and_then(parsed)
    {
        preview = preview_of(message.get("mes"));
    }
    (metadata, count.saturating_sub(1), preview)
}

/// Add one line to the end of a conversation file.
fn append_line(path: &Path, line: &str) -> io::Result<Metadata> {
    // Every write lands at the end, and the tail can be inspected first
    let mut file = OpenOptions::new().read(true).append(true).create(true).open(path)?;
    let size = file.metadata()?.len();
    let lead = if size == 0 {
        // A missing or empty file has no header line; without one the first
        // message would be read back as the chat's metadata
        "{}\n"
    } else {
        // A crash mid-append leaves a partial last line; start a fresh one so
        // this message is not fused onto it and lost with it
        let mut last = [0u8; 1];
        file.seek(SeekFrom::Start(size - 1))?;
        file.read_exact(&mut last)?;
        if last[0] == b'\n' { "" } else { "\n" }
    };
    // In one piece: all of it or an error
    file.write_all(format!("{lead}{line}\n").as_bytes())?;
    drop(file);
    fs::metadata(path)
}

/// The part of a message around the first place the (folded) query is found.
fn snippet_around(text: &str, query: &str) -> String {
    // fold_text gives one character for each character, so a place found in
    // the folded text is the same place in the original, counted in
    // characters. (The JavaScript app counted UTF-16 units and could cut an
    // emoji in half at either end; here the 60 are characters.)
    let folded = fold_text(text);
    let found = folded.find(query).map_or(0, |at| folded[..at].chars().count());
    let length = text.chars().count();
    let start = found.saturating_sub(60);
    let end = length.min(found + query.chars().count() + 60);
    let middle: String = text.chars().skip(start).take(end - start).collect();
    format!("{}{middle}{}", if start > 0 { "…" } else { "" }, if end < length { "…" } else { "" })
}

/// What this app itself keeps in a conversation's header (title,
/// instructions, model, compression summary), taken from an imported one: an
/// exported conversation comes back as it was. Anything of another shape is
/// left out. The summary stands in for messages by their index, so it is only
/// good when every message of the file was read (`complete`).
fn own_metadata(header: &Object, message_count: usize, complete: bool) -> Object {
    let mut own = Object::new();
    let filled = |value: Option<&Value>| value.and_then(Value::as_str).filter(|text| !js::is_blank(text)).map(str::to_owned);
    if let Some(title) = filled(header.get("title")) {
        own.insert("title".to_owned(), Value::String(title));
    }
    let note = header.get("authorsNote");
    if let Some(text) = filled(note.and_then(|note| note.get("text"))) {
        let depth = note.and_then(|note| note.get("depth")).filter(|depth| js::integer(Some(depth)).is_some_and(|depth| depth >= 0.0));
        own.insert("authorsNote".to_owned(), json!({ "text": text, "depth": depth.cloned().unwrap_or(json!(4)) }));
    }
    let chosen = header.get("model");
    let provider = chosen.and_then(|chosen| chosen.get("provider")).and_then(Value::as_str);
    let model = chosen.and_then(|chosen| chosen.get("model")).and_then(Value::as_str);
    if let (Some(provider), Some(model)) = (provider, model)
        && (is_cli_agent(provider) || chat_provider_ids().contains(&provider))
    {
        own.insert("model".to_owned(), json!({ "provider": provider, "model": model }));
    }
    let summary = header.get("summary");
    let up_to = summary.and_then(|summary| summary.get("upToIndex"));
    if complete
        && let Some(text) = filled(summary.and_then(|summary| summary.get("text")))
        && let Some(up_to) =
            up_to.filter(|up_to| js::integer(Some(up_to)).is_some_and(|index| index > 0.0 && index <= message_count as f64))
    {
        own.insert("summary".to_owned(), json!({ "text": text, "upToIndex": up_to }));
    }
    own
}

impl Store {
    /// The folder `chats/<name>/`, the name made safe for a path.
    pub fn chats_dir_for(&self, folder: &str) -> Result<PathBuf> {
        safe_child(&self.data.root().join("chats"), &sanitize_filename(folder))
    }

    /// True while an operation on a conversation is under way or waiting its
    /// turn (writes, and reads too: a quit waits for both).
    pub fn has_pending_chat_writes(&self) -> bool {
        *lock(&self.chats.in_flight) > 0
    }

    /// Wait until no operation on a conversation is under way, for at most
    /// `timeout`. Called on the way out of the app (quit, update install),
    /// where a write would otherwise be cut off with the process, so it never
    /// fails and never waits longer than the bound. True when nothing is
    /// under way any more, false when the bound ran out first.
    pub fn flush_chat_writes(&self, timeout: Duration) -> bool {
        let pending = lock(&self.chats.in_flight);
        let (pending, _) = self.chats.idle.wait_timeout_while(pending, timeout, |count| *count > 0).unwrap_or_else(PoisonError::into_inner);
        *pending == 0
    }

    /// Whether a write to this conversation has to be dropped. A file that is
    /// there although its delete has finished was put back by the user (out
    /// of the trash): it is a conversation like any other again, and dropping
    /// what is written in it would lose messages without a word.
    fn is_deleted_chat(&self, full: &Path) -> bool {
        let key = tombstone_key(full);
        let mut marks = lock(&self.chats.marks);
        if !marks.deleted.contains(&key) {
            return false;
        }
        if marks.deletes_under_way.get(&key).is_some_and(|count| *count > 0) || !full.exists() {
            return true;
        }
        marks.deleted.remove(&key);
        false
    }

    /// The chats of one folder, newest first.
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
            if lock(&self.chats.marks).deletes_under_way.get(&tombstone_key(&full)).is_some_and(|count| *count > 0) {
                continue;
            }
            // The stamp comes first so it can only be older than the content read, never newer
            let Ok(meta) = fs::metadata(&full) else { continue };
            if let Some(cached) = lock(&self.chats.marks).list_cache.get(&full)
                && cached.stamp == stamp(&meta)
            {
                out.push(cached.entry.clone());
                continue;
            }
            let Ok(buf) = fs::read(&full) else { continue };
            let (metadata, message_count, preview) = summarize(&buf);
            let entry = ChatListEntry { file, metadata, message_count, mtime: mtime_ms(&meta), preview };
            lock(&self.chats.marks).list_cache.insert(full, Cached { stamp: stamp(&meta), entry: entry.clone() });
            out.push(entry);
        }
        // Stable: files of the same instant stay in the order they were listed
        out.sort_by(|a, b| b.mtime.total_cmp(&a.mtime));
        Ok(out)
    }

    /// Create an empty conversation in `folder` and return it. Without a user
    /// name the header has none.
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
        write_file_atomic(&full, format!("{}\n", js::stringify(&metadata)).as_bytes())?;
        lock(&self.chats.marks).deleted.remove(&tombstone_key(&full));
        Ok(NewChat { file, metadata, messages: Vec::new() })
    }

    /// Read a conversation. `bad_lines` counts message lines that could not
    /// be read as messages and were left out.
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

    /// Bring a chat's list-cache entry up to date in place after a write that went through.
    fn update_list_cache(&self, full: &Path, meta: &Metadata, apply: impl FnOnce(&mut ChatListEntry)) {
        if let Some(cached) = lock(&self.chats.marks).list_cache.get_mut(full) {
            cached.stamp = stamp(meta);
            cached.entry.mtime = mtime_ms(meta);
            apply(&mut cached.entry);
        }
    }

    /// Add one message to the end of a conversation. `Ok(true)` also when the
    /// conversation was deleted this session: the write is dropped, not an
    /// error (see `Marks::deleted`).
    pub fn append_message(&self, folder: &str, file: &str, message: &Value) -> Result<bool> {
        let full = listed_child(&self.chats_dir_for(folder)?, file)?;
        let _op = self.chats.begin();
        let _io = lock(&self.chats.io);
        if self.is_deleted_chat(&full) {
            return Ok(true); // chat was deleted: nothing to write to
        }
        let meta = append_line(&full, &js::stringify(message))?;
        // Update the list cache in place: the sidebar refreshes after every
        // send, and re-reading a multi-MB file just to bump the count and
        // preview is the hottest storage path in the app.
        self.update_list_cache(&full, &meta, |entry| {
            entry.message_count += 1;
            entry.preview = preview_of(message.get("mes"));
        });
        Ok(true)
    }

    /// Rewrite the whole chat file (used after edits, swipes, deletions).
    pub fn rewrite_chat(&self, folder: &str, file: &str, metadata: &Object, messages: &[Value]) -> Result<bool> {
        let full = listed_child(&self.chats_dir_for(folder)?, file)?;
        let _op = self.chats.begin();
        let mut text = js::stringify(metadata);
        for message in messages {
            text.push('\n');
            text.push_str(&js::stringify(message));
        }
        text.push('\n');
        let _io = lock(&self.chats.io);
        if self.is_deleted_chat(&full) {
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

    /// Delete a conversation (to the trash where there is one). Later writes to it are dropped.
    pub fn delete_chat(&self, folder: &str, file: &str) -> Result<bool> {
        let full = listed_child(&self.chats_dir_for(folder)?, file)?;
        let key = tombstone_key(&full);
        let _op = self.chats.begin();
        {
            // Marked first: writes arriving while this waits its turn or the
            // file is on its way to the trash are dropped rather than recreating it
            let mut marks = lock(&self.chats.marks);
            marks.deleted.insert(key.clone());
            *marks.deletes_under_way.entry(key.clone()).or_insert(0) += 1;
        }
        // A write that is under way finishes first: it must not bring the file
        // back. The lock is not kept while the file goes to the trash, which
        // can take a moment; the mark is what holds writes off by then.
        drop(lock(&self.chats.io));
        let removed = self.data.remove_file(&full);
        let mut marks = lock(&self.chats.marks);
        // Still on disk: it must stay writable (unless another delete succeeded)
        if removed.is_err() && full.exists() {
            marks.deleted.remove(&key);
        }
        match marks.deletes_under_way.get_mut(&key) {
            Some(count) if *count > 1 => *count -= 1,
            _ => {
                marks.deletes_under_way.remove(&key);
            }
        }
        removed?;
        marks.list_cache.remove(&full);
        Ok(true)
    }

    /// A conversation file was put in place by something other than this
    /// module (a data folder import): it is a conversation like any other
    /// again, even if one of the same name was deleted earlier in this session.
    pub fn chat_file_arrived(&self, folder: &str, file: &str) -> Result<()> {
        let full = listed_child(&self.chats_dir_for(folder)?, file)?;
        let mut marks = lock(&self.chats.marks);
        marks.deleted.remove(&tombstone_key(&full));
        marks.list_cache.remove(&full);
        Ok(())
    }

    /// Search the messages of every chat in one folder (nothing is searched
    /// without a folder name). Case- and accent-insensitive ("jose" matches
    /// "José"). At most 200 results. Note the argument order: the query comes
    /// first here.
    ///
    /// The corpus can be arbitrarily large, so the lock is taken file by file
    /// (other operations get their turn in between), and the scan stops as
    /// soon as a newer search starts (searches arrive per keystroke).
    pub fn search_chats(&self, query: &str, folder: Option<&str>) -> Result<Vec<SearchHit>> {
        let generation = self.chats.search_generation.fetch_add(1, Ordering::SeqCst) + 1;
        let query = fold_text(query);
        let mut results = Vec::new();
        let Some(folder) = folder.filter(|folder| !folder.is_empty()) else {
            return Ok(results);
        };
        let dir = sanitize_filename(folder);
        let dir_path = self.data.root().join("chats").join(&dir);
        if !dir_path.exists() {
            return Ok(results);
        }
        for file in file_names(&dir_path)? {
            if !is_chat_file(&file) {
                continue;
            }
            if self.chats.search_generation.load(Ordering::SeqCst) != generation {
                return Ok(results); // superseded
            }
            let Ok(chat) = self.load_chat(&dir, &file) else { continue };
            // The conversation's own title, when it has one
            let title = chat.metadata.get("title").and_then(Value::as_str).unwrap_or_default();
            for (index, message) in chat.messages.iter().enumerate() {
                // A line that is not a message (no text) is skipped on its own
                let Some(mes) = message.get("mes").and_then(Value::as_str) else { continue };
                if !fold_text(mes).contains(&query) {
                    continue;
                }
                results.push(SearchHit {
                    file: file.clone(),
                    index,
                    title: title.to_owned(),
                    name: message.get("name").cloned(),
                    is_user: js::truthy(message.get("is_user")),
                    snippet: snippet_around(mes, &query),
                });
                if results.len() >= SEARCH_LIMIT {
                    return Ok(results);
                }
            }
        }
        Ok(results)
    }

    /// Write a conversation as Markdown to a place the user picked.
    pub fn export_chat_markdown(&self, folder: &str, file: &str, dest: &Path) -> Result<bool> {
        let chat = self.load_chat(folder, file)?;
        let title = match chat.metadata.get("character_name") {
            None | Some(Value::Null) => folder.to_owned(),
            Some(name) => js::string(name),
        };
        let mut out = format!("# {title}\n\n");
        for message in &chat.messages {
            let date = match message.get("send_date") {
                None | Some(Value::Null) => String::new(),
                Some(date) => js::string(date),
            };
            out.push_str(&format!("**{}** ({date})\n\n{}\n\n---\n\n", js::template(message.get("name")), js::template(message.get("mes"))));
        }
        fs::write(dest, out)?;
        Ok(true)
    }

    /// Copy a conversation file, as it is, to a place the user picked.
    pub fn export_chat_jsonl(&self, folder: &str, file: &str, dest: &Path) -> Result<bool> {
        let full = listed_child(&self.chats_dir_for(folder)?, file)?;
        let _op = self.chats.begin();
        // Under the lock: the copy must include any write still under way
        let _io = lock(&self.chats.io);
        fs::copy(full, dest)?;
        Ok(true)
    }

    /// Import a SillyTavern-format JSONL chat. Line 1 is the metadata header
    /// (headerless files, every line a message, are tolerated).
    pub fn import_chat_jsonl(&self, folder: &str, source: &Path) -> Result<ImportedChat> {
        let bytes = fs::read(source)?;
        let text = String::from_utf8_lossy(&bytes);
        let raw_lines: Vec<&str> = text.split('\n').filter(|line| !js::is_blank(line)).collect();
        if raw_lines.is_empty() {
            return Err(t!("errors.chatFileEmpty").into());
        }
        // Tolerate malformed lines instead of discarding the whole chat: truncated
        // or interrupted files are common in large SillyTavern exports, and one bad
        // line shouldn't cost the other thousand messages.
        let mut parsed: Vec<Value> = raw_lines.iter().filter_map(|line| js::parse(line).ok()).collect();
        let mut bad_lines = (raw_lines.len() - parsed.len()) as u64;
        if parsed.is_empty() {
            return Err(t!("errors.notJSONLLine", line = 1).into());
        }
        // The first line is the header, unless it is a message itself (it has
        // a text) or no object at all
        let leads = match &parsed[0] {
            Value::Object(head) => !head.contains_key("mes"),
            // A list has no text either, and nothing a header would have
            Value::Array(_) => true,
            _ => false,
        };
        let header = if leads { js::object(parsed.remove(0)) } else { Object::new() };
        let user_name = match header.get("user_name") {
            None | Some(Value::Null) => json!("User"),
            Some(name) => name.clone(),
        };
        let mut messages = Vec::new();
        for line in &parsed {
            let Some(mes) = line.get("mes").and_then(Value::as_str) else {
                bad_lines += 1;
                continue;
            };
            let is_user = js::truthy(line.get("is_user"));
            let name = match line.get("name") {
                None | Some(Value::Null) if is_user => user_name.clone(),
                None | Some(Value::Null) => json!(folder),
                Some(name) => name.clone(),
            };
            let send_date = match line.get("send_date") {
                None | Some(Value::Null) => json!(""),
                Some(date) => date.clone(),
            };
            let mut out = js::object(json!({ "name": name, "is_user": is_user, "mes": mes, "send_date": send_date }));
            if let Some(swipes) = line.get("swipes").and_then(Value::as_array).filter(|swipes| !swipes.is_empty()) {
                out.insert("swipes".to_owned(), swipes.iter().map(js::string).collect());
                let chosen =
                    line.get("swipe_id").filter(|id| js::integer(Some(id)).is_some_and(|id| id >= 0.0 && id < swipes.len() as f64));
                out.insert("swipe_id".to_owned(), chosen.cloned().unwrap_or(json!(0)));
            }
            if let Some(extra) = line.get("extra").filter(|extra| extra.is_object() || extra.is_array()) {
                out.insert("extra".to_owned(), extra.clone());
            }
            messages.push(out);
        }
        if messages.is_empty() {
            return Err(t!("errors.notJSONLNoText", line = 2).into());
        }

        let dir = self.chats_dir_for(folder)?;
        let _op = self.chats.begin();
        fs::create_dir_all(&dir)?;
        let file = format!("{} - imported {}-{}.jsonl", sanitize_filename(folder), chat_timestamp(), short_id());
        let or_else = |key: &str, otherwise: Value| match header.get(key) {
            None | Some(Value::Null) => otherwise,
            Some(value) => value.clone(),
        };
        let mut metadata = js::object(json!({
            "user_name": user_name,
            "character_name": folder,
            "create_date": or_else("create_date", json!(iso_now())),
            "chat_metadata": or_else("chat_metadata", json!({})),
        }));
        js::merge(&mut metadata, own_metadata(&header, messages.len(), bad_lines == 0));
        let mut out = js::stringify(&metadata);
        for message in &messages {
            out.push('\n');
            out.push_str(&js::stringify(message));
        }
        out.push('\n');
        let full = dir.join(&file);
        write_file_atomic(&full, out.as_bytes())?;
        lock(&self.chats.marks).deleted.remove(&tombstone_key(&full));
        Ok(ImportedChat { file, bad_lines })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_snippet_is_cut_by_characters_around_the_match() {
        assert_eq!(snippet_around("Hello world", "hello"), "Hello world");
        let long = format!("{}José{}", "a".repeat(100), "b".repeat(100));
        assert_eq!(snippet_around(&long, "jose"), format!("…{}José{}…", "a".repeat(60), "b".repeat(60)));
        // Characters outside the basic plane count as one each, and none is cut in half
        let emoji = format!("{}needle{}", "😀".repeat(70), "𠀀".repeat(70));
        assert_eq!(snippet_around(&emoji, "needle"), format!("…{}needle{}…", "😀".repeat(60), "𠀀".repeat(60)));
        // A match at either end has no ellipsis on that side
        assert_eq!(snippet_around(&format!("needle{}", "x".repeat(70)), "needle"), format!("needle{}…", "x".repeat(60)));
        assert_eq!(snippet_around(&format!("{}needle", "x".repeat(70)), "needle"), format!("…{}needle", "x".repeat(60)));
        assert_eq!(snippet_around("anything", ""), "anything");
    }

    #[test]
    fn a_summary_counts_as_the_list_always_did() {
        let summary = |text: &str| summarize(text.as_bytes());
        assert_eq!(summary(""), (Object::new(), 0, String::new()));
        assert_eq!(summary("{\"title\":\"T\"}\n"), (js::object(json!({ "title": "T" })), 0, String::new()));
        // Blank lines (spaces, tabs, a carriage return) are no lines
        let (metadata, count, preview) = summary("{\"title\":\"T\"}\r\n\r\n \t\n{\"mes\":\"one\"}\r\n{\"mes\":\"two\"}\r\n");
        assert_eq!((metadata["title"].as_str(), count, preview.as_str()), (Some("T"), 2, "two"));
        // No header: the first line is a message, and the only one is the last
        assert_eq!(summary("{\"mes\":\"solo\"}\n"), (Object::new(), 1, "solo".to_owned()));
        // A damaged header is an empty one; a damaged last line has no preview
        assert_eq!(summary("{\"user_name\":\"U\",\"chat_met\n{\"mes\":\"here\"}\n"), (Object::new(), 1, "here".to_owned()));
        assert_eq!(summary("{}\n{\"mes\":\"a\"}\n{\"mes\":\"cut o"), (Object::new(), 2, String::new()));
        // The preview is the text as JavaScript would print it, by characters
        assert_eq!(summary("{}\n{\"mes\":42}\n").2, "42");
        assert_eq!(summary("{}\n{\"mes\":null}\n").2, "");
        assert_eq!(summary("{}\nnull\n").2, "");
        assert_eq!(summary(&format!("{{}}\n{{\"mes\":\"{}\"}}\n", "😀".repeat(200))).2, "😀".repeat(120));
    }

    #[test]
    fn times_are_written_as_the_old_app_wrote_them() {
        let stamp = chat_timestamp();
        let shape: String = stamp.chars().map(|c| if c.is_ascii_digit() { '0' } else { c }).collect();
        assert_eq!(shape, "0000-00-00@00h00m00s");
        let iso: String = iso_now().chars().map(|c| if c.is_ascii_digit() { '0' } else { c }).collect();
        assert_eq!(iso, "0000-00-00T00:00:00.000Z");
    }

    #[test]
    fn the_header_of_an_import_keeps_only_what_has_the_right_shape() {
        let header = js::object(json!({
            "title": "  ",
            "authorsNote": { "text": "note", "depth": -1 },
            "model": { "provider": "novelai", "model": "m" },
            "summary": { "text": "S", "upToIndex": 2.0 },
        }));
        assert_eq!(
            js::stringify(&own_metadata(&header, 2, true)),
            r#"{"authorsNote":{"text":"note","depth":4},"summary":{"text":"S","upToIndex":2}}"#
        );
        assert_eq!(js::stringify(&own_metadata(&header, 1, true)), r#"{"authorsNote":{"text":"note","depth":4}}"#);
        let agent =
            js::object(json!({ "model": { "provider": "claude-code", "model": "opus" }, "summary": { "text": "S", "upToIndex": 0 } }));
        assert_eq!(js::stringify(&own_metadata(&agent, 5, true)), r#"{"model":{"provider":"claude-code","model":"opus"}}"#);
    }
}
