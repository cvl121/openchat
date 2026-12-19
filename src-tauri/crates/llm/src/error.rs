//! What a request to a provider fails with.

use openchat_core::http::FetchError;

/// Which of the errors `src/main/llm.js` throws this one is. The JavaScript
/// tells them apart by class and name; what follows from the difference is
/// whether the request is sent again and whether the user is shown a failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LlmErrorKind {
    /// The JavaScript `LLMError`: the provider answered and the answer is a
    /// failure, or the request could not be made from what the page sent.
    Provider,
    /// The caller stopped the request (the JavaScript `AbortError`). A normal
    /// outcome, not a failure.
    Stopped,
    /// A hard time limit ran out: a model list, a balance, a connection test
    /// (the JavaScript `TimeoutError`).
    TimedOut,
    /// No response, or one that broke off: what a failed `fetch` throws.
    Network,
    /// A body that should have been JSON and is not (the JavaScript `SyntaxError`).
    Malformed,
}

/// A failed request: the message the user is shown, the HTTP status (0 where
/// there was none) and what the provider's error body said.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
#[error("{message}")]
pub struct LlmError {
    pub message: String,
    pub status: u16,
    pub body: String,
    /// How long the provider asked to be left alone (its Retry-After header).
    pub retry_after_ms: Option<u64>,
    /// `Some(false)` marks a failure that sending the same request again
    /// cannot fix (see `is_retryable`); `None` leaves the decision to the status.
    pub retryable: Option<bool>,
    pub kind: LlmErrorKind,
}

impl LlmError {
    fn of(kind: LlmErrorKind, message: impl Into<String>) -> Self {
        Self { message: message.into(), status: 0, body: String::new(), retry_after_ms: None, retryable: None, kind }
    }

    /// A provider error with no status yet.
    pub fn new(message: impl Into<String>) -> Self {
        Self::of(LlmErrorKind::Provider, message)
    }

    pub fn stopped(message: impl Into<String>) -> Self {
        Self::of(LlmErrorKind::Stopped, message)
    }

    pub fn timed_out() -> Self {
        Self::of(LlmErrorKind::TimedOut, "The operation was aborted due to timeout")
    }

    pub fn network(message: impl Into<String>) -> Self {
        Self::of(LlmErrorKind::Network, message)
    }

    pub fn malformed(message: impl Into<String>) -> Self {
        Self::of(LlmErrorKind::Malformed, message)
    }

    pub fn with_status(mut self, status: u16) -> Self {
        self.status = status;
        self
    }

    pub fn with_body(mut self, body: impl Into<String>) -> Self {
        self.body = body.into();
        self
    }

    pub fn with_retry_after_ms(mut self, retry_after_ms: Option<u64>) -> Self {
        self.retry_after_ms = retry_after_ms;
        self
    }

    pub fn with_retryable(mut self, retryable: Option<bool>) -> Self {
        self.retryable = retryable;
        self
    }

    /// Whether the caller stopped the request: a user's stop, to be told
    /// apart from a failure.
    pub fn is_stopped(&self) -> bool {
        self.kind == LlmErrorKind::Stopped
    }

    /// Transient failures worth retrying: rate limits, server errors, network
    /// drops. A provider error with status 0 never got an HTTP status (a
    /// stalled stream, an in-stream error event) and counts like a raw socket
    /// error. Errors marked `retryable: Some(false)` are the exception: the
    /// response arrived and was unusable (an oversized stream line, a
    /// malformed image archive), or a non-streaming request used up its whole
    /// time budget. Sending the same request again would bill another
    /// generation for the same outcome.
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
    /// The message is the transport's own text, as the JavaScript showed the
    /// message of whatever `fetch` threw.
    fn from(err: FetchError) -> Self {
        match err {
            FetchError::Network(text) | FetchError::Body(text) => Self::network(text),
            FetchError::Decode(text) => Self::malformed(text),
        }
    }
}

impl From<LlmError> for openchat_core::Error {
    fn from(err: LlmError) -> Self {
        openchat_core::Error::new(err.message)
    }
}
