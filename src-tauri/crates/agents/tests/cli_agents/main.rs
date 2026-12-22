//! The tests of the command-line agents, through the crate's public API: how a conversation
//! becomes a prompt, what each program is started with, how its output is read, the switches
//! that guard it, and what a reply, a failure and a stop look like to the caller.
//!
//! No real program is started (but for the tests of `real_program.rs` and one of `status.rs`,
//! which say so): the function that starts a program is replaced by a stand-in, and the
//! "installed program" is an empty file in a folder of the test's own. `support.rs` has both.
//!
//! One file per subject. A test's name begins with what it is about (`send_message_…`,
//! `claude_code_args_…`) and goes on to state the rule it checks.

mod data_access;
mod discovery;
mod failures;
mod models;
mod options;
mod prompt;
#[cfg(unix)]
mod real_program;
mod replies;
mod status;
mod stopping;
mod streams;
mod support;
mod switches;
mod table;
mod threads;
