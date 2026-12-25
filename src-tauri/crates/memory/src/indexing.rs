//! Indexing: bringing the passages of one conversation or one document up to
//! date with its file.
//!
//! `sync_pass` calls these for every file of the two folders, and `documents` for a document
//! that has just been added. Each returns at once for a file that is as it was indexed
//! (`files::Stat`); otherwise it reads the file, cuts it into passages (`chat_file`,
//! `chunking`) and writes them with the file's new state in one transaction (`database`).

use crate::chat_file::{ChatMessage, Role, parse_chat_lines, questions_for, split_lines};
use crate::chunking::{CHUNK_CHARS, chunk_text};
use crate::database::{
    OwnText, Passage, Source, add_source, delete_chunks, insert_passages, record_chat, record_document, source_row, transaction,
};
use crate::error::IndexResult;
use crate::files::{Stat, decode_document_bytes, digest_of, hash_prefix, hex, verify_grown_prefix};
use crate::kind::Kind;
use crate::text::on_one_line;
use openchat_core::DataFolder;
use openchat_core::text::truncate_chars;
use rusqlite::Connection;
use sha2::Digest;
use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};

/// The title a conversation without one goes by: the start of its first question.
fn title_from(first_user: Option<&ChatMessage>) -> String {
    first_user.map(|m| truncate_chars(&on_one_line(&m.text), 64).to_owned()).unwrap_or_default()
}

/// The messages as passages to index, each reply with the question `questions` has for it.
fn passages_of<'a>(messages: &'a [ChatMessage], questions: &'a HashMap<i64, String>) -> Vec<Passage<'a>> {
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
/// by appended lines: when the SHA-256 digest of the part already indexed still
/// matches byte for byte, only the new lines are read. Anything else (an edit,
/// a delete, a rewrite) re-reads the file. True when the index was changed.
///
/// Opens the file once and takes its [`Stat`] from that handle so concurrent
/// edits or atomic rewrites between directory listing and indexing cannot record
/// mismatched `(size, mtime)` metadata.
pub(crate) fn index_chat(conn: &Connection, data: &DataFolder, file: &str) -> IndexResult<bool> {
    let full = data.assistant_chats_dir().join(file);
    let mut handle = match File::open(&full) {
        Ok(handle) => handle,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(err) => return Err(err.into()),
    };
    let stat = Stat::from_metadata(&handle.metadata()?)?;
    let known = source_row(conn, Kind::Chat, file)?;
    if let Some(known) = &known
        && known.size == stat.size
        && known.mtime == stat.mtime
        && !known.tail.is_empty()
    {
        if !stat.is_recent() {
            return Ok(false);
        }
        if let Some((hasher, _)) = hash_prefix(&mut handle, stat.size as u64)?
            && hex(&hasher.finalize()) == known.tail
        {
            return Ok(false);
        }
    }

    if let Some(known) = &known
        && let Some(mut hasher) = verify_grown_prefix(&mut handle, known.size, &known.tail, stat.size)?
    {
        let mut added = Vec::new();
        (&mut handle).take((stat.size - known.size) as u64).read_to_end(&mut added)?;
        // A line still being written has no newline yet: leave it for next time
        let Some(end) = added.iter().rposition(|byte| *byte == b'\n').map(|at| at + 1) else { return Ok(false) };
        let complete = &added[..end];
        hasher.update(complete);
        let new_tail = hex(&hasher.finalize());
        let text = String::from_utf8_lossy(complete);
        let parsed = parse_chat_lines(&split_lines(&text), known.next_seq, false);
        let questions = {
            // The question a new reply answers may have been indexed on an earlier pass
            let mut stored = OwnText::prepare(conn, Role::User)?;
            questions_for(&parsed.messages, |seq| -> IndexResult<String> { Ok(stored.at(known.id, seq)?.unwrap_or_default()) })?
        };
        let title = if known.title.is_empty() {
            match parsed.messages.iter().find(|m| m.role == Role::User) {
                Some(first_user) => title_from(Some(first_user)),
                None => String::new(),
            }
        } else {
            known.title.clone()
        };
        transaction(conn, |tx| {
            insert_passages(tx, known.id, &passages_of(&parsed.messages, &questions))?;
            record_chat(
                tx,
                &Source {
                    id: known.id,
                    title,
                    size: known.size + end as i64,
                    mtime: if end == added.len() { stat.mtime } else { 0.0 }, // a partial line remains: look again
                    tail: new_tail,
                    next_seq: parsed.next_seq,
                },
            )
        })?;
        return Ok(true);
    }

    // Read the whole file from the same open handle, an unfinished last line included:
    // a line still being written does not parse and is skipped, and because the indexed
    // part then does not end in a newline, the next change re-reads the file.
    handle.seek(SeekFrom::Start(0))?;
    let mut buffer = Vec::new();
    handle.read_to_end(&mut buffer)?;
    let end_meta = handle.metadata()?;
    let end_stat = Stat::from_metadata(&end_meta)?;
    // The conversation may have been deleted while the file was being read (its
    // index entry goes with it, see `Memory::forget_chat`): then there is nothing to index
    if !full.exists() {
        return Ok(false);
    }
    let text = String::from_utf8_lossy(&buffer);
    let parsed = parse_chat_lines(&split_lines(&text), 0, true);
    let questions = questions_for(&parsed.messages, |_| -> IndexResult<String> { Ok(String::new()) })?;
    let title =
        if parsed.title.is_empty() { title_from(parsed.messages.iter().find(|m| m.role == Role::User)) } else { parsed.title.clone() };
    let digest = digest_of(&buffer);
    transaction(conn, |tx| {
        // Looked up again, not taken from before the read: an entry removed in
        // the meantime must not have passages written under its old id, which the
        // next new source could be given
        let id = match source_row(tx, Kind::Chat, file)? {
            Some(row) => {
                delete_chunks(tx, row.id, 0)?;
                row.id
            }
            None => add_source(tx, Kind::Chat, file)?,
        };
        insert_passages(tx, id, &passages_of(&parsed.messages, &questions))?;
        record_chat(
            tx,
            &Source { id, title, size: buffer.len() as i64, mtime: end_stat.mtime, tail: digest, next_seq: parsed.next_seq },
        )
    })?;
    Ok(true)
}

/// Bring one document's passages up to date. A document that has changed is read whole
/// from a single open file handle. True when the index was changed.
pub(crate) fn index_document(conn: &Connection, data: &DataFolder, file: &str) -> IndexResult<bool> {
    let full = data.documents_dir().join(file);
    let mut handle = match File::open(&full) {
        Ok(handle) => handle,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(err) => return Err(err.into()),
    };
    let stat = Stat::from_metadata(&handle.metadata()?)?;
    let known = source_row(conn, Kind::Doc, file)?;
    if let Some(known) = &known
        && known.size == stat.size
        && known.mtime == stat.mtime
        && !known.tail.is_empty()
    {
        if !stat.is_recent() {
            return Ok(false);
        }
        if let Some((hasher, _)) = hash_prefix(&mut handle, stat.size as u64)?
            && hex(&hasher.finalize()) == known.tail
        {
            return Ok(false);
        }
    }
    handle.seek(SeekFrom::Start(0))?;
    let mut bytes = Vec::new();
    handle.read_to_end(&mut bytes)?;
    let end_stat = Stat::from_metadata(&handle.metadata()?)?;
    if !full.exists() {
        return Ok(false);
    }
    let decoded = decode_document_bytes(&bytes).unwrap_or_else(|| String::from_utf8_lossy(&bytes).into_owned());
    let pieces = chunk_text(&decoded, CHUNK_CHARS);
    let digest = digest_of(&bytes);
    transaction(conn, |tx| {
        let id = match source_row(tx, Kind::Doc, file)? {
            Some(known) => {
                delete_chunks(tx, known.id, 0)?;
                known.id
            }
            None => add_source(tx, Kind::Doc, file)?,
        };
        let passages: Vec<Passage<'_>> = pieces
            .iter()
            .enumerate()
            .map(|(seq, piece)| Passage { seq: seq as i64, role: "", date: "", text: piece, question: None })
            .collect();
        insert_passages(tx, id, &passages)?;
        record_document(tx, id, file, bytes.len() as i64, end_stat.mtime, &digest)
    })?;
    Ok(true)
}
