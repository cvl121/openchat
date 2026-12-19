//! Everything the page can ask of the Rust side: one command per channel,
//! grouped by what it is about. src/renderer/js/bridge.js is the other half
//! (it exposes each command as a function on `window.tavern`).
//!
//! What every command keeps to:
//! - It answers with a value, or fails with the message the page shows.
//! - The page is not trusted. A path it sends is used only if the user picked
//!   it (`AppState::minted_file`); a conversation is always in
//!   chats/Assistant/, whatever the page says; a destination for a saved file
//!   comes from a save dialog.
//! - A reply being streamed is pushed to the page as `llm:chunk` /
//!   `llm:reasoning` / `llm:done` / `llm:error` events that carry the
//!   request's id.

pub mod models;
pub mod recall;
pub mod shell;
pub mod signin;
pub mod storage;

use serde::Serialize;

/// A command's failure: the message, as the page's `Error` will carry it.
#[derive(Debug)]
pub struct CommandError(pub String);

impl Serialize for CommandError {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl<E: std::fmt::Display> From<E> for CommandError {
    fn from(err: E) -> Self {
        Self(err.to_string())
    }
}

pub type CommandResult<T> = Result<T, CommandError>;

/// Run file or database work off the async runtime's own threads.
pub async fn blocking<T, E, F>(work: F) -> CommandResult<T>
where
    T: Send + 'static,
    E: std::fmt::Display + Send + 'static,
    F: FnOnce() -> Result<T, E> + Send + 'static,
{
    Ok(tauri::async_runtime::spawn_blocking(work).await??)
}
