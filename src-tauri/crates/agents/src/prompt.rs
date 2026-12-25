//! How a conversation becomes one prompt.
//!
//! The app keeps the conversation; a program is started anew for every reply and given all of
//! it as text. [`prompt_from_messages`] makes that text, the same for every program.
//! `invocation` then decides, per program, whether the system part travels as an option or at
//! the head of the prompt.
//!
//! The messages are what the page sends for any provider: objects with `role`, `content` and,
//! on a user message, `images` and `files`. The words this module adds around them ("This is
//! the conversation so far…", "[Note from the app]") are English and are not translated: a
//! model reads them, not the user.

use openchat_core::js_compat::{js_trim, truthy};
use serde_json::Value;

/// A conversation as a command-line agent is given it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prompt {
    /// The leading system messages, joined.
    pub system: String,
    /// Everything else, as one text.
    pub prompt: String,
}

fn role(message: &Value) -> Option<&str> {
    message.get("role").and_then(Value::as_str)
}

fn content(message: &Value) -> &str {
    message.get("content").and_then(Value::as_str).unwrap_or_default()
}

/// How many attachments a message's `images` or `files` field holds. The page sends a list,
/// which has its items. A field that is missing, or neither a list nor text, holds none; text
/// counts by UTF-16 unit, as the page's own `.length` would.
fn attachment_count(value: Option<&Value>) -> usize {
    match value {
        Some(Value::Array(items)) => items.len(),
        Some(Value::String(s)) => s.encode_utf16().count(),
        _ => 0,
    }
}

/// What stands in for a message's attachments: a program is not handed images or files, so the
/// model is told that there were some. Empty for a message that has none.
fn attachment_note(message: &Value) -> String {
    let images = attachment_count(message.get("images"));
    let files = attachment_count(message.get("files"));
    if images == 0 && files == 0 {
        return String::new();
    }
    let mut parts = Vec::new();
    if images > 0 {
        parts.push(if images == 1 { "1 image".to_owned() } else { format!("{images} images") });
    }
    if files > 0 {
        parts.push(if files == 1 { "1 file".to_owned() } else { format!("{files} files") });
    }
    format!("\n[{} attached in the app; attachments are not passed to command-line agents]", parts.join(" and "))
}

/// One message of the history, labelled with who said it.
fn block(message: &Value) -> String {
    if role(message) == Some("system") {
        return format!("[Note from the app]\n{}", js_trim(content(message)));
    }
    let label = if role(message) == Some("assistant") { "Assistant" } else { "User" };
    format!("{label}: {}{}", js_trim(content(message)), attachment_note(message))
}

fn join_blocks(messages: &[&Value]) -> String {
    messages.iter().map(|m| block(m)).collect::<Vec<_>>().join("\n\n")
}

/// The app keeps the conversation; the program gets all of it on every turn,
/// as one prompt. That is what makes edit, regenerate and branch work the same
/// as with an API provider: nothing about the conversation lives in the
/// program.
///
/// Leading system messages become the system prompt. A system message further
/// down (recalled passages, a summary, the conversation's instructions) stays
/// in its place, marked as coming from the app. So does a leading one marked `volatile`
/// (`openchat-llm` reads that mark the same way when it builds a request for an API).
///
/// A message whose `content` is not text is left out.
pub fn prompt_from_messages(messages: &[Value]) -> Prompt {
    let list: Vec<&Value> = messages
        .iter()
        .filter(|m| {
            m.get("content").is_some_and(Value::is_string)
                || attachment_count(m.get("images")) > 0
                || attachment_count(m.get("files")) > 0
        })
        .collect();
    let mut start = 0;
    let mut system = Vec::new();
    // Stop at volatile system blocks (e.g. turn-1 recalled passages) so they stay
    // inline as "[Note from the app]" instead of entering --system-prompt.
    while start < list.len() && role(list[start]) == Some("system") && !truthy(list[start].get("volatile")) {
        system.push(js_trim(content(list[start])));
        start += 1;
    }
    let system = system.into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n\n");
    let rest = &list[start..];
    // The request is the last user message; everything before it is history
    let Some(last) = rest.iter().rposition(|m| role(m) == Some("user")) else {
        // Nothing from the user to answer (a continuation): hand over what there is
        return Prompt { system, prompt: join_blocks(rest) };
    };
    let history = &rest[..last];
    let after = &rest[last + 1..]; // an assistant message to continue, or a trailing note
    let mut parts = Vec::new();
    if !history.is_empty() {
        parts.push(
            "This is the conversation so far between the user and you (the assistant). \
             It is given for context; answer only the latest message."
                .to_owned(),
        );
        parts.push(format!("<conversation>\n{}\n</conversation>", join_blocks(history)));
        parts.push("Latest message from the user:".to_owned());
    }
    let last_text = js_trim(content(rest[last]));
    let last_note = attachment_note(rest[last]);
    parts.push(if last_text.is_empty() { last_note.trim_start_matches('\n').to_owned() } else { format!("{last_text}{last_note}") });
    for message in after {
        parts.push(if role(message) == Some("assistant") {
            format!("Your reply so far, to be continued from where it stops:\n{}", content(message))
        } else {
            block(message)
        });
    }
    Prompt { system, prompt: parts.join("\n\n") }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn attachments_are_counted_in_a_list_text_by_utf16_unit_and_anything_else_holds_none() {
        assert_eq!(attachment_count(Some(&json!([1, 2]))), 2);
        assert_eq!(attachment_count(Some(&json!("😀"))), 2);
        assert_eq!(attachment_count(Some(&json!({"length": 3}))), 0);
        assert_eq!(attachment_count(None), 0);
    }
}
