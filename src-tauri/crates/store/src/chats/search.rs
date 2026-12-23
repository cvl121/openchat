//! Searching the text of every conversation of a folder: a plain scan of the files, with no
//! index. (Recall, in `openchat-memory`, is a different thing: it has an index and feeds the
//! prompt; this search feeds the search dialog.)

use super::format::is_chat_file;
use crate::Store;
use crate::file_names::file_names;
use openchat_core::Result;
use openchat_core::js_compat::truthy;
use openchat_core::text::fold_text;
use serde::Serialize;
use serde_json::Value;
use std::sync::atomic::Ordering;

/// One message a search found.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchHit {
    /// The conversation's file name.
    pub file: String,
    /// The message's place in the conversation as `load_chat` gives it.
    pub index: usize,
    /// The conversation's own title, when it has one (empty otherwise).
    pub title: String,
    /// The message's `name`, as it is in the file (left out when the message has none).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<Value>,
    /// Whether the message is the user's (the message's `is_user`, read as JavaScript reads a
    /// condition).
    pub is_user: bool,
    /// The part of the message around the first place the query is found.
    pub snippet: String,
}

/// The most hits one search returns. The dialog shows a list, not a report: past this number
/// the user narrows the query.
const SEARCH_LIMIT: usize = 200;

/// How many characters of a message a snippet shows on each side of the match.
const SNIPPET_RADIUS: usize = 60;

/// The part of a message around the first place the (folded) query is found:
/// [`SNIPPET_RADIUS`] characters before the match, the match, and as many after, with an
/// ellipsis on each side where the message goes on.
fn snippet_around(text: &str, query: &str) -> String {
    // fold_text gives one character for each character, so a place found in
    // the folded text is the same place in the original, counted in
    // characters. The radius is counted in characters too, so no character (an emoji, a
    // plane-2 Han character) is ever cut in half at either end.
    let folded = fold_text(text);
    let found = folded.find(query).map_or(0, |at| folded[..at].chars().count());
    let length = text.chars().count();
    let start = found.saturating_sub(SNIPPET_RADIUS);
    let end = length.min(found + query.chars().count() + SNIPPET_RADIUS);
    let middle: String = text.chars().skip(start).take(end - start).collect();
    format!("{}{middle}{}", if start > 0 { "…" } else { "" }, if end < length { "…" } else { "" })
}

impl Store {
    /// Search the messages of every conversation in one folder for `query`. Case- and
    /// accent-insensitive ("jose" matches "José"). At most 200 results (`SEARCH_LIMIT`), in the
    /// order the files are listed and, within a file, oldest message first.
    ///
    /// The arguments are the query, then the folder: the other way round from every other
    /// method here, which take the folder first. The folder is optional, and without one
    /// (`None`, or an empty name) nothing is searched and the result is empty: there is no
    /// "every folder" scope, because the other folders under `chats/` are not this app's to
    /// read.
    ///
    /// The corpus can be arbitrarily large, so the lock is taken file by file
    /// (other operations get their turn in between), and the scan stops as
    /// soon as a newer search starts (searches arrive per keystroke): the superseded call
    /// returns what it had found until then.
    pub fn search_chats(&self, query: &str, folder: Option<&str>) -> Result<Vec<SearchHit>> {
        let generation = self.chats.search_generation.fetch_add(1, Ordering::SeqCst) + 1;
        let query = fold_text(query);
        let mut results = Vec::new();
        let Some(folder) = folder.filter(|folder| !folder.is_empty()) else {
            return Ok(results);
        };
        let dir = self.chats_dir_for(folder)?;
        if !dir.exists() {
            return Ok(results);
        }
        for file in file_names(&dir)? {
            if !is_chat_file(&file) {
                continue;
            }
            if self.chats.search_generation.load(Ordering::SeqCst) != generation {
                return Ok(results); // superseded
            }
            let Ok(chat) = self.load_chat(folder, &file) else { continue };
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
                    is_user: truthy(message.get("is_user")),
                    snippet: snippet_around(mes, &query),
                });
                if results.len() >= SEARCH_LIMIT {
                    return Ok(results);
                }
            }
        }
        Ok(results)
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
}
