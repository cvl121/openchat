//! The part of src/shared/cliAgents.js that is not the table: how a
//! conversation becomes one prompt, the options each program is started with,
//! and how each program's output stream is read. The table itself
//! (`CLI_AGENTS`) stays in the JavaScript file, where the page imports it,
//! and reaches this side through `openchat_core::shared::cli_agents()`.
//!
//! What this app does with these programs, and what it does not:
//! - It starts the program the user installed, as published, with documented
//!   options. It never ships, patches or wraps a copy of it.
//! - It never reads, stores or forwards the program's sign-in. The user signs
//!   in with the program itself; usage is on their own account.
//! - It asks for a reply, with no tools that run commands or change files.

use crate::js;
use serde_json::{Value, json};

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

fn attachment_note(message: &Value) -> String {
    let images = js::length(message.get("images"));
    let files = js::length(message.get("files"));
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

fn block(message: &Value) -> String {
    if role(message) == Some("system") {
        return format!("[Note from the app]\n{}", js::trim(content(message)));
    }
    let label = if role(message) == Some("assistant") { "Assistant" } else { "User" };
    format!("{label}: {}{}", js::trim(content(message)), attachment_note(message))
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
/// in its place, marked as coming from the app.
pub fn prompt_from_messages(messages: &[Value]) -> Prompt {
    let list: Vec<&Value> = messages.iter().filter(|m| m.get("content").is_some_and(Value::is_string)).collect();
    let mut start = 0;
    let mut system = Vec::new();
    // Stop at volatile system blocks (e.g. turn-1 recalled passages) so they stay
    // inline as "[Note from the app]" instead of entering --system-prompt.
    while start < list.len() && role(list[start]) == Some("system") && !js::truthy(list[start].get("volatile")) {
        system.push(js::trim(content(list[start])));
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
    parts.push(format!("{}{}", js::trim(content(rest[last])), attachment_note(rest[last])));
    for message in after {
        parts.push(if role(message) == Some("assistant") {
            format!("Your reply so far, to be continued from where it stops:\n{}", content(message))
        } else {
            block(message)
        });
    }
    Prompt { system, prompt: parts.join("\n\n") }
}

/// A system prompt longer than this travels in the prompt, not as an argument (argument lists have a size limit).
pub const MAX_SYSTEM_ARG_CHARS: usize = 8000;

/// A folder a program may read, and what it will find there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadableDir {
    pub path: String,
    pub what: String,
}

/// What the program is told about the folders it may read, when the user has allowed that.
pub fn data_access_note(dirs: &[ReadableDir]) -> String {
    if dirs.is_empty() {
        return String::new();
    }
    let lines: Vec<String> = dirs.iter().map(|d| format!("- {}: {}", d.path, d.what)).collect();
    format!(
        "You may read (never change) these folders of the chat app the user is writing to you from, when it helps to answer:\n{}",
        lines.join("\n")
    )
}

/// Options Claude Code is started with. All are documented options of the
/// published program.
/// - No tools at all, or the three that only read, and those only inside the
///   folders named here (--restricted confines the file tools to the working
///   folders and takes away everything that runs commands or code).
/// - Nothing is asked of a person who is not there (--permission-prompts none
///   denies what would otherwise wait for an answer).
/// - The user's own Claude Code setup (CLAUDE.md, plugins, hooks, MCP
///   servers, skills) stays out of a chat that is not about a project.
/// - The conversation is kept by this app, not saved again as a session.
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

/// Options Codex CLI is started with (`codex exec`, its documented mode for
/// being run by another program). The read-only sandbox is its default; it is
/// named anyway so that a changed default or a user's config cannot widen it.
/// The prompt is read from standard input ("-").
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

const INSTRUCTIONS_HEADING: &str = "[Instructions for this conversation]";

/// What `invocation_for` is told besides the program's id.
#[derive(Debug, Clone, Copy, Default)]
pub struct InvocationOptions<'a> {
    pub messages: &'a [Value],
    pub model: &'a str,
    /// Folders the program may read (Claude Code only: Codex CLI's reach is its own sandbox's).
    pub read_dirs: &'a [String],
    pub read_note: &'a str,
    /// The folder the program is started in.
    pub cwd: &'a str,
}

/// Reads one line of a program's output stream as events for the app.
pub type LineReader = fn(&str) -> Vec<AgentEvent>;

/// Everything needed to start a program for one reply.
#[derive(Debug, Clone)]
pub struct Invocation {
    /// Its options, one item each: never joined, never re-read by a shell.
    pub args: Vec<String>,
    /// What goes to its standard input.
    pub prompt: String,
    /// The reader for its output lines.
    pub read_line: LineReader,
}

/// Everything needed to start the program `id` for one reply: its options, the
/// prompt for its standard input, and the reader for its output lines.
pub fn invocation_for(id: &str, options: &InvocationOptions) -> Invocation {
    let Prompt { mut system, mut prompt } = prompt_from_messages(options.messages);
    if !options.read_note.is_empty() {
        system = if system.is_empty() { options.read_note.to_owned() } else { format!("{system}\n\n{}", options.read_note) };
    }
    let lead = |system: &mut String, prompt: &mut String| {
        if !system.is_empty() {
            *prompt = format!("{INSTRUCTIONS_HEADING}\n{system}\n\n{prompt}");
        }
        system.clear();
    };
    if id == "claude-code" {
        // A leading '-' could be misparsed by CLI option parsers as a flag.
        // The limit is counted in characters here, where the JavaScript counts
        // UTF-16 units: the two differ only for characters outside the basic
        // plane (an emoji is one here, two there), and it is a round number
        // well under any system's limit on an argument either way.
        if system.chars().count() > MAX_SYSTEM_ARG_CHARS || system.starts_with('-') {
            lead(&mut system, &mut prompt);
        }
        return Invocation { args: claude_code_args(options.model, &system, options.read_dirs), prompt, read_line: read_claude_code_line };
    }
    // Codex CLI documents no option for a system prompt: it leads the prompt
    lead(&mut system, &mut prompt);
    Invocation { args: codex_cli_args(options.model, options.cwd), prompt, read_line: read_codex_cli_line }
}

/// What one line of a program's output says, for the app.
#[derive(Debug, Clone, PartialEq)]
pub enum AgentEvent {
    /// A new block of text begins (`{ textBreak: true }`).
    TextBreak,
    /// A piece of the reply. `whole`: the program delivers each message in one piece.
    Text { text: String, whole: bool },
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

fn parse_line(line: &str) -> Option<Value> {
    let text = js::trim(line);
    if !text.starts_with('{') {
        return None;
    }
    openchat_core::js::parse_json(text).ok()
}

/// `value ?? 0`, as a number. A count is a number in every stream these
/// programs write; anything else counts as nothing.
fn count(value: Option<&Value>) -> f64 {
    js::present(value).and_then(Value::as_f64).unwrap_or(0.0)
}

/// A sum of counts as JSON: a whole number is written as one ("612", not "612.0").
fn number(n: f64) -> Value {
    if n.fract() == 0.0 && n.abs() < 9_007_199_254_740_992.0 { json!(n as i64) } else { json!(n) }
}

fn usage(in_tokens: f64, out_tokens: f64) -> AgentEvent {
    AgentEvent::Usage(json!({ "inTokens": number(in_tokens), "outTokens": number(out_tokens) }))
}

fn text_of<'a>(value: Option<&'a Value>, key: &str) -> Option<&'a str> {
    value?.get(key)?.as_str().filter(|s| !s.is_empty())
}

fn type_of(value: Option<&Value>) -> Option<&str> {
    value?.get("type")?.as_str()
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
            if js::truthy(u) {
                let field = |key: &str| count(u.and_then(|u| u.get(key)));
                let in_tokens = field("input_tokens") + field("cache_creation_input_tokens") + field("cache_read_input_tokens");
                events.push(usage(in_tokens, field("output_tokens")));
            }
            let subtype = o.get("subtype");
            let result = o.get("result").and_then(Value::as_str);
            if js::truthy(o.get("is_error")) || (js::truthy(subtype) && subtype.and_then(Value::as_str) != Some("success")) {
                events.push(AgentEvent::Error(match result.filter(|r| !r.is_empty()) {
                    Some(result) => result.to_owned(),
                    None => format!("Claude Code stopped: {}", js::present(subtype).map_or("error".to_owned(), |s| js::string(Some(s)))),
                }));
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

/// What an error value of Codex CLI's stream says: the text itself, its
/// `message`, its `error.message`, or failing all of those the value as JSON.
fn error_text(value: Option<&Value>) -> String {
    if !js::truthy(value) {
        return String::new();
    }
    let Some(value) = value else { return String::new() };
    if let Value::String(text) = value {
        return text.clone();
    }
    let message = js::present(value.get("message")).or_else(|| js::present(value.get("error").and_then(|e| e.get("message"))));
    match message {
        Some(message) => js::string(Some(message)),
        None => value.to_string(),
    }
}

/// One line of Codex CLI's stream (`codex exec --json`) as the same events.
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
            let u = js::present(o.get("usage"));
            let field = |key: &str| count(u.and_then(|u| u.get(key)));
            vec![usage(field("input_tokens"), field("output_tokens")), AgentEvent::Completed]
        }
        Some("turn.failed") => vec![AgentEvent::Error(or(error_text(o.get("error")), "Codex CLI could not finish the turn"))],
        Some("error") => {
            let value = js::present(o.get("message")).or(o.get("error"));
            vec![AgentEvent::Error(or(error_text(value), "Codex CLI reported an error"))]
        }
        _ => Vec::new(),
    }
}
