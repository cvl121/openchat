//! Reading a conversation file: which of its lines are messages worth indexing, what index
//! each has, and which question each reply answers (pure functions).
//!
//! A conversation is a `.jsonl` file in SillyTavern's chat format: a header line, then one
//! JSON object per message. The field names are that format's (`mes` is the text, `is_user`
//! and `is_system` say who wrote it, `send_date` when). `openchat-store` writes and reads the
//! files; this module only reads them, and it has to count messages exactly as the store does
//! (`openchat_store::chats`), because a message's index (`seq`) is how the page finds the
//! message a recalled passage came from.

use openchat_core::js_compat::{js_trim, parse_json, truthy};
use serde_json::Value;
use std::collections::HashMap;

/// Who wrote a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Role {
    /// The user: a line whose `is_user` is set.
    User,
    /// The assistant: any other message.
    Assistant,
}

impl Role {
    /// The role's name in the index (`chunks.role`) and in what the page receives
    /// (`Hit::role`, `Context::role`).
    pub fn as_str(self) -> &'static str {
        match self {
            Role::User => "user",
            Role::Assistant => "assistant",
        }
    }
}

/// A message worth indexing. `seq` is its index in the chat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ChatMessage {
    /// The message's index among the messages of the file, from 0.
    pub seq: i64,
    /// Who wrote it.
    pub role: Role,
    /// Its `send_date` as the file has it; empty when it has none.
    pub date: String,
    /// Its text (`mes`), as written.
    pub text: String,
}

/// What `parse_chat_lines` read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ParsedChat {
    /// The conversation's title from the header line; empty when the lines have no header or
    /// the header has no title.
    pub title: String,
    /// The messages worth indexing, in the file's order.
    pub messages: Vec<ChatMessage>,
    /// The index the next message of the conversation will have.
    pub next_seq: i64,
}

/// Read a conversation file the way the store does (a header line, then one
/// message per line; a line that is no message object is skipped and takes no
/// index), and keep what is worth indexing. `start_seq` is the index of the
/// first message among `lines`; `has_header` is false for lines from the
/// middle of a file.
///
/// Worth indexing is a message with text that is not a system note. A message that is left
/// out still takes an index. The file comes from the page, which is JavaScript and reads its
/// own flags loosely, so a flag counts when JavaScript calls it truthy (`is_user: 1`), and a
/// text is empty when it is nothing but what JavaScript calls white space.
pub(crate) fn parse_chat_lines<S: AsRef<str>>(lines: &[S], start_seq: i64, has_header: bool) -> ParsedChat {
    let mut title = String::new();
    let mut seq = start_seq;
    let mut messages = Vec::new();
    let mut take = |value: &Value| {
        let Value::Object(message) = value else { return };
        if let Some(Value::String(text)) = message.get("mes")
            && !js_trim(text).is_empty()
            && !truthy(message.get("is_system"))
        {
            messages.push(ChatMessage {
                seq,
                role: if truthy(message.get("is_user")) { Role::User } else { Role::Assistant },
                date: message.get("send_date").and_then(Value::as_str).unwrap_or_default().to_owned(),
                text: text.clone(),
            });
        }
        seq += 1;
    };
    for (i, line) in lines.iter().enumerate() {
        let Ok(parsed) = parse_json(line.as_ref()) else { continue };
        if i == 0 && has_header {
            if let Value::Object(header) = &parsed {
                match (header.get("mes"), header.get("title")) {
                    (Some(Value::String(_)), _) => take(&parsed), // no header: the file starts with a message
                    (_, Some(Value::String(found))) => title = found.clone(),
                    _ => {}
                }
            }
            continue;
        }
        take(&parsed);
    }
    ParsedChat { title, messages, next_seq: seq }
}

/// The lines of a file that hold anything.
pub(crate) fn split_lines(text: &str) -> Vec<&str> {
    text.split('\n').filter(|line| !js_trim(line).is_empty()).collect()
}

/// Give each reply the question before it: the result maps a reply's `seq` to the text of
/// the user message right before it, for the replies that have one. `earlier(seq)` supplies
/// a question that is not among `messages` (it was indexed on an earlier pass), or an empty
/// text when there is none.
pub(crate) fn questions_for<E>(
    messages: &[ChatMessage],
    mut earlier: impl FnMut(i64) -> Result<String, E>,
) -> Result<HashMap<i64, String>, E> {
    let by_seq: HashMap<i64, &ChatMessage> = messages.iter().map(|m| (m.seq, m)).collect();
    let mut questions = HashMap::new();
    for message in messages.iter().filter(|m| m.role == Role::Assistant) {
        let question = match by_seq.get(&(message.seq - 1)) {
            Some(asked) if asked.role == Role::User => asked.text.clone(),
            Some(_) => String::new(),
            None => earlier(message.seq - 1)?,
        };
        if !question.is_empty() {
            questions.insert(message.seq, question);
        }
    }
    Ok(questions)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn user(mes: &str) -> Value {
        json!({ "name": "User", "is_user": true, "send_date": "2026-11-03T10:00:00.000Z", "mes": mes })
    }

    fn reply(mes: &str) -> Value {
        json!({ "name": "Assistant", "is_user": false, "send_date": "2026-11-03T10:00:05.000Z", "mes": mes })
    }

    #[test]
    fn message_indexes_match_the_way_the_chat_is_loaded() {
        let lines = [
            json!({ "user_name": "User", "title": "Planning" }).to_string(),
            user("first").to_string(),
            "{\"broken".to_owned(),
            json!({ "name": "System", "is_system": true, "mes": "note" }).to_string(),
            "null".to_owned(),
            reply("second").to_string(),
        ];
        let parsed = parse_chat_lines(&lines, 0, true);
        assert_eq!(parsed.title, "Planning");
        // The broken line and the null line take no index; the system note does
        let seen: Vec<_> = parsed.messages.iter().map(|m| (m.seq, m.role, m.text.as_str())).collect();
        assert_eq!(seen, [(0, Role::User, "first"), (2, Role::Assistant, "second")]);
        assert_eq!(parsed.next_seq, 3);
        // A file with no header starts with a message
        let headerless = parse_chat_lines(&[user("a").to_string(), reply("b").to_string()], 0, true);
        assert_eq!(headerless.messages.iter().map(|m| m.seq).collect::<Vec<_>>(), [0, 1]);
    }

    /// The store reads a line that holds half a surrogate pair (a text cut in the
    /// middle of an emoji) as a message, with U+FFFD for the half. The index must
    /// count it too: its message numbers are the store's.
    #[test]
    fn a_line_with_half_a_surrogate_pair_is_a_message_here_as_it_is_for_the_store() {
        let lines = [
            json!({ "user_name": "User", "title": "Cut" }).to_string(),
            user("cut HALF").to_string().replace("HALF", r"\ud83d"),
            reply("after").to_string(),
        ];
        assert!(lines[1].contains(r"\ud83d"), "{}", lines[1]);
        let parsed = parse_chat_lines(&lines, 0, true);
        let seen: Vec<_> = parsed.messages.iter().map(|m| (m.seq, m.text.as_str())).collect();
        assert_eq!(seen, [(0, "cut \u{fffd}"), (1, "after")]);
    }

    #[test]
    fn flags_count_when_they_are_truthy_and_every_object_takes_an_index() {
        let lines = [
            r#"{"mes":"a","is_user":1}"#,
            r#"{"mes":"b","is_user":0}"#,
            r#"{"mes":"c","is_user":"yes","is_system":""}"#,
            r#"{"mes":"d","is_system":"x"}"#,
            r#"{"mes":7}"#,
            r#"[1]"#,
            r#"{"mes":"  "}"#,
        ];
        let parsed = parse_chat_lines(&lines, 5, false);
        let seen: Vec<_> = parsed.messages.iter().map(|m| (m.seq, m.role, m.text.as_str())).collect();
        assert_eq!(seen, [(5, Role::User, "a"), (6, Role::Assistant, "b"), (7, Role::User, "c")]);
        // Every object takes an index, read as a message or not; the array takes none
        assert_eq!(parsed.next_seq, 11);
    }

    #[test]
    fn a_line_of_nothing_but_white_space_is_no_line() {
        assert_eq!(split_lines("a\n\n \u{feff}\nb\r\n"), ["a", "b\r"]);
    }
}
