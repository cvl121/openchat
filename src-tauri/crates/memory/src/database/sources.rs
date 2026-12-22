//! The `sources` table: which conversations and documents are indexed, and what each file
//! looked like when it was.

use super::passages::delete_chunks;
use super::transaction;
use crate::error::IndexResult;
use crate::kind::Kind;
use rusqlite::{Connection, OptionalExtension, params};

/// A conversation or a document as the index knows it: a row of `sources` without its kind
/// and name, which the caller has. The columns are described at the schema (`database::SCHEMA`).
#[derive(Debug, Clone)]
pub(crate) struct Source {
    /// The row's number, which its passages carry.
    pub id: i64,
    /// What the source is called in a result.
    pub title: String,
    /// The file's size, in bytes, when it was indexed.
    pub size: i64,
    /// The file's modification time when it was indexed, in milliseconds since 1970.
    pub mtime: f64,
    /// A conversation's last indexed bytes in hex; empty for a document.
    pub tail: String,
    /// The `seq` the next message of a conversation will have; 0 for a document.
    pub next_seq: i64,
}

/// The source of this kind and file name, if it is indexed.
pub(crate) fn source_row(conn: &Connection, kind: Kind, name: &str) -> IndexResult<Option<Source>> {
    let row = conn
        .query_row(
            "SELECT id, title, size, mtime, tail, next_seq FROM sources WHERE kind = ?1 AND ref = ?2",
            params![kind.as_str(), name],
            |row| {
                Ok(Source {
                    id: row.get(0)?,
                    title: row.get(1)?,
                    size: row.get(2)?,
                    mtime: row.get(3)?,
                    tail: row.get(4)?,
                    next_seq: row.get(5)?,
                })
            },
        )
        .optional()?;
    Ok(row)
}

/// A new source of this kind and file name, with nothing recorded about its file yet. Returns
/// its id.
pub(crate) fn add_source(conn: &Connection, kind: Kind, name: &str) -> IndexResult<i64> {
    conn.execute("INSERT INTO sources(kind, ref) VALUES (?1, ?2)", params![kind.as_str(), name])?;
    Ok(conn.last_insert_rowid())
}

/// Record what a conversation's file looked like when its passages were written: everything
/// in `chat` is stored under `chat.id`.
pub(crate) fn record_chat(conn: &Connection, chat: &Source) -> IndexResult<()> {
    conn.execute(
        "UPDATE sources SET title = ?1, size = ?2, mtime = ?3, tail = ?4, next_seq = ?5 WHERE id = ?6",
        params![chat.title, chat.size, chat.mtime, chat.tail, chat.next_seq, chat.id],
    )?;
    Ok(())
}

/// Record what a document's file looked like when its passages were written. A document has
/// no `tail` and no `next_seq`: it is read whole whenever it changes.
pub(crate) fn record_document(conn: &Connection, id: i64, title: &str, size: i64, mtime: f64) -> IndexResult<()> {
    conn.execute("UPDATE sources SET title = ?1, size = ?2, mtime = ?3 WHERE id = ?4", params![title, size, mtime, id])?;
    Ok(())
}

/// The file names of every indexed source of a kind.
pub(crate) fn source_names(conn: &Connection, kind: Kind) -> IndexResult<Vec<String>> {
    let names = conn
        .prepare("SELECT ref FROM sources WHERE kind = ?1")?
        .query_map([kind.as_str()], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(names)
}

/// How many sources of a kind are indexed.
pub(crate) fn count_sources(conn: &Connection, kind: Kind) -> IndexResult<i64> {
    Ok(conn.query_row("SELECT COUNT(*) n FROM sources WHERE kind = ?1", [kind.as_str()], |row| row.get(0))?)
}

/// Every indexed document's file name, with the number of passages it has.
pub(crate) fn passages_per_document(conn: &Connection) -> IndexResult<Vec<(String, i64)>> {
    let found = conn
        .prepare("SELECT s.ref, COUNT(c.id) n FROM sources s LEFT JOIN chunks c ON c.source_id = s.id WHERE s.kind = ?1 GROUP BY s.id")?
        .query_map([Kind::Doc.as_str()], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(found)
}

/// Take a source and its passages out of the index, in one step. A source that is not indexed
/// is not an error.
///
/// This is how a deleted conversation or document stops being found: `Memory::forget_chat`
/// and `Memory::remove_document` call it at once, a pass over the files calls it for every
/// file that is gone, and a search calls it when it comes upon one.
pub(crate) fn forget(conn: &Connection, kind: Kind, name: &str) -> IndexResult<()> {
    transaction(conn, |tx| {
        let Some(row) = source_row(tx, kind, name)? else { return Ok(()) };
        delete_chunks(tx, row.id, 0)?;
        tx.execute("DELETE FROM sources WHERE id = ?1", [row.id])?;
        Ok(())
    })
}
