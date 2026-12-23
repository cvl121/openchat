//! Command-line agents: coding assistants the user has installed and signed in
//! to themselves (Claude Code, Codex CLI), which this app can ask for a reply
//! in place of calling a provider's API.
//!
//! The app holds one [`CliAgents`] and asks it for a reply the way it asks `openchat-llm`
//! (`src-tauri/src/commands/llm.rs` picks one of the two by the provider id). Nothing here knows
//! of Tauri. The agent table itself (ids, labels, commands) lives in `src/shared/cliAgents.js`,
//! where the page imports it, and reaches this side through `openchat_core::shared::cli_agents`.
//!
//! # The rules this crate keeps
//!
//! This crate starts programs on the user's computer, so it is the part of the app where a
//! mistake costs most. What it does and what it never does:
//!
//! - It starts the program the user installed, as published, with documented options. It never
//!   ships, patches or wraps a copy of it. The program's name comes from the agent table, never
//!   from the page, and it is started by its full path, never through a shell (`discovery`,
//!   `program`).
//! - It never reads, stores or forwards the program's sign-in. The user signs in with the
//!   program itself; usage is on their own account. Nothing of the app's settings, an API key
//!   least of all, reaches a program (`environment`, [`CliAgents::send_message`]).
//! - It asks for a reply, with no option that lets the program run commands or change files.
//!   The options are a fixed list per program, held in two functions, [`claude_code_args`] and
//!   [`codex_cli_args`]; each says what every option is for, and a change to either needs a
//!   test.
//! - Nothing the page sends can become an option: `invocation` says how the model name and the
//!   system prompt are kept from it.
//! - Two switches guard all of it, both off until the user turns them on after a native
//!   confirmation (`switches`). What a program may read of the app's data when the second one
//!   is on, and what enforces that for each program, is written down in `data_access`.
//!
//! # The modules
//!
//! The type the app holds:
//! - `cli_agents`: [`CliAgents`] and everything it answers but a reply: the status Settings
//!   shows, changing the switches, the model list, the connection test, stopping everything.
//! - `send`: one reply, [`CliAgents::send_message`], as a sequence of named steps.
//!
//! Before a program is started:
//! - `switches`: the two switches, where they are kept, and the question asked before one goes
//!   on.
//! - `discovery`: which folders are searched for a program, and what counts as one.
//! - `data_access`: the folders a program may read when the user allows it, and what each
//!   program is given of them.
//! - `prompt`: how a conversation becomes one prompt.
//! - `invocation`: what a program is started with for a reply (options, prompt, reader), and
//!   the check on a model name. The place where the programs part ways, and where a third one
//!   is added.
//! - `claude_code`, `codex_cli`: one file per program, with its options and the reader of its
//!   output.
//! - `environment`: the environment a program is given.
//!
//! While it runs, and after:
//! - `program`: starting a process, with its streams, a way to stop it and its exit. Tests
//!   replace it with a stand-in.
//! - `running`: the programs that are running, and how one is ended.
//! - `events`: what a line of a program's output says, in terms the app acts on.
//! - `reply`: the reply put together from those events, and the end of standard error.
//! - `error`: [`SendError`], how a failure is worded for the user, and which words are
//!   translated.
//! - `text`: the end of a text by whole characters, and a JSON value of any type as words.
//!
//! # The path of one reply
//!
//! [`CliAgents::send_message`] (`send`) is given the conversation and the provider
//! configuration the page sent.
//!
//! 1. `send::resolve` reads the program's id and looks it up in the agent table, asks
//!    `switches` whether the agents are on, has `discovery` find the program, and checks the
//!    model name against `invocation::SAFE_MODEL`. A request that fails one of these starts
//!    nothing.
//! 2. `send::prepare` makes the folder the program is started in, takes the folders it may
//!    read from `data_access` (none unless that switch is on), and has `invocation` build the
//!    rest: `prompt` turns the conversation into text, `claude_code` or `codex_cli` gives the
//!    options and the reader. `environment` makes the environment.
//! 3. `program` starts the process, and `running` lists it so that it can be stopped.
//! 4. `send::exchange` writes the prompt to the program's standard input and reads its output.
//!    Each line goes through the program's reader into `events`, and `reply` hands the text to
//!    the caller's callbacks as it arrives. A stop by the caller, or a one-shot request that
//!    has waited too long, ends the request here; `running` then ends the program.
//! 5. `send::conclude` returns the whole reply, or has `error` word why there is none.

mod claude_code;
mod cli_agents;
mod codex_cli;
mod data_access;
mod discovery;
mod environment;
mod error;
mod events;
mod invocation;
mod program;
mod prompt;
mod reply;
mod running;
mod send;
mod switches;
mod text;

// What the app uses.
pub use cli_agents::{AgentStatus, CliAgents, ConnectionTest, Model, Status};
pub use error::SendError;
pub use switches::{Question, SwitchState, Switches};

// Public for this crate's integration tests (`tests/cli_agents/`) and for nothing else: the
// app calls none of these. They are public because the rules above are tested through them,
// from outside the crate: the stand-in for starting a program (with
// `CliAgents::with_spawn` and `CliAgents::with_search_dirs`), and the pure functions that
// decide what a program is started with and how its output is read.
pub use claude_code::{claude_code_args, read_claude_code_line};
pub use codex_cli::{codex_cli_args, read_codex_cli_line};
pub use data_access::{ReadableDir, data_access_note};
pub use discovery::{SearchEnv, default_search_dirs, find_program_in};
pub use events::{AgentEvent, LineReader};
pub use invocation::{Invocation, InvocationOptions, MAX_SYSTEM_ARG_CHARS, invocation_for};
pub use program::{Child, Exit, Killer, Launch, Signal, SpawnFn};
pub use prompt::{Prompt, prompt_from_messages};
pub use running::KILL_GRACE;
pub use send::QUIET_TIMEOUT;
