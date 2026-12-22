//! What a program's output says, in terms the app acts on.
//!
//! Each program writes its answer as a stream of JSON lines in a format of its own. A reader
//! per program (`claude_code::read_claude_code_line`, `codex_cli::read_codex_cli_line`) turns
//! one line into [`AgentEvent`]s, and `reply` acts on those without knowing which program
//! wrote them. This module holds the events and the small helpers both readers use on a line.

use openchat_core::js_compat::{js_trim, parse_json, present};
use serde_json::{Value, json};

/// What one line of a program's output says, for the app.
#[derive(Debug, Clone, PartialEq)]
pub enum AgentEvent {
    /// A new block of text begins: what follows is set apart from the text before it.
    TextBreak,
    /// A piece of the reply. `whole`: the program delivers each message in one piece.
    Text {
        /// The piece.
        text: String,
        /// Whether this is a whole message (and so set apart from the one before it) and not
        /// the next few characters of one.
        whole: bool,
    },
    /// A piece of the model's thinking.
    Reasoning(String),
    /// `{ inTokens, outTokens }`, as the page shows them.
    Usage(Value),
    /// Why the reply ended ("length").
    FinishReason(String),
    /// An error the program reported in its stream.
    Error(String),
    /// The turn ended well.
    Completed,
    /// The whole reply, for a program version that streamed none of it.
    Final(String),
}

/// Reads one line of a program's output stream as events for the app.
pub type LineReader = fn(&str) -> Vec<AgentEvent>;

/// The JSON object on a line, or `None` for a line that is not one (a warning the program
/// printed, an empty line, a line that was cut off).
pub(crate) fn parse_line(line: &str) -> Option<Value> {
    let text = js_trim(line);
    if !text.starts_with('{') {
        return None;
    }
    parse_json(text).ok()
}

/// A count as a number, 0 where it is missing or null. A count is a number in every stream
/// these programs write; anything else counts as nothing.
pub(crate) fn count(value: Option<&Value>) -> f64 {
    present(value).and_then(Value::as_f64).unwrap_or(0.0)
}

/// A sum of counts as JSON: a whole number is written as one ("612", not "612.0").
fn number(n: f64) -> Value {
    if n.fract() == 0.0 && n.abs() < 9_007_199_254_740_992.0 { json!(n as i64) } else { json!(n) }
}

/// The usage event for these token counts.
pub(crate) fn usage(in_tokens: f64, out_tokens: f64) -> AgentEvent {
    AgentEvent::Usage(json!({ "inTokens": number(in_tokens), "outTokens": number(out_tokens) }))
}

/// The text under `key` of an object, where it is text and not empty.
pub(crate) fn text_of<'a>(value: Option<&'a Value>, key: &str) -> Option<&'a str> {
    value?.get(key)?.as_str().filter(|s| !s.is_empty())
}

/// The `type` of an object of the stream, where it has one.
pub(crate) fn type_of(value: Option<&Value>) -> Option<&str> {
    value?.get("type")?.as_str()
}
