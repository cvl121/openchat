//! Search: the passages that bear on a question.
//!
//! [`search`] runs in four phases, each a function below:
//!
//! 1. [`term_weights`]: how much each word of the question tells, from how rare it is in the
//!    index, and how much of the question a passage has to cover to count.
//! 2. [`candidates`]: the passages the full-text index ranks best for any of the words.
//! 3. [`coverage`]: how much of the question each candidate covers.
//! 4. [`assemble`]: the candidates that cover enough, in rank order, as `Hit`s; a few per
//!    source, each conversation hit with the other half of its exchange, and none from a file
//!    that has changed since it was indexed.
//!
//! The ranking is BM25 as SQLite computes it; this module only decides which of the ranked
//! passages are about the question at all. The numbers in phases 1 and 3 are sums of
//! logarithms compared against thresholds, so the order in which terms are added up is part
//! of the result: keep it when changing anything here.

use crate::chat_file::Role;
use crate::database::{
    Candidate, Carried, HoldersAmong, OwnText, candidates as ranked_candidates, count_passages_in, count_passages_with, forget,
    passage_text, source_row,
};
use crate::error::IndexResult;
use crate::files::source_is_current;
use crate::hit::{Context, Hit};
use crate::kind::Kind;
use crate::options::SearchOptions;
use crate::text::{match_phrase, query_terms};
use openchat_core::DataFolder;
use openchat_core::text::truncate_chars;
use rusqlite::Connection;
use std::collections::HashMap;

/// Ranked rows looked at before the relevance gate.
const CANDIDATES: i64 = 60;
/// Passages one conversation or document may contribute to a result.
const PER_SOURCE: usize = 2;
/// Of the reply shown with a question that was hit, in characters.
const CONTEXT_CHARS: usize = 400;

/// The kinds of source to look in and the words to look for. When either is
/// empty there is nothing to search, and the index is not even opened.
pub(crate) fn scope(options: &SearchOptions) -> (Vec<Kind>, Vec<String>) {
    let kinds = [options.conversations.then_some(Kind::Chat), options.documents.then_some(Kind::Doc)].into_iter().flatten().collect();
    (kinds, query_terms(&options.query))
}

/// The conversation whose messages the prompt already carries, and the index they start at:
/// `options.exclude`, as the phases use it. An empty name means no conversation.
fn carried_by_prompt(options: &SearchOptions) -> (&str, i64) {
    match &options.exclude {
        Some(exclude) if !exclude.file.is_empty() => (exclude.file.as_str(), exclude.from_seq),
        _ => ("", 0),
    }
}

/// Passages that bear on the question, best first. `kinds` and `terms` are
/// its `scope`, neither of them empty.
///
/// A passage has to cover an informative part of the question, not just share
/// a word with it: each term weighs as much as it is rare in the index, and a
/// passage needs half of the question's total weight, or two of its
/// distinctive words. Without that gate nearly every message would drag
/// something in.
///
/// Nothing is returned from a source whose file has changed since it was indexed, and a
/// source whose file is gone is taken out of the index on the spot (see `assemble`).
pub(crate) fn search(
    conn: &Connection,
    data: &DataFolder,
    options: &SearchOptions,
    kinds: &[Kind],
    terms: &[String],
) -> IndexResult<Vec<Hit>> {
    let Some(weights) = term_weights(conn, options, kinds, terms)? else { return Ok(Vec::new()) };
    let rows = candidates(conn, options, kinds, terms)?;
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    let coverage = coverage(conn, &rows, &weights)?;
    assemble(conn, data, options, rows, &weights, &coverage)
}

/// What the first phase works out about the words of the question.
struct TermWeights<'a> {
    /// How many passages are in scope.
    total: f64,
    /// For each term, how many of those passages hold it.
    found: HashMap<&'a str, f64>,
    /// The terms that at least one passage holds, in the order of the question.
    present: Vec<&'a str>,
    /// For each term, what holding it counts for.
    weight: HashMap<&'a str, f64>,
    /// The weight a passage has to cover to be about the question.
    enough: f64,
}

impl TermWeights<'_> {
    /// Whether holding `term` says something about a passage. See `term_weights`.
    fn distinctive(&self, term: &str) -> bool {
        let (total, found) = (self.total, &self.found);
        total < 50.0 || found[term] <= total / 5.0
    }
}

/// Phase 1: the weight of each term and the bar a passage has to clear. None when there is
/// nothing to find: no passage in scope, or none that holds any of the terms.
fn term_weights<'a>(
    conn: &Connection,
    options: &SearchOptions,
    kinds: &[Kind],
    terms: &'a [String],
) -> IndexResult<Option<TermWeights<'a>>> {
    let (excluded, excluded_from) = carried_by_prompt(options);

    // What the prompt already carries is left out of the counts too. The question
    // itself is among it: counted, it would make every one of its words look like
    // one the index knows, and a rare one at that. Both corpus size and term
    // document frequencies are scoped to the enabled kinds so a disabled kind
    // cannot distort rarity or the small-index threshold.
    let carried = if options.conversations && !excluded.is_empty() {
        source_row(conn, Kind::Chat, excluded)?.map(|row| Carried { source_id: row.id, from_seq: excluded_from })
    } else {
        None
    };
    let total = count_passages_in(conn, kinds, carried)?;
    if total <= 0 {
        return Ok(None);
    }
    let total = total as f64;

    // How many passages hold each term
    let mut found: HashMap<&str, f64> = HashMap::new();
    for term in terms {
        let phrase = match_phrase(term);
        let with = count_passages_with(conn, &phrase, kinds, carried)?;
        found.insert(term, with as f64);
    }
    let rarity = |df: f64| (1.0 + (total - df + 0.5) / (df + 0.5)).ln();
    let present: Vec<&str> = terms.iter().map(String::as_str).filter(|term| found[term] > 0.0).collect();
    if present.is_empty() {
        return Ok(None);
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
    // otherwise make that subject's own words "common"). `TermWeights::distinctive`
    // is that test.
    let enough = total_weight / 2.0 - 1e-9;
    Ok(Some(TermWeights { total, found, present, weight, enough }))
}

/// Phase 2: the `CANDIDATES` passages the full-text index ranks best for any term of the
/// question, best first. What the prompt already carries is not among them.
fn candidates(conn: &Connection, options: &SearchOptions, kinds: &[Kind], terms: &[String]) -> IndexResult<Vec<Candidate>> {
    let (excluded, excluded_from) = carried_by_prompt(options);
    let any_term = terms.iter().map(|term| match_phrase(term)).collect::<Vec<_>>().join(" OR ");
    ranked_candidates(conn, &any_term, kinds, excluded, excluded_from, CANDIDATES)
}

/// What the third phase works out about the candidates, by `chunks.id`.
struct Coverage {
    /// The summed weight of the terms each candidate holds.
    covered: HashMap<i64, f64>,
    /// How many distinctive terms each candidate holds.
    marks: HashMap<i64, u32>,
}

/// Phase 3: how much of the question each candidate covers.
fn coverage(conn: &Connection, rows: &[Candidate], weights: &TermWeights<'_>) -> IndexResult<Coverage> {
    let mut covered: HashMap<i64, f64> = rows.iter().map(|row| (row.id, 0.0)).collect();
    let mut marks: HashMap<i64, u32> = rows.iter().map(|row| (row.id, 0)).collect(); // distinctive words held
    let ids: Vec<i64> = rows.iter().map(|row| row.id).collect();
    {
        let mut holding = HoldersAmong::prepare(conn, &ids)?;
        for term in &weights.present {
            let hits = holding.of(&match_phrase(term))?;
            for id in hits {
                *covered.entry(id).or_default() += weights.weight[term];
                if weights.distinctive(term) {
                    *marks.entry(id).or_default() += 1;
                }
            }
        }
    }
    Ok(Coverage { covered, marks })
}

/// Phase 4: the result. The candidates are taken in rank order until there are
/// `options.limit` of them; one is passed over when it does not cover enough of the question,
/// when its source has given `PER_SOURCE` passages already, or when its file has changed
/// since it was indexed.
///
/// That last check is the safety rule of recall: what the index holds of a changed file may
/// be text the user has since edited or deleted, and what is returned here is sent to the
/// provider. A source whose file is gone is taken out of the index as soon as it is seen.
///
/// A conversation hit comes with the other half of its exchange as `context`: a reply with
/// the question it answered, a question with the start of its reply. When both halves of an
/// exchange are candidates only the reply is kept, since it carries the question already.
fn assemble(
    conn: &Connection,
    data: &DataFolder,
    options: &SearchOptions,
    rows: Vec<Candidate>,
    weights: &TermWeights<'_>,
    coverage: &Coverage,
) -> IndexResult<Vec<Hit>> {
    let (excluded, excluded_from) = carried_by_prompt(options);
    let (covered, marks, enough) = (&coverage.covered, &coverage.marks, weights.enough);

    let mut reply_to = OwnText::prepare(conn, Role::Assistant)?;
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
                let found = source_is_current(data, row.kind, &row.file, &row.source);
                current.insert(row.source_id, found);
                if found.is_none() {
                    forget(conn, row.kind, &row.file)?;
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
        if row.kind == Kind::Chat && row.role == Role::Assistant.as_str() {
            if !question.is_empty() {
                context = Some(Context { role: Role::User.as_str().to_owned(), text: question });
            }
            // The question on its own adds nothing once its reply is here
            let asked_key = (row.source_id, row.seq - 1);
            if role_at(&results, taken.get(&asked_key)).as_deref() == Some(Role::User.as_str())
                && let Some(at) = taken.remove(&asked_key)
            {
                results[at] = None;
                kept -= 1;
                *per_source.entry(row.source_id).or_default() -= 1;
            }
        } else if row.kind == Kind::Chat {
            if role_at(&results, taken.get(&(row.source_id, row.seq + 1))).as_deref() == Some(Role::Assistant.as_str()) {
                continue;
            }
            let answer = reply_to.at(row.source_id, row.seq + 1)?;
            let in_prompt = excluded == row.file && row.seq + 1 >= excluded_from;
            if let Some(answer) = answer
                && !in_prompt
            {
                context =
                    Some(Context { role: Role::Assistant.as_str().to_owned(), text: truncate_chars(&answer, CONTEXT_CHARS).to_owned() });
            }
        }
        taken.insert((row.source_id, row.seq), results.len());
        results.push(Some(Hit {
            kind: row.kind.as_str().to_owned(),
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
