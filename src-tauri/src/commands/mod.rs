//! Everything the page can ask of the Rust side: one Tauri command per capability, grouped by
//! area. `src/renderer/js/bridge.js` is the other half (it exposes each command as a function
//! on `window.tavern`), and `tests/commands.test.js` checks that the two sides agree on every
//! command and event name.
//!
//! # Rules every command keeps to
//!
//! - It answers with a value, or fails with a [`CommandError`] carrying the message the page
//!   shows.
//! - The page is not trusted. A path it sends is accepted only if the user picked it in a
//!   native dialog ([`crate::picked_paths::PickedPaths`]); a conversation is always in
//!   `chats/Assistant/`, whatever the page says; a destination for a saved file comes from a
//!   save dialog ([`dialogs::save_dialog`]).
//! - File and database work runs off the async runtime's threads through [`blocking`].
//!
//! # Events emitted to the page
//!
//! The event name constants live in [`crate::events`], and `bridge.js` holds the same list:
//!
//! | Event               | Emitted by                     | Payload                                             |
//! |---------------------|--------------------------------|-----------------------------------------------------|
//! | `llm:chunk`         | `commands/llm.rs`              | `{ requestId, text }`                               |
//! | `llm:reasoning`     | `commands/llm.rs`              | `{ requestId, text }`                               |
//! | `llm:image`         | `commands/llm.rs`              | `{ requestId, dataURL }`                            |
//! | `llm:done`          | `commands/llm.rs`              | `{ requestId, text, finishReason, usage }`          |
//! | `llm:error`         | `commands/llm.rs`              | `{ requestId, error, aborted }`                     |
//! | `menu:newChat`      | `menu.rs`                      | none                                                |
//! | `menu:settings`     | `menu.rs`                      | none                                                |
//! | `menu:search`       | `menu.rs`                      | none                                                |
//! | `menu:history`      | `menu.rs`                      | none                                                |
//! | `menu:regenerate`   | `menu.rs`                      | none                                                |
//! | `updates:available` | `updates.rs`                   | `{ version, url }`                                  |
//! | `updates:progress`  | `updates.rs`                   | whole percent (`0..=100`)                           |
//! | `app:beforeClose`   | `window.rs`                    | none                                                |

pub mod agents;
pub mod app;
pub mod dialogs;
pub mod llm;
pub mod recall;
pub mod signin;
pub mod storage;
pub mod updates;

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

/// What every fallible command returns.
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
