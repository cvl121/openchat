//! The error most of the app passes around: a failure as the message the user is shown.
//!
//! An [`Error`] carries no kind and no code, only its text, and that text reaches the page as it
//! is (a command's failure becomes the message of the page's `Error`). So the text is written
//! for the user. Where it comes from, as the code has it:
//!
//! - A failure the user is expected to meet and can do something about (an API key the provider
//!   rejected, a file that is too large, a document of a type the library does not take, an
//!   update check that got an HTTP error) is translated: `Error::new(t!("errors.…"))`, with the
//!   key in every locale of `src/shared/locales/`.
//! - A failure that means broken or hostile input, or a fault in the app itself, is plain
//!   English and is not translated: a path that leaves its folder, a corrupt archive, a request
//!   that timed out ([`TIMEOUT_MESSAGE`]).
//! - The text of an error from the operating system or a library (`std::io::Error`,
//!   `serde_json::Error`, [`FetchError`]) is passed on unchanged through the `From`
//!   implementations below: it is detail in whatever language its source wrote it.
//!
//! A new message for the user belongs to the first kind.

use crate::http::FetchError;

/// The app's message for a request that ran out of time. The update check fails with it, and so
/// do the requests of `openchat-llm` and `openchat-auth` that have a time limit: one text, so
/// that the same failure reads the same wherever it happens. It is English in every locale. The
/// page shows it as it is; nothing there compares a message with this text.
pub const TIMEOUT_MESSAGE: &str = "The operation was aborted due to timeout";

/// A failure, as the text the page will show for it. The module's documentation says which
/// messages are translated.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct Error(
    /// The message.
    pub String,
);

impl Error {
    /// A failure with this message.
    pub fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }

    /// The message, as the user is shown it.
    pub fn message(&self) -> &str {
        &self.0
    }
}

impl From<String> for Error {
    fn from(message: String) -> Self {
        Self(message)
    }
}

impl From<&str> for Error {
    fn from(message: &str) -> Self {
        Self(message.to_owned())
    }
}

impl From<std::io::Error> for Error {
    fn from(err: std::io::Error) -> Self {
        Self(err.to_string())
    }
}

impl From<serde_json::Error> for Error {
    fn from(err: serde_json::Error) -> Self {
        Self(err.to_string())
    }
}

impl From<FetchError> for Error {
    fn from(err: FetchError) -> Self {
        Self(err.to_string())
    }
}

/// A result whose failure is an [`Error`], unless another type is named.
pub type Result<T, E = Error> = std::result::Result<T, E>;
