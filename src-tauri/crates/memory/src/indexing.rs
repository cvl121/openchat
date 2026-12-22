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
use crate::files::{Stat, indexed_end, read_range, tail_of};
use crate::kind::Kind;
use crate::text::on_one_line;
use openchat_core::DataFolder;
use openchat_core::text::truncate_chars;
use rusqlite::Connection;
use std::collections::HashMap;
use std::fs;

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
/// by appended lines: when the part already indexed is still there byte for
/// byte, only the new lines are read. Anything else (an edit, a delete, a
/// rewrite) re-reads the file. True when the index was changed.
///
/// `stat` is the file's state as the caller found it when it listed the folder.
pub(crate) fn index_chat(conn: &Connection, data: &DataFolder, file: &str, stat: Stat) -> IndexResult<bool> {
    let full = data.assistant_chats_dir().join(file);
    let known = source_row(conn, Kind::Chat, file)?;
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
        let mut tail = before;
        tail.extend_from_slice(complete);
        transaction(conn, |tx| {
            insert_passages(tx, known.id, &passages_of(&parsed.messages, &questions))?;
            record_chat(
                tx,
                &Source {
                    id: known.id,
                    title,
                    size: known.size + end as i64,
                    mtime: if end == added.len() { stat.mtime } else { 0.0 }, // a partial line remains: look again
                    tail: tail_of(&tail),
                    next_seq: parsed.next_seq,
                },
            )
        })?;
        return Ok(true);
    }

    // The whole file, an unfinished last line included: a line still being
    // written does not parse and is skipped, and because the indexed part then
    // does not end in a newline, the next change re-reads the file.
    let buffer = fs::read(&full)?;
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
            &Source { id, title, size: buffer.len() as i64, mtime: stat.mtime, tail: tail_of(&buffer), next_seq: parsed.next_seq },
        )
    })?;
    Ok(true)
}

/// Bring one document's passages up to date. A document that has changed is read whole.
/// True when the index was changed.
///
/// `stat` is the file's state as the caller found it. The file is read as UTF-8; bytes that
/// are not are replaced, not refused.
pub(crate) fn index_document(conn: &Connection, data: &DataFolder, file: &str, stat: Stat) -> IndexResult<bool> {
    let known = source_row(conn, Kind::Doc, file)?;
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
            None => add_source(tx, Kind::Doc, file)?,
        };
        let passages: Vec<Passage<'_>> = pieces
            .iter()
            .enumerate()
            .map(|(seq, piece)| Passage { seq: seq as i64, role: "", date: "", text: piece, question: None })
            .collect();
        insert_passages(tx, id, &passages)?;
        record_document(tx, id, file, stat.size, stat.mtime)
    })?;
    Ok(true)
}
