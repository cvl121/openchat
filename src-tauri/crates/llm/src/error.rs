//! What a request to a provider fails with: [`LlmError`].
//!
//! # The language of a message
//!
//! The page shows an error's `message` as it is. Which messages are translated, as the code has
//! it:
//!
//! - A failure the user is expected to meet is translated (`t!("errors.…")`, with the key in
//!   every locale of `src/shared/locales/`): the provider answered with an error
//!   (`errors.providerError`), it rejected the key, the balance could not be fetched, the
//!   connection stalled, the request ran out of time, the provider is unknown, there is nothing
//!   to draw.
//! - The detail inside `errors.providerError` is English or the provider's own: the text of its
//!   error body, "malformed JSON response: …", "malformed image archive: …".
//! - A message that describes a response no working provider sends stands alone in English:
//!   "Response exceeded N MB", "Stream line exceeded N MB without a newline", "Stream event
//!   exceeded N MB without ending", and "Stream error" for an error inside a stream that names
//!   no message. So does `openchat_core::error::TIMEOUT_MESSAGE`, which a connection test or
//!   a balance lookup that ran out of time fails with.
//! - An error the provider reports inside a stream is shown in its own words, with no frame
//!   around them, and a failure of the transport ([`FetchError`]) in the transport's.
//! - Two kinds of message are English because they are not shown as a failure: those of a
//!   stopped request ("This operation was aborted", "Aborted"), which the app reports to the
//!   page as a normal end ([`LlmError::is_stopped`]), and those of a model list that could not
//!   be fetched ("HTTP 500", "the model list is not a list"), which go to the log while
//!   `list_models` answers with the fallback list.
//!
//! A new message for the user belongs to the first kind.

use openchat_core::error::TIMEOUT_MESSAGE;
use openchat_core::http::FetchError;

/// What kind of failure an [`LlmError`] is. What follows from the difference is whether the
/// request is sent again ([`LlmError::is_retryable`]) and whether the user is shown a failure at
/// all ([`LlmError::is_stopped`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LlmErrorKind {
    /// The provider answered and the answer is a failure, or the request could not be made from
    /// what the page sent.
    Provider,
    /// The caller stopped the request. A normal outcome, not a failure.
    Stopped,
    /// A hard time limit ran out: a model list, a balance, a connection test.
    TimedOut,
    /// No response, or one that broke off.
    Network,
    /// A body that should have been JSON and is not.
    Malformed,
}

/// A failed request: the message the user is shown, and what the retry logic and the model
/// picker go by.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
#[error("{message}")]
pub struct LlmError {
    /// What the user is shown (the module's documentation says in which language).
    pub message: String,
    /// The HTTP status of the response, or 0 where there was none: the request never got an
    /// answer, or the failure came after a 200 (a stalled stream, an error inside a stream).
    pub status: u16,
    /// What the provider's error body said, bounded in length; "" where there was none. The
    /// rules that recognize one particular failure read it (a rejected key, reasoning that
    /// cannot be turned off).
    pub body: String,
    /// How long the provider asked to be left alone (its Retry-After header).
    pub retry_after_ms: Option<u64>,
    /// `Some(false)` marks a failure that sending the same request again cannot fix (see
    /// [`LlmError::is_retryable`]); `None` leaves the decision to the status.
    pub retryable: Option<bool>,
    /// Which kind of failure this is.
    pub kind: LlmErrorKind,
}

impl LlmError {
    fn of(kind: LlmErrorKind, message: impl Into<String>) -> Self {
        Self { message: message.into(), status: 0, body: String::new(), retry_after_ms: None, retryable: None, kind }
    }

    /// A provider error ([`LlmErrorKind::Provider`]) with no status yet; the `with_…` methods
    /// add what is known about it.
    pub fn new(message: impl Into<String>) -> Self {
        Self::of(LlmErrorKind::Provider, message)
    }

    /// The caller stopped the request. The app reports that as a normal end, not as a failure.
    pub fn stopped(message: impl Into<String>) -> Self {
        Self::of(LlmErrorKind::Stopped, message)
    }

    /// A hard time limit ran out, with the message every such failure in the app has.
    pub fn timed_out() -> Self {
        Self::of(LlmErrorKind::TimedOut, TIMEOUT_MESSAGE)
    }

    /// The request got no response, or the response broke off; `message` is the transport's text.
    pub fn network(message: impl Into<String>) -> Self {
        Self::of(LlmErrorKind::Network, message)
    }

    /// A body that should have been JSON and is not; `message` is the parser's text.
    pub fn malformed(message: impl Into<String>) -> Self {
        Self::of(LlmErrorKind::Malformed, message)
    }

    /// The same error with the HTTP status the provider answered with.
    pub fn with_status(mut self, status: u16) -> Self {
        self.status = status;
        self
    }

    /// The same error with what the provider's error body said.
    pub fn with_body(mut self, body: impl Into<String>) -> Self {
        self.body = body.into();
        self
    }

    /// The same error with the wait the provider asked for, in milliseconds.
    pub fn with_retry_after_ms(mut self, retry_after_ms: Option<u64>) -> Self {
        self.retry_after_ms = retry_after_ms;
        self
    }

    /// The same error, marked as one that is never retried (`Some(false)`) or left to its status
    /// (`None`).
    pub fn with_retryable(mut self, retryable: Option<bool>) -> Self {
        self.retryable = retryable;
        self
    }

    /// Whether the caller stopped the request: a user's stop, to be told apart from a failure.
    pub fn is_stopped(&self) -> bool {
        self.kind == LlmErrorKind::Stopped
    }

    /// Transient failures worth retrying: rate limits, server errors, network drops. A provider
    /// error with status 0 never got an HTTP status (a stalled stream, an in-stream error event)
    /// and counts like a raw socket error. Errors marked `retryable: Some(false)` are the
    /// exception: the response arrived and was unusable (an oversized stream line, a malformed
    /// image archive), or a non-streaming request used up its whole time budget. Sending the
    /// same request again would bill another generation for the same outcome.
    pub fn is_retryable(&self) -> bool {
        match self.kind {
            LlmErrorKind::Stopped => false,
            LlmErrorKind::Provider => self.retryable != Some(false) && (self.status == 0 || self.status == 429 || self.status >= 500),
            // A malformed body: retrying will not fix it
            LlmErrorKind::Malformed => false,
            LlmErrorKind::Network | LlmErrorKind::TimedOut => true,
        }
    }
}

impl From<FetchError> for LlmError {
    /// The message is the transport's own text: it says what failed (a name that does not
    /// resolve, a refused connection) better than a message of this crate could.
    fn from(err: FetchError) -> Self {
        match err {
            FetchError::Network(text) | FetchError::Body(text) => Self::network(text),
            FetchError::Decode(text) => Self::malformed(text),
        }
    }
}

impl From<LlmError> for openchat_core::Error {
    /// The app's commands fail with the message alone.
    fn from(err: LlmError) -> Self {
        openchat_core::Error::new(err.message)
    }
}
