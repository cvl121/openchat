//! Search: the passages that bear on a question.

use crate::database::{Outcome, Source, forget, passage_text, source_row};
use crate::indexing::source_is_current;
use crate::text::{match_phrase, query_terms, truthy};
use openchat_core::DataFolder;
use openchat_core::text::truncate_chars;
use rusqlite::types::Value as Sql;
use rusqlite::{Connection, OptionalExtension, params, params_from_iter};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use std::collections::HashMap;

const CANDIDATES: i64 = 60; // ranked rows looked at before the relevance gate
const PER_SOURCE: usize = 2; // passages one conversation or document may contribute
const CONTEXT_CHARS: usize = 400; // of the reply shown with a question that was hit

/// Messages of one conversation to leave out, from index `from_seq` on: the
/// ones the prompt already carries.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Exclude {
    pub file: String,
    pub from_seq: i64,
}

/// What to search for, and where.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchOptions {
    pub query: String,
    /// Search the conversations.
    pub conversations: bool,
    /// Search the document library.
    pub documents: bool,
    pub exclude: Option<Exclude>,
    /// The most passages to return.
    pub limit: usize,
}

impl Default for SearchOptions {
    fn default() -> Self {
        Self { query: String::new(), conversations: true, documents: true, exclude: None, limit: 6 }
    }
}

/// A number the way JavaScript would read the value where it expects one.
fn number(value: &Value) -> Option<f64> {
    match value {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse().ok(),
        Value::Bool(b) => Some(f64::from(u8::from(*b))),
        Value::Null => Some(0.0),
        _ => None,
    }
}

impl SearchOptions {
    pub fn new(query: impl Into<String>) -> Self {
        Self { query: query.into(), ..Self::default() }
    }

    /// The options as the page sends them: `{ query, conversations, documents,
    /// exclude: { file, fromSeq }, limit }`. Read the way the JavaScript did:
    /// a field that is missing has its default, one that is there counts for
    /// what JavaScript would take it for (`conversations: 0` is off, `limit:
    /// null` is none), and a field nobody knows is ignored.
    pub fn from_json(options: &Value) -> Self {
        let field = |name: &str| options.get(name);
        let switch = |name: &str| field(name).is_none_or(|value| truthy(Some(value)));
        let query = match field("query") {
            Some(Value::String(query)) => query.clone(),
            Some(Value::Number(n)) => n.to_string(),
            Some(Value::Bool(b)) => b.to_string(),
            _ => String::new(),
        };
        let exclude = field("exclude").filter(|exclude| truthy(exclude.get("file"))).map(|exclude| Exclude {
            file: match &exclude["file"] {
                Value::String(file) => file.clone(),
                other => other.to_string(),
            },
            // `seq >= 1.5` and `seq >= 2` leave out the same messages
            from_seq: exclude.get("fromSeq").and_then(number).map_or(0, |from| from.ceil() as i64),
        });
        let limit = match field("limit") {
            None => 6,
            // Nothing is "as many as the limit" when the limit is no number: no limit
            Some(value) => number(value).map_or(usize::MAX, |limit| limit.ceil().max(0.0) as usize),
        };
        Self { query, conversations: switch("conversations"), documents: switch("documents"), exclude, limit }
    }
}

impl<'de> Deserialize<'de> for SearchOptions {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(Self::from_json(&Value::deserialize(deserializer)?))
    }
}

/// The other half of a conversation hit: the question a reply answered, or
/// the start of the reply to a question.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Context {
    pub role: String,
    pub text: String,
}

/// A passage that bears on the question.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Hit {
    /// "chat" or "doc".
    pub kind: String,
    /// The conversation or document file.
    #[serde(rename = "ref")]
    pub file: String,
    pub title: String,
    /// The message's index in its conversation, or the passage's number in its document.
    pub seq: i64,
    /// "user" or "assistant"; empty for a document.
    pub role: String,
    pub date: String,
    pub text: String,
    pub context: Option<Context>,
}

/// A ranked row, before the relevance gate.
struct Candidate {
    id: i64,
    source_id: i64,
    seq: i64,
    role: String,
    date: String,
    body: String,
    raw: Option<String>,
    lead: i64,
    kind: String,
    file: String,
    source: Source,
}

fn count(conn: &Connection, sql: &str, args: Vec<Sql>) -> Outcome<i64> {
    Ok(conn.query_row(sql, params_from_iter(args), |row| row.get(0))?)
}

/// The kinds of source to look in and the words to look for. When either is
/// empty there is nothing to search, and the index is not even opened.
pub(crate) fn scope(options: &SearchOptions) -> (Vec<&'static str>, Vec<String>) {
    let kinds = [options.conversations.then_some("chat"), options.documents.then_some("doc")].into_iter().flatten().collect();
    (kinds, query_terms(&options.query))
}

/// Passages that bear on the question, best first. `kinds` and `terms` are
/// its `scope`, neither of them empty.
///
/// A passage has to cover an informative part of the question, not just share
/// a word with it: each term weighs as much as it is rare in the index, and a
/// passage needs half of the question's total weight, or two of its
/// distinctive words. Without that gate nearly every message would drag
/// something in.
pub(crate) fn search(conn: &Connection, data: &DataFolder, options: &SearchOptions, kinds: &[&str], terms: &[String]) -> Outcome<Vec<Hit>> {
    let (excluded, excluded_from) = match &options.exclude {
        Some(exclude) if !exclude.file.is_empty() => (exclude.file.as_str(), exclude.from_seq),
        _ => ("", 0),
    };
    let text = |s: &str| Sql::Text(s.to_owned());
    let kind_args = || kinds.iter().map(|kind| text(kind));

    // What the prompt already carries is left out of the counts too. The question
    // itself is among it: counted, it would make every one of its words look like
    // one the index knows, and a rare one at that. Both corpus size and term
    // document frequencies are scoped to the enabled kinds so a disabled kind
    // cannot distort rarity or the small-index threshold.
    let kind_placeholders = vec!["?"; kinds.len()].join(", ");
    let carried = if options.conversations && !excluded.is_empty() { source_row(conn, "chat", excluded)?.map(|row| row.id) } else { None };
    let is_carried = "SELECT id FROM chunks WHERE source_id = ? AND seq >= ?";
    let carried_args =
        |first: Option<Sql>, id: i64| first.into_iter().chain([Sql::Integer(id), Sql::Integer(excluded_from)]).collect::<Vec<_>>();
    let mut total = count(
        conn,
        &format!("SELECT COUNT(*) n FROM chunks c JOIN sources s ON s.id = c.source_id WHERE s.kind IN ({kind_placeholders})"),
        kind_args().collect(),
    )?;
    if let Some(id) = carried {
        total -= count(conn, &format!("SELECT COUNT(*) n FROM ({is_carried})"), carried_args(None, id))?;
    }
    if total <= 0 {
        return Ok(Vec::new());
    }
    let total = total as f64;

    // How many passages hold each term
    let all_with = format!(
        "SELECT COUNT(*) n FROM fts JOIN chunks c ON c.id = fts.rowid JOIN sources s ON s.id = c.source_id WHERE fts MATCH ? AND s.kind IN ({kind_placeholders})"
    );
    let carried_with = format!("SELECT COUNT(*) n FROM fts WHERE fts MATCH ? AND rowid IN ({is_carried})");
    let mut found: HashMap<&str, f64> = HashMap::new();
    for term in terms {
        let phrase = match_phrase(term);
        let mut with = count(conn, &all_with, std::iter::once(text(&phrase)).chain(kind_args()).collect())?;
        if let Some(id) = carried {
            with -= count(conn, &carried_with, carried_args(Some(text(&phrase)), id))?;
        }
        found.insert(term, with as f64);
    }
    let rarity = |df: f64| (1.0 + (total - df + 0.5) / (df + 0.5)).ln();
    let present: Vec<&str> = terms.iter().map(String::as_str).filter(|term| found[term] > 0.0).collect();
    if present.is_empty() {
        return Ok(Vec::new());
    }
    // A word the index has never seen cannot be matched, but it is still part
    // of the question: it counts like a typical word that was found, and at
    // least like a fairly uncommon one (in one passage of a hundred). So
    // "decide" missing does not sink a hit on "Flyway", while a passage that
    // only shares "report" with a question about something else stays out.
    let typical = present.iter().map(|term| rarity(found[term])).sum::<f64>() / present.len() as f64;
    let uncommon = rarity((total / 100.0).max(1.0));
    let unseen = typical.max(uncommon);
    let weight: HashMap<&str, f64> =
        terms.iter().map(|term| (term.as_str(), if found[term.as_str()] > 0.0 { rarity(found[term.as_str()]) } else { unseen })).collect();
    let total_weight: f64 = terms.iter().map(|term| weight[term.as_str()]).sum();
    // A passage is "about this" when it covers half of the question by weight,
    // or, for a long question (one that asks two things, or is wordy), when it
    // holds two of its distinctive words. In a large index a word found in more
    // than a fifth of the passages distinguishes nothing; in a small one every
    // word of the question does (three conversations about one subject would
    // otherwise make that subject's own words "common").
    let enough = total_weight / 2.0 - 1e-9;
    let distinctive = |term: &str| total < 50.0 || found[term] <= total / 5.0;

    let any_term = terms.iter().map(|term| match_phrase(term)).collect::<Vec<_>>().join(" OR ");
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
                std::iter::once(text(&any_term)).chain(kind_args()).chain([text(excluded), Sql::Integer(excluded_from), Sql::Integer(CANDIDATES)]),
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
    if rows.is_empty() {
        return Ok(Vec::new());
    }

    // How much of the question each candidate covers
    let mut covered: HashMap<i64, f64> = rows.iter().map(|row| (row.id, 0.0)).collect();
    let mut marks: HashMap<i64, u32> = rows.iter().map(|row| (row.id, 0)).collect(); // distinctive words held
    let ids = rows.iter().map(|row| row.id.to_string()).collect::<Vec<_>>().join(", "); // integers from the database
    {
        let mut holding = conn.prepare(&format!("SELECT rowid FROM fts WHERE fts MATCH ? AND rowid IN ({ids})"))?;
        for term in &present {
            let hits: Vec<i64> = holding.query_map([match_phrase(term)], |row| row.get(0))?.collect::<rusqlite::Result<_>>()?;
            for id in hits {
                *covered.entry(id).or_default() += weight[term];
                if distinctive(term) {
                    *marks.entry(id).or_default() += 1;
                }
            }
        }
    }

    let mut reply_to =
        conn.prepare("SELECT body, raw, lead FROM chunks WHERE source_id = ?1 AND seq = ?2 AND part = 0 AND role = 'assistant'")?;
    let mut per_source: HashMap<i64, usize> = HashMap::new();
    let mut current: HashMap<i64, Option<bool>> = HashMap::new(); // source id -> source_is_current
    // A result taken back out (see below) leaves an empty place, so that the
    // places of the others stay what `taken` says they are
    let mut results: Vec<Option<Hit>> = Vec::new();
    let mut kept = 0usize;
    let mut taken: HashMap<(i64, i64), usize> = HashMap::new(); // (source, seq) -> its place in results
    for row in rows {
        if kept >= options.limit {
            break;
        }
        if covered[&row.id] < enough && marks[&row.id] < 2 {
            continue;
        }
        if per_source.get(&row.source_id).copied().unwrap_or(0) >= PER_SOURCE {
            continue;
        }
        // The file may have changed since the last sync, or gone (deleted outside the app)
        let is_current = match current.get(&row.source_id) {
            Some(known) => *known,
            None => {
                let found = source_is_current(data, &row.kind, &row.file, &row.source);
                current.insert(row.source_id, found);
                if found.is_none() {
                    forget(conn, &row.kind, &row.file)?;
                }
                found
            }
        };
        if is_current != Some(true) {
            continue;
        }
        let role_at =
            |results: &[Option<Hit>], place: Option<&usize>| place.and_then(|at| results[*at].as_ref()).map(|hit| hit.role.clone());
        let (question, text) = passage_text(row.body, row.raw, row.lead);
        let mut context = None;
        if row.kind == "chat" && row.role == "assistant" {
            if !question.is_empty() {
                context = Some(Context { role: "user".to_owned(), text: question });
            }
            // The question on its own adds nothing once its reply is here
            let asked_key = (row.source_id, row.seq - 1);
            if role_at(&results, taken.get(&asked_key)).as_deref() == Some("user")
                && let Some(at) = taken.remove(&asked_key)
            {
                results[at] = None;
                kept -= 1;
                *per_source.entry(row.source_id).or_default() -= 1;
            }
        } else if row.kind == "chat" {
            if role_at(&results, taken.get(&(row.source_id, row.seq + 1))).as_deref() == Some("assistant") {
                continue;
            }
            let answer = reply_to
                .query_row(params![row.source_id, row.seq + 1], |found| Ok((found.get(0)?, found.get(1)?, found.get(2)?)))
                .optional()?;
            let in_prompt = excluded == row.file && row.seq + 1 >= excluded_from;
            if let Some((body, raw, lead)) = answer
                && !in_prompt
            {
                context = Some(Context {
                    role: "assistant".to_owned(),
                    text: truncate_chars(&passage_text(body, raw, lead).1, CONTEXT_CHARS).to_owned(),
                });
            }
        }
        taken.insert((row.source_id, row.seq), results.len());
        results.push(Some(Hit {
            kind: row.kind,
            file: row.file,
            title: row.source.title,
            seq: row.seq,
            role: row.role,
            date: row.date,
            text,
            context,
        }));
        kept += 1;
        *per_source.entry(row.source_id).or_default() += 1;
    }
    Ok(results.into_iter().flatten().collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn options_from_the_page_are_read_as_javascript_read_them() {
        // What the chat view sends
        let sent = json!({ "query": "flyway", "conversations": true, "documents": false, "exclude": { "file": "a.jsonl", "fromSeq": 4 }, "limit": 6 });
        assert_eq!(
            SearchOptions::from_json(&sent),
            SearchOptions {
                query: "flyway".into(),
                conversations: true,
                documents: false,
                exclude: Some(Exclude { file: "a.jsonl".into(), from_seq: 4 }),
                limit: 6
            }
        );
        // Missing fields have their defaults; unknown ones are ignored
        assert_eq!(SearchOptions::from_json(&json!({ "query": "x", "surprise": [1, 2] })), SearchOptions::new("x"));
        assert_eq!(SearchOptions::from_json(&json!({})), SearchOptions::default());
        assert_eq!(SearchOptions::from_json(&Value::Null), SearchOptions::default());
        // A field that is there counts for what JavaScript takes it for
        let odd = SearchOptions::from_json(
            &json!({ "query": 42, "conversations": 0, "documents": "yes", "exclude": { "file": "" }, "limit": "3" }),
        );
        assert_eq!(odd, SearchOptions { query: "42".into(), conversations: false, documents: true, exclude: None, limit: 3 });
        let odd = SearchOptions::from_json(&json!({ "conversations": null, "exclude": { "file": "b.jsonl" }, "limit": null }));
        assert_eq!(odd.exclude, Some(Exclude { file: "b.jsonl".into(), from_seq: 0 }));
        assert!(!odd.conversations && odd.documents);
        assert_eq!(odd.limit, 0);
        assert_eq!(SearchOptions::from_json(&json!({ "limit": 2.5 })).limit, 3);
        assert_eq!(SearchOptions::from_json(&json!({ "limit": -1 })).limit, 0);
        assert_eq!(SearchOptions::from_json(&json!({ "limit": "many" })).limit, usize::MAX);
        assert_eq!(SearchOptions::from_json(&json!({ "exclude": null })).exclude, None);
        // And the same through serde, as a command argument arrives
        let parsed: SearchOptions = serde_json::from_value(sent).unwrap();
        assert_eq!(parsed.exclude.unwrap().from_seq, 4);
    }

    #[test]
    fn a_hit_is_the_json_the_page_reads() {
        let hit = Hit {
            kind: "chat".into(),
            file: "a.jsonl".into(),
            title: "T".into(),
            seq: 3,
            role: "assistant".into(),
            date: "2026-11-03T10:00:05.000Z".into(),
            text: "reply".into(),
            context: Some(Context { role: "user".into(), text: "asked".into() }),
        };
        assert_eq!(
            serde_json::to_string(&hit).unwrap(),
            r#"{"kind":"chat","ref":"a.jsonl","title":"T","seq":3,"role":"assistant","date":"2026-11-03T10:00:05.000Z","text":"reply","context":{"role":"user","text":"asked"}}"#
        );
        let document = Hit {
            kind: "doc".into(),
            file: "n.md".into(),
            title: "n.md".into(),
            seq: 0,
            role: String::new(),
            date: String::new(),
            text: "x".into(),
            context: None,
        };
        assert_eq!(
            serde_json::to_value(&document).unwrap(),
            json!({ "kind": "doc", "ref": "n.md", "title": "n.md", "seq": 0, "role": "", "date": "", "text": "x", "context": null })
        );
    }
}
