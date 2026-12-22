//! What a search is asked for: the question, where to look, what to leave out and how much
//! to return. The page sends these with every search ([`SearchOptions::from_json`]).

use openchat_core::js_compat::truthy;
use serde::{Deserialize, Deserializer};
use serde_json::Value;

/// How many passages a search returns when it is not told.
const DEFAULT_LIMIT: usize = 6;

/// Messages of one conversation to leave out, from index `from_seq` on: the
/// ones the prompt already carries.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Exclude {
    /// The conversation's file name. Empty leaves nothing out.
    pub file: String,
    /// The index of the first message to leave out; 0 leaves out the whole conversation.
    pub from_seq: i64,
}

/// What to search for, and where.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchOptions {
    /// The question, as the user wrote it. The search picks its own terms out of it.
    pub query: String,
    /// Search the conversations.
    pub conversations: bool,
    /// Search the document library.
    pub documents: bool,
    /// Messages the prompt already carries, which are not to be found again.
    pub exclude: Option<Exclude>,
    /// The most passages to return.
    pub limit: usize,
}

impl Default for SearchOptions {
    /// An empty question, asked of both conversations and documents, for 6 passages at most.
    fn default() -> Self {
        Self { query: String::new(), conversations: true, documents: true, exclude: None, limit: DEFAULT_LIMIT }
    }
}

/// The number a loosely typed value stands for where the page means a number: a number is
/// itself, a string is the number written in it, `true` is 1, `false` and `null` are 0, and
/// anything else is no number.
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
    /// A search for `query` with the default scope and limit.
    pub fn new(query: impl Into<String>) -> Self {
        Self { query: query.into(), ..Self::default() }
    }

    /// The options as the page sends them: `{ query, conversations, documents,
    /// exclude: { file, fromSeq }, limit }`. The page is JavaScript and its JSON is
    /// loosely typed, so nothing here fails: a field that is missing has its
    /// default, one that is there counts for what JavaScript takes it for
    /// (`conversations: 0` is off, `limit: null` is none), and a field nobody
    /// knows is ignored.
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
            None => DEFAULT_LIMIT,
            // Nothing is "as many as the limit" when the limit is no number: no limit
            Some(value) => number(value).map_or(usize::MAX, |limit| limit.ceil().max(0.0) as usize),
        };
        Self { query, conversations: switch("conversations"), documents: switch("documents"), exclude, limit }
    }
}

/// Reads the options with [`SearchOptions::from_json`], so that it never fails on a value of
/// an unexpected type.
impl<'de> Deserialize<'de> for SearchOptions {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(Self::from_json(&Value::deserialize(deserializer)?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn options_from_the_page_are_read_loosely() {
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
}
