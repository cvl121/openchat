//! The `chunks` table and the full-text index over it: writing passages, taking them out,
//! and reading one back as it was written.
//!
//! A passage is stored twice over. `chunks` has its text; `fts` has the words of that text
//! and points back by row number. `fts` does not keep the two in step by itself (it is an
//! external-content table), so every insert and every delete here does both.

use crate::chat_file::Role;
use crate::chunking::{CHUNK_CHARS, chunk_text};
use crate::error::IndexResult;
use crate::text::{index_text, on_one_line};
use openchat_core::js_compat::js_trim;
use openchat_core::text::truncate_chars;
use rusqlite::{Connection, OptionalExtension, Statement, params};

/// Of the question indexed with each passage of its reply, in characters.
const QUESTION_CHARS: usize = 400;

/// A text to index: a message of a conversation, or a piece of a document.
pub(crate) struct Passage<'a> {
    /// The message's index in its conversation, or the piece's number in its document.
    pub seq: i64,
    /// "user" or "assistant"; empty for a document.
    pub role: &'a str,
    /// The message's `send_date`; empty for a document.
    pub date: &'a str,
    /// The text itself. One longer than `CHUNK_CHARS` characters becomes several rows.
    pub text: &'a str,
    /// For a reply: the question it answers.
    pub question: Option<&'a str>,
}

/// Index passages. A reply is indexed together with the question it answers
/// (`question`, shortened): the question names the subject, the reply holds
/// the answer, and a search has to find the two as one. `lead` is where the
/// passage's own text starts.
pub(crate) fn insert_passages(conn: &Connection, source_id: i64, passages: &[Passage<'_>]) -> IndexResult<()> {
    let mut insert =
        conn.prepare("INSERT INTO chunks(source_id, seq, part, role, date, body, raw, lead) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)")?;
    let mut index = conn.prepare("INSERT INTO fts(rowid, body) VALUES (?1, ?2)")?;
    for passage in passages {
        let question = passage.question.map(|q| truncate_chars(&on_one_line(q), QUESTION_CHARS).to_owned()).unwrap_or_default();
        let prefix = if question.is_empty() { String::new() } else { format!("{question}\n\n") };
        // In UTF-16 code units: that is the unit of the column in schema version 2, and
        // `passage_text` below, the only reader, counts in it too
        let lead = prefix.encode_utf16().count() as i64;
        for (part, piece) in chunk_text(passage.text, CHUNK_CHARS).iter().enumerate() {
            let full = format!("{prefix}{piece}");
            let body = index_text(&full);
            // The original is kept only where segmentation changed the text
            let raw = (body != full).then_some(&full);
            insert.execute(params![source_id, passage.seq, part as i64, passage.role, passage.date, body, raw, lead])?;
            index.execute(params![conn.last_insert_rowid(), body])?;
        }
    }
    Ok(())
}

/// A stored passage's parts: the question indexed with it (if any) and its own text.
/// `body`, `raw` and `lead` are the columns of its row.
pub(crate) fn passage_text(body: String, raw: Option<String>, lead: i64) -> (String, String) {
    let full = raw.unwrap_or(body);
    // `lead` counts UTF-16 units; it always falls between two characters
    let mut units = 0i64;
    let mut at = full.len();
    for (index, c) in full.char_indices() {
        if units >= lead {
            at = index;
            break;
        }
        units += c.len_utf16() as i64;
    }
    (js_trim(&full[..at]).to_owned(), full[at..].to_owned())
}

/// Remove a source's passages (all, or those of messages from `from_seq` on).
pub(crate) fn delete_chunks(conn: &Connection, source_id: i64, from_seq: i64) -> IndexResult<()> {
    let rows: Vec<(i64, String)> = conn
        .prepare("SELECT id, body FROM chunks WHERE source_id = ?1 AND seq >= ?2")?
        .query_map(params![source_id, from_seq], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let mut unindex = conn.prepare("INSERT INTO fts(fts, rowid, body) VALUES ('delete', ?1, ?2)")?;
    for (id, body) in rows {
        unindex.execute(params![id, body])?;
    }
    conn.execute("DELETE FROM chunks WHERE source_id = ?1 AND seq >= ?2", params![source_id, from_seq])?;
    Ok(())
}

/// How many passages the index holds, of every kind.
pub(crate) fn count_passages(conn: &Connection) -> IndexResult<i64> {
    Ok(conn.query_row("SELECT COUNT(*) n FROM chunks", [], |row| row.get(0))?)
}

/// A prepared lookup of what one message of a conversation says: the own text of its first
/// passage (a long message's first `CHUNK_CHARS` characters or so), without the question
/// indexed in front of it. Prepared once and asked many times: indexing asks it for the
/// question before each new reply, a search for the reply after each question it found.
pub(crate) struct OwnText<'conn> {
    lookup: Statement<'conn>,
    role: Role,
}

impl<'conn> OwnText<'conn> {
    /// A lookup that finds only messages `role` wrote.
    pub fn prepare(conn: &'conn Connection, role: Role) -> IndexResult<Self> {
        let lookup = conn.prepare("SELECT body, raw, lead FROM chunks WHERE source_id = ?1 AND seq = ?2 AND part = 0 AND role = ?3")?;
        Ok(Self { lookup, role })
    }

    /// The text of message `seq` of a source. None when that message is not indexed (it is
    /// empty, or a system note), or was written by the other role.
    pub fn at(&mut self, source_id: i64, seq: i64) -> IndexResult<Option<String>> {
        let row = self
            .lookup
            .query_row(params![source_id, seq, self.role.as_str()], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .optional()?;
        Ok(row.map(|(body, raw, lead)| passage_text(body, raw, lead).1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_passage_comes_back_in_its_two_parts() {
        let split = |full: &str, lead: i64| passage_text(String::new(), Some(full.to_owned()), lead);
        assert_eq!(split("just text", 0), (String::new(), "just text".to_owned()));
        assert_eq!(split("asked\n\nanswer", 7), ("asked".to_owned(), "answer".to_owned()));
        // An emoji is two UTF-16 units, an ideograph one
        assert_eq!(split("😀予\n\n算", 5), ("😀予".to_owned(), "算".to_owned()));
        assert_eq!(split("short", 99), ("short".to_owned(), String::new()));
        // Without an original the indexed text is the text
        assert_eq!(passage_text("q\n\nbody".to_owned(), None, 3), ("q".to_owned(), "body".to_owned()));
    }
}
