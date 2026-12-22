//! What a program is started with for one reply: its options, the prompt for its standard
//! input, and the reader for its output.
//!
//! [`invocation_for`] is where the programs part ways. The prompt text is the same for each
//! (`prompt`); the options and the reader are the program's own (`claude_code`, `codex_cli`).
//!
//! # Adding a program
//!
//! 1. A row in `CLI_AGENTS` (`src/shared/cliAgents.js`): its id, label and command.
//! 2. A file here named for it, with its options and the reader of its output, as
//!    `claude_code.rs` has them.
//! 3. An arm in [`invocation_for`]. A test holds that every id of the table has one.
//! 4. Its install places in `discovery::default_search_dirs`, if PATH does not cover them.
//! 5. Tests for its options (`tests/cli_agents/options.rs`) and its reader
//!    (`tests/cli_agents/streams.rs`).
//!
//! # What of the page's reaches an argument
//!
//! The page is untrusted, and an argument that begins with `-` is an option to the program
//! that reads it. Two things the page sends can become an argument, and each is kept from ever
//! being read as an option:
//!
//! - The model name: `send_message` refuses one that does not match [`SAFE_MODEL`] before
//!   anything is started.
//! - The system prompt, for Claude Code: one that begins with `-`, or is too long for an
//!   argument, travels in the prompt on standard input instead.
//!
//! Everything else in the options is fixed text or a path the Rust side made. The conversation
//! itself is never an argument: it goes to standard input.

use crate::claude_code::{claude_code_args, read_claude_code_line};
use crate::codex_cli::{codex_cli_args, read_codex_cli_line};
use crate::events::LineReader;
use crate::prompt::{Prompt, prompt_from_messages};
use regex::Regex;
use serde_json::Value;
use std::sync::LazyLock;

/// A system prompt longer than this travels in the prompt, not as an argument (argument lists
/// have a size limit). In characters: a round number well under any system's limit on one
/// argument.
pub const MAX_SYSTEM_ARG_CHARS: usize = 8000;

/// What a model name must look like to be passed to a program: a letter or digit first, then
/// letters, digits and `. _ : / @ -` only.
///
/// The name comes from the page and becomes the argument after `--model` or `-m`. An argument
/// is text the program's option parser reads, so a "model" such as
/// `--dangerously-skip-permissions` would be an option, and the options are exactly what this
/// crate must decide alone. A name that cannot begin with `-` and holds no white space can
/// only ever be a name. `send_message` checks it before it starts anything; an empty name
/// needs no check, because then no option is passed at all.
pub(crate) static SAFE_MODEL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z0-9][A-Za-z0-9._:/@-]*$").expect("a valid pattern"));

/// What leads a system prompt that travels in the prompt.
const INSTRUCTIONS_HEADING: &str = "[Instructions for this conversation]";

/// What `invocation_for` is told besides the program's id.
#[derive(Debug, Clone, Copy, Default)]
pub struct InvocationOptions<'a> {
    /// The conversation, as the page sends it.
    pub messages: &'a [Value],
    /// The model to ask for, or empty for whatever the program is set to. It must have matched
    /// `SAFE_MODEL`: this module passes it on as it is.
    pub model: &'a str,
    /// Folders the program may read (Claude Code only: Codex CLI's reach is its own sandbox's).
    pub read_dirs: &'a [String],
    /// What the program is told about those folders (`data_access_note`), or empty. It joins
    /// the system prompt, for both programs.
    pub read_note: &'a str,
    /// The folder the program is started in.
    pub cwd: &'a str,
}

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
/// prompt for its standard input, and the reader for its output lines. `None` for an id this
/// crate has no program for (every id of the agent table has one).
pub fn invocation_for(id: &str, options: &InvocationOptions) -> Option<Invocation> {
    let Prompt { mut system, mut prompt } = prompt_from_messages(options.messages);
    if !options.read_note.is_empty() {
        system = if system.is_empty() { options.read_note.to_owned() } else { format!("{system}\n\n{}", options.read_note) };
    }
    // Move the system prompt to the head of the prompt, under its heading
    let lead = |system: &mut String, prompt: &mut String| {
        if !system.is_empty() {
            *prompt = format!("{INSTRUCTIONS_HEADING}\n{system}\n\n{prompt}");
        }
        system.clear();
    };
    match id {
        "claude-code" => {
            // A leading '-' could be misparsed by CLI option parsers as a flag.
            // The limit is counted in characters: it is a round number well under any
            // system's limit on an argument, whatever the characters are.
            if system.chars().count() > MAX_SYSTEM_ARG_CHARS || system.starts_with('-') {
                lead(&mut system, &mut prompt);
            }
            Some(Invocation { args: claude_code_args(options.model, &system, options.read_dirs), prompt, read_line: read_claude_code_line })
        }
        "codex-cli" => {
            // Codex CLI documents no option for a system prompt: it leads the prompt
            lead(&mut system, &mut prompt);
            Some(Invocation { args: codex_cli_args(options.model, options.cwd), prompt, read_line: read_codex_cli_line })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_model_name_is_a_name_and_never_an_option() {
        for good in ["sonnet", "gpt-5.2", "claude-opus-4-5@20251101", "openai/gpt-x:free", "o3"] {
            assert!(SAFE_MODEL.is_match(good), "{good}");
        }
        for bad in ["--dangerously-skip-permissions", "-m", "a b", "a\nb", "sonnet\n", "", "é", "a;b", "$(x)"] {
            assert!(!SAFE_MODEL.is_match(bad), "{bad:?}");
        }
    }
}
