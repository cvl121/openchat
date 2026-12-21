//! Command-line agents: coding assistants the user has installed and signed in
//! to themselves (Claude Code, Codex CLI), which this app can ask for a reply
//! in place of calling a provider's API.
//!
//! - `prompt`: how a conversation becomes one prompt, the options each program
//!   is started with, how each program's output stream is read (the Rust twin
//!   of src/shared/cliAgents.js, whose table stays there).
//! - `program`: starting a program, and the stand-in point for tests.
//! - `agents`: finding the programs, the switches, one reply, stopping
//!   (the port of src/main/cliAgents.js).

mod agents;
mod js;
pub mod program;
pub mod prompt;

pub use agents::{
    AgentStatus, CliAgents, ConnectionTest, KILL_GRACE, Model, QUIET_TIMEOUT, Question, SearchEnv, SendError, Status, SwitchState,
    Switches, find_program, search_dirs,
};
pub use openchat_core::shared::is_cli_agent;
pub use program::{Child, Exit, Killer, Launch, Signal, SpawnFn, start_program};
pub use prompt::{
    AgentEvent, Invocation, InvocationOptions, LineReader, MAX_SYSTEM_ARG_CHARS, Prompt, ReadableDir, claude_code_args, codex_cli_args,
    data_access_note, invocation_for, prompt_from_messages, read_claude_code_line, read_codex_cli_line,
};
