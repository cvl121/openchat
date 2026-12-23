//! What a search returns: the passages, as the page receives them.
//!
//! The page puts each one into the prompt (`src/renderer/js/recall.js` says how it reads
//! there) and notes on the reply which ones it was given (`extra.sources`), so the field names
//! and the strings in `kind` and `role` are an interface: `a_hit_is_the_json_the_page_reads`
//! below pins them.

use serde::Serialize;

/// The other half of a conversation hit: the question a reply answered, or
/// the start of the reply to a question.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Context {
    /// Who wrote it: "user" or "assistant", the opposite of the hit's own role.
    pub role: String,
    /// Its text: a question on one line, or a reply as written; either one cut to 400
    /// characters at most.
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
    /// The conversation's title, or the document's file name.
    pub title: String,
    /// The message's index in its conversation, or the passage's number in its document.
    pub seq: i64,
    /// "user" or "assistant"; empty for a document.
    pub role: String,
    /// When the message was sent, as the conversation file has it; empty for a document.
    pub date: String,
    /// The passage as it was written: a message, or the part of a long one that matched; a
    /// piece of a document.
    pub text: String,
    /// For a conversation hit, the message that goes with it, when there is one.
    pub context: Option<Context>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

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
