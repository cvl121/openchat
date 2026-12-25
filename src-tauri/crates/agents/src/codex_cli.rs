//! Codex CLI (`codex`): the options it is started with for a reply, and how its output stream
//! is read.
//!
//! Everything this app knows about the program as a program is in this file. `invocation`
//! decides what goes into the prompt; `events` holds the events the reader produces.

use crate::events::{AgentEvent, count, parse_line, text_of, type_of, usage};
use crate::text::value_as_text;
use openchat_core::js_compat::{present, truthy};
use serde_json::Value;

/// The options Codex CLI is started with for a reply.
///
/// # This is the whole list
///
/// Together with [`claude_code_args`](crate::claude_code_args), this function holds every
/// option a program is ever started with for a reply. (The one other start is `--version`,
/// alone, to show the program's version in Settings.) The rules for it, which `AGENTS.md`
/// states for the whole app:
///
/// - Only documented options of the program as its maker publishes it.
/// - Never an option that lets the program run commands or change files beyond what the
///   read-only sandbox allows (a sandbox mode that writes, an option that approves what it
///   would ask about, one that bypasses the sandbox). The sandbox is the whole restriction:
///   unlike `--tools` for Claude Code, no option here takes a tool away from the program.
/// - Adding, removing or changing an option needs a test. The tests in
///   `tests/cli_agents/options.rs` pin the list and name what must never be in it.
///
/// Nothing in this crate checks an option against a version of the program: a program that
/// does not know one says so on standard error and exits, and the user is shown that. Read the
/// program's own `--help` before changing the list.
///
/// # What each option is for
///
/// In the order they are passed:
///
/// - `exec`: the program's mode for being run by another program. It answers one prompt and
///   exits.
/// - `--json`: the answer as a stream of JSON lines, which [`read_codex_cli_line`] reads.
/// - `--skip-git-repo-check`: the folder the program is started in is no git repository, which
///   it otherwise asks for.
/// - `--sandbox read-only`: the program changes no file. The read-only sandbox is its default;
///   it is named anyway so that a changed default or a user's config cannot widen it.
/// - `--ephemeral`: the conversation is kept by this app, not saved again as a session of the
///   program.
/// - `-C`, followed by `cwd`: the folder the program works in. `send_message` always passes the
///   app's own empty `agent-workspace/`. Left out when `cwd` is empty.
/// - `-m`, followed by `model`: only when `model` is not empty (empty means whatever the
///   program is set to). The name comes from the page: `send_message` passes it on only after
///   it has matched `SAFE_MODEL`, so it can never be read as an option.
/// - `-`: the prompt is read from standard input. No text of the conversation is ever an
///   argument. Codex CLI has no documented option for a system prompt, so `invocation_for` puts
///   that at the head of the prompt.
///
/// # Data access
///
/// This list does not depend on the data-access switch: the function is not given the folders,
/// and no option names one the program may or may not read. With the switch on the program is
/// told where the folders are, in its prompt; what it is able to read is its sandbox's
/// business in both cases. See `data_access`.
pub fn codex_cli_args(model: &str, cwd: &str) -> Vec<String> {
    let mut args: Vec<String> =
        ["exec", "--json", "--skip-git-repo-check", "--sandbox", "read-only", "--ephemeral"].map(String::from).into();
    if !cwd.is_empty() {
        args.push("-C".into());
        args.push(cwd.into());
    }
    if !model.is_empty() {
        args.push("-m".into());
        args.push(model.into());
    }
    args.push("-".into());
    args
}

/// What an error value of Codex CLI's stream says: the text itself, its
/// `message`, its `error.message`, or failing all of those the value as JSON.
fn error_text(value: Option<&Value>) -> String {
    if !truthy(value) {
        return String::new();
    }
    let Some(value) = value else { return String::new() };
    if let Value::String(text) = value {
        return text.clone();
    }
    let message = present(value.get("message")).or_else(|| present(value.get("error").and_then(|e| e.get("message"))));
    match message {
        Some(message) => value_as_text(Some(message)),
        None => value.to_string(),
    }
}

/// One line of Codex CLI's stream (`codex exec --json`) as events for the app.
/// Codex delivers each message whole. It also reports as an `error` what it goes
/// on to recover from (a dropped connection it is reconnecting), so `Completed`
/// marks the turn that ended well: an error before it was not the end.
pub fn read_codex_cli_line(line: &str) -> Vec<AgentEvent> {
    let Some(o) = parse_line(line) else { return Vec::new() };
    let or = |text: String, fallback: &str| if text.is_empty() { fallback.to_owned() } else { text };
    match type_of(Some(&o)) {
        Some("item.completed") => {
            let item = o.get("item");
            match (type_of(item), text_of(item, "text")) {
                (Some("agent_message"), Some(text)) => vec![AgentEvent::Text { text: text.to_owned(), whole: true }],
                (Some("reasoning"), Some(text)) => vec![AgentEvent::Reasoning(format!("{text}\n"))],
                _ => Vec::new(),
            }
        }
        Some("turn.completed") => {
            let mut events = Vec::new();
            if let Some(u) = present(o.get("usage")).filter(|u| truthy(Some(u))) {
                let field = |key: &str| count(u.get(key));
                if present(u.get("input_tokens")).is_some() || present(u.get("output_tokens")).is_some() {
                    events.push(usage(field("input_tokens"), field("output_tokens")));
                }
            }
            events.push(AgentEvent::Completed);
            events
        }
        Some("turn.failed") => vec![AgentEvent::Error(or(error_text(o.get("error")), "Codex CLI could not finish the turn"))],
        Some("error") => {
            let value = present(o.get("message")).or(o.get("error"));
            vec![AgentEvent::Error(or(error_text(value), "Codex CLI reported an error"))]
        }
        _ => Vec::new(),
    }
}
