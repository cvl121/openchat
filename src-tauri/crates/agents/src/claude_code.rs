//! Claude Code (`claude`): the options it is started with for a reply, and how its output
//! stream is read.
//!
//! Everything this app knows about the program as a program is in this file. `invocation`
//! decides what goes into the options and what into the prompt; `events` holds the events the
//! reader produces.

use crate::events::{AgentEvent, count, parse_line, text_of, type_of, usage};
use crate::text::value_as_text;
use openchat_core::js_compat::{present, truthy};
use serde_json::Value;

/// The options Claude Code is started with for a reply.
///
/// # This is the whole list
///
/// Together with [`codex_cli_args`](crate::codex_cli_args), this function holds every option a
/// program is ever started with for a reply. (The one other start is `--version`, alone, to
/// show the program's version in Settings.) The rules for it, which `AGENTS.md` states for the
/// whole app:
///
/// - Only documented options of the program as its maker publishes it.
/// - Never an option that lets the program run commands or change files, and never one that
///   takes a restriction away (`--dangerously-skip-permissions`, a permission mode that accepts
///   edits, a tool that writes or runs).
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
/// - `-p`: answer one prompt and exit, with no session at a terminal. The prompt is what the
///   program reads from standard input; no text of the conversation is ever an argument.
/// - `--output-format stream-json`: the answer as a stream of JSON lines, which
///   [`read_claude_code_line`] reads.
/// - `--include-partial-messages`: the text as it is produced, not only each finished message.
/// - `--verbose`: the program wants it beside `stream-json` when it is run with `-p`.
/// - `--tools`: the tools the model has. The empty text when `read_dirs` is empty (no tools at
///   all), otherwise `Read,Glob,Grep`, the three that only read.
/// - `--add-dir`, followed by each of `read_dirs` as an item of its own: the folders the tools
///   may read besides the one the program is started in. Only when `read_dirs` is not empty.
///   The option that follows ends the list.
/// - `--restricted`: confines the file tools to the working folders (the one it is started in,
///   and those of `--add-dir`), takes away everything that runs commands or code, and leaves
///   the user's settings files unread.
/// - `--safe-mode`: the user's own Claude Code setup (CLAUDE.md, plugins, hooks, MCP servers,
///   skills) stays out of a chat that is not about a project.
/// - `--strict-mcp-config`: no MCP server but those named on the command line, and none is.
/// - `--permission-prompts none`: nothing is asked of a person who is not there. What would
///   otherwise wait for an answer is denied.
/// - `--no-session-persistence`: the conversation is kept by this app, not saved again as a
///   session of the program.
/// - `--disable-slash-commands`: the program's own commands and skills are off.
/// - `--system-prompt`, followed by `system`: only when `system` is not empty. `invocation_for`
///   passes one only if it is short enough for an argument and does not begin with `-`.
/// - `--model`, followed by `model`: only when `model` is not empty (empty means whatever the
///   program is set to). The name comes from the page: `send_message` passes it on only after
///   it has matched `SAFE_MODEL`, so it can never be read as an option.
///
/// `read_dirs` are the folders of `data_access::readable_dirs` when the user has switched data
/// access on, and empty otherwise.
pub fn claude_code_args(model: &str, system: &str, read_dirs: &[String]) -> Vec<String> {
    let mut args: Vec<String> =
        ["-p", "--output-format", "stream-json", "--include-partial-messages", "--verbose"].map(String::from).into();
    args.push("--tools".into());
    args.push(if read_dirs.is_empty() { "" } else { "Read,Glob,Grep" }.into());
    if !read_dirs.is_empty() {
        args.push("--add-dir".into());
        args.extend(read_dirs.iter().cloned());
    }
    args.extend(
        [
            "--restricted",
            "--safe-mode",
            "--strict-mcp-config",
            "--permission-prompts",
            "none",
            "--no-session-persistence",
            "--disable-slash-commands",
        ]
        .map(String::from),
    );
    if !system.is_empty() {
        args.push("--system-prompt".into());
        args.push(system.into());
    }
    if !model.is_empty() {
        args.push("--model".into());
        args.push(model.into());
    }
    args
}

/// One line of Claude Code's stream (--output-format stream-json) as events
/// for the app: text and reasoning as they are produced, then usage, the
/// finish reason, and either the whole reply (`Final`, for a program version
/// that streamed none of it) or an error. Lines that say nothing the app
/// shows are an empty list.
pub fn read_claude_code_line(line: &str) -> Vec<AgentEvent> {
    let Some(o) = parse_line(line) else { return Vec::new() };
    match type_of(Some(&o)) {
        Some("stream_event") => {
            let event = o.get("event");
            match type_of(event) {
                Some("content_block_start") if type_of(event.and_then(|e| e.get("content_block"))) == Some("text") => {
                    vec![AgentEvent::TextBreak]
                }
                Some("content_block_delta") => {
                    let delta = event.and_then(|e| e.get("delta"));
                    match type_of(delta) {
                        Some("text_delta") => text_of(delta, "text")
                            .map(|text| vec![AgentEvent::Text { text: text.to_owned(), whole: false }])
                            .unwrap_or_default(),
                        Some("thinking_delta") => {
                            text_of(delta, "thinking").map(|thinking| vec![AgentEvent::Reasoning(thinking.to_owned())]).unwrap_or_default()
                        }
                        _ => Vec::new(),
                    }
                }
                _ => Vec::new(),
            }
        }
        Some("result") => {
            let mut events = Vec::new();
            let u = o.get("usage");
            if truthy(u) {
                let field = |key: &str| count(u.and_then(|u| u.get(key)));
                let in_tokens = field("input_tokens") + field("cache_creation_input_tokens") + field("cache_read_input_tokens");
                events.push(usage(in_tokens, field("output_tokens")));
            }
            let subtype = o.get("subtype");
            let result = o.get("result").and_then(Value::as_str);
            if truthy(o.get("is_error")) || (truthy(subtype) && subtype.and_then(Value::as_str) != Some("success")) {
                let from_errors = o.get("errors").and_then(Value::as_array).and_then(|items| {
                    let parts: Vec<String> = items
                        .iter()
                        .filter_map(|item| match item {
                            Value::String(s) if !s.is_empty() => Some(s.clone()),
                            Value::Object(_) => present(item.get("message")).map(|m| value_as_text(Some(m))).filter(|s| !s.is_empty()),
                            _ => None,
                        })
                        .collect();
                    (!parts.is_empty()).then(|| parts.join("\n"))
                });
                let from_error = o.get("error").and_then(|err| match err {
                    Value::String(s) if !s.is_empty() => Some(s.clone()),
                    Value::Object(_) => present(err.get("message")).map(|m| value_as_text(Some(m))).filter(|s| !s.is_empty()),
                    _ => None,
                });
                let detail = result
                    .filter(|r| !r.is_empty())
                    .map(str::to_owned)
                    .or(from_errors)
                    .or(from_error)
                    .unwrap_or_else(|| {
                        format!("Claude Code stopped: {}", present(subtype).map_or("error".to_owned(), |s| value_as_text(Some(s))))
                    });
                events.push(AgentEvent::Error(detail));
            } else {
                if o.get("stop_reason").and_then(Value::as_str) == Some("max_tokens") {
                    events.push(AgentEvent::FinishReason("length".to_owned()));
                }
                events.push(AgentEvent::Final(result.unwrap_or_default().to_owned()));
            }
            events
        }
        _ => Vec::new(),
    }
}
