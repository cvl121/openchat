//! Indexing: bringing the passages of one conversation or one document up to
//! date with its file.

use crate::database::{Outcome, Passage, Source, delete_chunks, insert_passages, passage_text, source_row, transaction};
use crate::text::{CHUNK_CHARS, ChatMessage, Role, chunk_text, on_one_line, parse_chat_lines, questions_for, split_lines};
use openchat_core::DataFolder;
use openchat_core::text::truncate_chars;
use rusqlite::{Connection, OptionalExtension, params};
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;
use std::time::UNIX_EPOCH;

/// How much of the end of a conversation file is remembered, to tell a file
/// that has only grown from one that was rewritten.
const TAIL_BYTES: u64 = 64;

/// What is compared to tell whether a file has changed since it was indexed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Stat {
    pub size: i64,
    /// Milliseconds since 1970 with the fraction the file system keeps: the
    /// number Node calls `mtimeMs`, made the same way (seconds × 1000 +
    /// nanoseconds ÷ 1 000 000), so the same file gives the same number every
    /// time and equality is a fair test.
    pub mtime: f64,
}

impl Stat {
    pub fn of(path: &Path) -> io::Result<Self> {
        let meta = fs::metadata(path)?;
        let millis = |d: std::time::Duration| d.as_secs() as f64 * 1e3 + f64::from(d.subsec_nanos()) / 1e6;
        let mtime = match meta.modified()?.duration_since(UNIX_EPOCH) {
            Ok(since) => millis(since),
            Err(before) => -millis(before.duration()),
        };
        Ok(Self { size: meta.len() as i64, mtime })
    }
}

/// A file found in a folder, as it was when the folder was listed.
#[derive(Debug, Clone)]
pub(crate) struct Listed {
    pub file: String,
    pub stat: Stat,
}

/// Regular files of a folder that `accept` lets through, with their stats.
pub(crate) fn list_files(dir: &Path, accept: impl Fn(&str) -> bool) -> Vec<Listed> {
    let Ok(entries) = fs::read_dir(dir) else { return Vec::new() };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        // A name that is not Unicode is no name the index could keep
        let Ok(file) = entry.file_name().into_string() else { continue };
        // The entry's own type: a link to a file is not a file of this folder
        if file.starts_with('.') || !entry.file_type().is_ok_and(|kind| kind.is_file()) || !accept(&file) {
            continue;
        }
        if let Ok(stat) = Stat::of(&dir.join(&file)) {
            out.push(Listed { file, stat });
        }
    }
    // By name, as Node lists a folder (libuv sorts what the system hands it):
    // the files are indexed in this order, and of two passages that rank the
    // same the one indexed first is found first. A conversation's name starts
    // with its date, so that is the older one, on every system.
    out.sort_by(|a, b| a.file.cmp(&b.file));
    out
}

pub(crate) fn is_chat_file(name: &str) -> bool {
    name.to_lowercase().ends_with(".jsonl")
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes.iter().fold(String::with_capacity(bytes.len() * 2), |mut out, byte| {
        let _ = write!(out, "{byte:02x}");
        out
    })
}

fn tail_of(bytes: &[u8]) -> String {
    hex(&bytes[bytes.len().saturating_sub(TAIL_BYTES as usize)..])
}

/// Bytes [from, to) of a file (fewer when the file ends before `to`).
fn read_range(full: &Path, from: u64, to: u64) -> io::Result<Vec<u8>> {
    let mut file = File::open(full)?;
    file.seek(SeekFrom::Start(from))?;
    let mut buffer = Vec::new();
    file.take(to.saturating_sub(from)).read_to_end(&mut buffer)?;
    Ok(buffer)
}

/// The end of the indexed part of a conversation that has only grown since: the
/// part that was indexed (`size` bytes ending in `tail`) is still there byte
/// for byte. None when it is not, or when the file has not grown.
fn indexed_end(full: &Path, size: i64, tail: &str, stat: Stat) -> io::Result<Option<Vec<u8>>> {
    if !(size > 0 && stat.size > size) {
        return Ok(None);
    }
    let size = size as u64;
    let end = read_range(full, size - TAIL_BYTES.min(size), size)?;
    Ok((hex(&end) == tail && end.last() == Some(&b'\n')).then_some(end))
}

/// The title a conversation without one goes by: the start of its first question.
fn title_from(first_user: Option<&ChatMessage>) -> String {
    first_user.map(|m| truncate_chars(&on_one_line(&m.text), 64).to_owned()).unwrap_or_default()
}

fn passages_of<'a>(messages: &'a [ChatMessage], questions: &'a std::collections::HashMap<i64, String>) -> Vec<Passage<'a>> {
    messages
        .iter()
        .map(|m| Passage {
            seq: m.seq,
            role: m.role.as_str(),
            date: &m.date,
            text: &m.text,
            question: questions.get(&m.seq).map(String::as_str),
        })
        .collect()
}

/// Bring one conversation's passages up to date. A conversation mostly grows
/// by appended lines: when the part already indexed is still there byte for
/// byte, only the new lines are read. Anything else (an edit, a delete, a
/// rewrite) re-reads the file. True when the index was changed.
pub(crate) fn index_chat(conn: &Connection, data: &DataFolder, file: &str, stat: Stat) -> Outcome<bool> {
    let full = data.assistant_chats_dir().join(file);
    let known = source_row(conn, "chat", file)?;
    if known.as_ref().is_some_and(|known| known.size == stat.size && known.mtime == stat.mtime) {
        return Ok(false);
    }

    if let Some(known) = &known
        && let Some(before) = indexed_end(&full, known.size, &known.tail, stat)?
    {
        let added = read_range(&full, known.size as u64, stat.size as u64)?;
        // A line still being written has no newline yet: leave it for next time
        let Some(end) = added.iter().rposition(|byte| *byte == b'\n').map(|at| at + 1) else { return Ok(false) };
        let complete = &added[..end];
        let text = String::from_utf8_lossy(complete);
        let parsed = parse_chat_lines(&split_lines(&text), known.next_seq, false);
        let questions = {
            let mut stored =
                conn.prepare("SELECT body, raw, lead FROM chunks WHERE source_id = ?1 AND seq = ?2 AND part = 0 AND role = 'user'")?;
            questions_for(&parsed.messages, |seq| -> Outcome<String> {
                let row = stored.query_row(params![known.id, seq], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?))).optional()?;
                Ok(row.map(|(body, raw, lead)| passage_text(body, raw, lead).1).unwrap_or_default())
            })?
        };
        let title = if known.title.is_empty() {
            match parsed.messages.iter().find(|m| m.role == Role::User) {
                Some(first_user) => title_from(Some(first_user)),
                None => String::new(),
            }
        } else {
            known.title.clone()
        };
        let mut tail = before;
        tail.extend_from_slice(complete);
        transaction(conn, |tx| {
            insert_passages(tx, known.id, &passages_of(&parsed.messages, &questions))?;
            tx.execute(
                "UPDATE sources SET title = ?1, size = ?2, mtime = ?3, tail = ?4, next_seq = ?5 WHERE id = ?6",
                params![
                    title,
                    known.size + end as i64,
                    if end == added.len() { stat.mtime } else { 0.0 }, // a partial line remains: look again
                    tail_of(&tail),
                    parsed.next_seq,
                    known.id
                ],
            )?;
            Ok(())
        })?;
        return Ok(true);
    }

    // The whole file, an unfinished last line included: a line still being
    // written does not parse and is skipped, and because the indexed part then
    // does not end in a newline, the next change re-reads the file.
    let buffer = fs::read(&full)?;
    // The conversation may have been deleted while the file was being read (its
    // index entry goes with it, see `forget_chat`): then there is nothing to index
    if !full.exists() {
        return Ok(false);
    }
    let text = String::from_utf8_lossy(&buffer);
    let parsed = parse_chat_lines(&split_lines(&text), 0, true);
    let questions = questions_for(&parsed.messages, |_| -> Outcome<String> { Ok(String::new()) })?;
    let title =
        if parsed.title.is_empty() { title_from(parsed.messages.iter().find(|m| m.role == Role::User)) } else { parsed.title.clone() };
    transaction(conn, |tx| {
        // Looked up again, not taken from before the read: an entry removed in
        // the meantime must not have passages written under its old id, which the
        // next new source could be given
        let id = match source_row(tx, "chat", file)? {
            Some(row) => {
                delete_chunks(tx, row.id, 0)?;
                row.id
            }
            None => {
                tx.execute("INSERT INTO sources(kind, ref) VALUES ('chat', ?1)", [file])?;
                tx.last_insert_rowid()
            }
        };
        insert_passages(tx, id, &passages_of(&parsed.messages, &questions))?;
        tx.execute(
            "UPDATE sources SET title = ?1, size = ?2, mtime = ?3, tail = ?4, next_seq = ?5 WHERE id = ?6",
            params![title, buffer.len() as i64, stat.mtime, tail_of(&buffer), parsed.next_seq, id],
        )?;
        Ok(())
    })?;
    Ok(true)
}

/// Bring one document's passages up to date. True when the index was changed.
pub(crate) fn index_document(conn: &Connection, data: &DataFolder, file: &str, stat: Stat) -> Outcome<bool> {
    let known = source_row(conn, "doc", file)?;
    if known.as_ref().is_some_and(|known| known.size == stat.size && known.mtime == stat.mtime) {
        return Ok(false);
    }
    let bytes = fs::read(data.documents_dir().join(file))?;
    let text = String::from_utf8_lossy(&bytes);
    let pieces = chunk_text(&text, CHUNK_CHARS);
    transaction(conn, |tx| {
        let id = match &known {
            Some(known) => {
                delete_chunks(tx, known.id, 0)?;
                known.id
            }
            None => {
                tx.execute("INSERT INTO sources(kind, ref) VALUES ('doc', ?1)", [file])?;
                tx.last_insert_rowid()
            }
        };
        let passages: Vec<Passage<'_>> = pieces
            .iter()
            .enumerate()
            .map(|(seq, piece)| Passage { seq: seq as i64, role: "", date: "", text: piece, question: None })
            .collect();
        insert_passages(tx, id, &passages)?;
        tx.execute("UPDATE sources SET title = ?1, size = ?2, mtime = ?3 WHERE id = ?4", params![file, stat.size, stat.mtime, id])?;
        Ok(())
    })?;
    Ok(true)
}

/// Whether the passages of a source can be used: Some(true) when its file is
/// as it was indexed (or has only grown), Some(false) when it has changed
/// since (what was indexed may be text the user has edited or deleted), None
/// when it is gone.
pub(crate) fn source_is_current(data: &DataFolder, kind: &str, name: &str, known: &Source) -> Option<bool> {
    let dir = if kind == "chat" { data.assistant_chats_dir() } else { data.documents_dir() };
    let full = dir.join(name);
    let stat = Stat::of(&full).ok()?;
    if known.size == stat.size && known.mtime == stat.mtime {
        return Some(true);
    }
    if kind != "chat" {
        return Some(false);
    }
    Some(indexed_end(&full, known.size, &known.tail, stat).ok()?.is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_that_only_grew_is_told_from_one_that_was_rewritten() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("chat.jsonl");
        let first = b"{}\n{\"mes\":\"one\"}\n";
        fs::write(&file, first).unwrap();
        let tail = tail_of(first);
        let size = first.len() as i64;
        let stat = || Stat::of(&file).unwrap();

        // Not grown: nothing to say
        assert_eq!(indexed_end(&file, size, &tail, stat()).unwrap(), None);
        // Grown, the indexed part untouched
        fs::write(&file, [first.as_slice(), b"{\"mes\":\"two\"}\n"].concat()).unwrap();
        assert_eq!(indexed_end(&file, size, &tail, stat()).unwrap().as_deref(), Some(first.as_slice()));
        // Longer, but what was indexed is no longer what is there
        fs::write(&file, b"{}\n{\"mes\":\"ONE\"}\n{\"mes\":\"two\"}\n").unwrap();
        assert_eq!(indexed_end(&file, size, &tail, stat()).unwrap(), None);
        // An indexed part that did not end a line is never extended
        let partial = b"{}\n{\"mes\":\"on";
        fs::write(&file, [partial.as_slice(), b"e\"}\n"].concat()).unwrap();
        assert_eq!(indexed_end(&file, partial.len() as i64, &tail_of(partial), stat()).unwrap(), None);
    }

    #[test]
    fn the_tail_is_the_last_bytes_in_hex() {
        assert_eq!(tail_of(b"\x00\xffA\n"), "00ff410a");
        assert_eq!(tail_of(&[b'x'; 100]).len(), 128);
        assert_eq!(tail_of(b""), "");
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("f");
        fs::write(&file, b"0123456789").unwrap();
        assert_eq!(read_range(&file, 2, 5).unwrap(), b"234");
        assert_eq!(read_range(&file, 8, 50).unwrap(), b"89");
        assert_eq!(read_range(&file, 5, 5).unwrap(), b"");
    }

    #[test]
    fn the_time_of_a_file_reads_the_same_twice() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("f.txt");
        fs::write(&file, b"x").unwrap();
        let first = Stat::of(&file).unwrap();
        let second = Stat::of(&file).unwrap();
        assert_eq!(first, second);
        assert_eq!(first.size, 1);
        // Milliseconds, of a time that is not long ago
        let now = std::time::SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs_f64() * 1e3;
        assert!((now - first.mtime).abs() < 60_000.0, "{} vs {now}", first.mtime);
    }
}
