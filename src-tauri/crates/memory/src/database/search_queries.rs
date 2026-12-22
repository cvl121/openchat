//! What a search asks of the full-text index: how many passages there are and how many hold
//! a term, the best-ranked rows for a question, and which of those rows hold which term.
//!
//! `search.rs` decides what to do with the answers. A "phrase" here is a term as a `MATCH`
//! string (`text::match_phrase`).

use super::sources::Source;
use crate::error::IndexResult;
use crate::kind::Kind;
use rusqlite::types::Value as Sql;
use rusqlite::{Connection, Statement, params_from_iter};

/// The messages the prompt already carries, as rows: those of one conversation from a
/// message index on. A search leaves them out of everything it counts and finds.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Carried {
    /// The conversation (`sources.id`).
    pub source_id: i64,
    /// The first message index that is carried.
    pub from_seq: i64,
}

/// The passages `Carried` describes. Its two parameters are the source and the message index.
const IS_CARRIED: &str = "SELECT id FROM chunks WHERE source_id = ? AND seq >= ?";

fn text(s: &str) -> Sql {
    Sql::Text(s.to_owned())
}

/// One `?` for each kind, for an `IN (…)` list.
fn kind_placeholders(kinds: &[Kind]) -> String {
    vec!["?"; kinds.len()].join(", ")
}

fn kind_args(kinds: &[Kind]) -> impl Iterator<Item = Sql> + '_ {
    kinds.iter().map(|kind| text(kind.as_str()))
}

fn carried_args(first: Option<Sql>, carried: Carried) -> Vec<Sql> {
    first.into_iter().chain([Sql::Integer(carried.source_id), Sql::Integer(carried.from_seq)]).collect::<Vec<_>>()
}

fn count(conn: &Connection, sql: &str, args: Vec<Sql>) -> IndexResult<i64> {
    Ok(conn.query_row(sql, params_from_iter(args), |row| row.get(0))?)
}

/// How many passages the sources of `kinds` hold, not counting those `carried`.
pub(crate) fn count_passages_in(conn: &Connection, kinds: &[Kind], carried: Option<Carried>) -> IndexResult<i64> {
    let kind_placeholders = kind_placeholders(kinds);
    let mut total = count(
        conn,
        &format!("SELECT COUNT(*) n FROM chunks c JOIN sources s ON s.id = c.source_id WHERE s.kind IN ({kind_placeholders})"),
        kind_args(kinds).collect(),
    )?;
    if let Some(carried) = carried {
        total -= count(conn, &format!("SELECT COUNT(*) n FROM ({IS_CARRIED})"), carried_args(None, carried))?;
    }
    Ok(total)
}

/// How many passages of the sources of `kinds` hold `phrase`, not counting those `carried`.
pub(crate) fn count_passages_with(conn: &Connection, phrase: &str, kinds: &[Kind], carried: Option<Carried>) -> IndexResult<i64> {
    let kind_placeholders = kind_placeholders(kinds);
    let all_with = format!(
        "SELECT COUNT(*) n FROM fts JOIN chunks c ON c.id = fts.rowid JOIN sources s ON s.id = c.source_id WHERE fts MATCH ? AND s.kind IN ({kind_placeholders})"
    );
    let carried_with = format!("SELECT COUNT(*) n FROM fts WHERE fts MATCH ? AND rowid IN ({IS_CARRIED})");
    let mut with = count(conn, &all_with, std::iter::once(text(phrase)).chain(kind_args(kinds)).collect())?;
    if let Some(carried) = carried {
        with -= count(conn, &carried_with, carried_args(Some(text(phrase)), carried))?;
    }
    Ok(with)
}

/// A passage the full-text index ranked for a question: its row of `chunks`, with the row of
/// `sources` it belongs to.
pub(crate) struct Candidate {
    /// `chunks.id`.
    pub id: i64,
    /// `chunks.source_id`.
    pub source_id: i64,
    /// The message's index in its conversation, or the piece's number in its document.
    pub seq: i64,
    /// "user" or "assistant"; empty for a document.
    pub role: String,
    /// The message's `send_date`; empty for a document.
    pub date: String,
    /// The indexed text; with `raw` and `lead`, what `passage_text` takes.
    pub body: String,
    /// The text as written, where the indexed form differs.
    pub raw: Option<String>,
    /// Where the passage's own text starts, in UTF-16 units.
    pub lead: i64,
    /// Whether it is from a conversation or a document.
    pub kind: Kind,
    /// The source's file name.
    pub file: String,
    /// The source's row.
    pub source: Source,
}

/// The `limit` best passages of the sources of `kinds` that match `any_term` (the question's
/// phrases joined by `OR`), best first by BM25. Passages of the conversation `excluded` from
/// message `excluded_from` on are left out; an empty `excluded` leaves out none.
pub(crate) fn candidates(
    conn: &Connection,
    any_term: &str,
    kinds: &[Kind],
    excluded: &str,
    excluded_from: i64,
    limit: i64,
) -> IndexResult<Vec<Candidate>> {
    let kind_placeholders = kind_placeholders(kinds);
    let rows: Vec<Candidate> = conn
        .prepare(&format!(
            "SELECT c.id, c.source_id, c.seq, c.role, c.date, c.body, c.raw, c.lead, s.kind, s.ref, s.title, s.size, s.mtime, s.tail, s.next_seq
               FROM fts
               JOIN chunks c ON c.id = fts.rowid
               JOIN sources s ON s.id = c.source_id
              WHERE fts MATCH ?
                AND s.kind IN ({kind_placeholders})
                AND NOT (s.kind = 'chat' AND s.ref = ? AND c.seq >= ?)
              ORDER BY bm25(fts)
              LIMIT ?"
        ))?
        .query_map(
            params_from_iter(
                std::iter::once(text(any_term)).chain(kind_args(kinds)).chain([text(excluded), Sql::Integer(excluded_from), Sql::Integer(limit)]),
            ),
            |row| {
                let source_id = row.get(1)?;
                Ok(Candidate {
                    id: row.get(0)?,
                    source_id,
                    seq: row.get(2)?,
                    role: row.get(3)?,
                    date: row.get(4)?,
                    body: row.get(5)?,
                    raw: row.get(6)?,
                    lead: row.get(7)?,
                    kind: row.get(8)?,
                    file: row.get(9)?,
                    source: Source { id: source_id, title: row.get(10)?, size: row.get(11)?, mtime: row.get(12)?, tail: row.get(13)?, next_seq: row.get(14)? },
                })
            },
        )?
        .collect::<rusqlite::Result<_>>()?;
    Ok(rows)
}

/// A prepared question about a fixed set of passages: which of them hold a phrase. Prepared
/// once for the candidates of a search and asked once for each term.
pub(crate) struct HoldersAmong<'conn> {
    holding: Statement<'conn>,
}

impl<'conn> HoldersAmong<'conn> {
    /// The question, for the passages with these `chunks.id`.
    pub fn prepare(conn: &'conn Connection, ids: &[i64]) -> IndexResult<Self> {
        let ids = ids.iter().map(i64::to_string).collect::<Vec<_>>().join(", "); // integers from the database
        let holding = conn.prepare(&format!("SELECT rowid FROM fts WHERE fts MATCH ? AND rowid IN ({ids})"))?;
        Ok(Self { holding })
    }

    /// The ids, among those the question was prepared for, of the passages that hold `phrase`.
    pub fn of(&mut self, phrase: &str) -> IndexResult<Vec<i64>> {
        let hits: Vec<i64> = self.holding.query_map([phrase], |row| row.get(0))?.collect::<rusqlite::Result<_>>()?;
        Ok(hits)
    }
}
