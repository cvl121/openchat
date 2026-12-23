//! What ends an attempt from outside: the caller's stop, and the clock.
//!
//! `send.rs` runs every step of an attempt (making the request, reading the body) inside a
//! [`Watch`]. A step is given up on when the caller cancels the request, or when it goes on for
//! too long:
//!
//! - A streamed reply may be silent for `STREAM_IDLE_TIMEOUT`. The limit is on silence, not on
//!   length: every piece that arrives, a keep-alive comment included, starts it over.
//! - A reply in one piece has `COMPLETE_TIMEOUT` from the request to the end of the body.

use crate::error::LlmError;
use openchat_core::sync::lock;
use openchat_core::{CancellationToken, t};
use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::time::Instant;

// Streaming: abort when no bytes arrive for this long (a stalled socket).
const STREAM_IDLE_TIMEOUT: Duration = Duration::from_secs(120);
// Non-streaming: the whole reply arrives at once, so a long generation looks
// exactly like a stall: bound the request end-to-end far more generously.
const COMPLETE_TIMEOUT: Duration = Duration::from_secs(10 * 60);

/// The moment at which an attempt is given up on. It is shared between the attempt that waits
/// for it and the SSE reader, which pushes it back with every piece it reads.
#[derive(Clone)]
struct Deadline {
    at: Arc<Mutex<Instant>>,
    stream: bool,
}

impl Deadline {
    /// How long an attempt may go without the deadline being pushed back.
    fn budget(stream: bool) -> Duration {
        if stream { STREAM_IDLE_TIMEOUT } else { COMPLETE_TIMEOUT }
    }

    fn new(stream: bool) -> Self {
        Self { at: Arc::new(Mutex::new(Instant::now() + Self::budget(stream))), stream }
    }

    /// The deadline as it is now.
    fn read(&self) -> Instant {
        *lock(&self.at)
    }

    /// The clock starts over: the deadline is a whole budget from now.
    fn push(&self) {
        *lock(&self.at) = Instant::now() + Self::budget(self.stream);
    }
}

/// What ends an attempt from outside: the caller's stop, and the clock.
/// A stalled connection would otherwise hang until manual stop. Streaming:
/// give up if no bytes arrive for STREAM_IDLE_TIMEOUT (reset on headers and
/// on every piece read). Non-streaming: one overall COMPLETE_TIMEOUT budget,
/// since nothing arrives until the model has finished.
pub(crate) struct Watch<'a> {
    cancel: &'a CancellationToken,
    deadline: Deadline,
    stream: bool,
}

impl<'a> Watch<'a> {
    pub fn new(cancel: &'a CancellationToken, stream: bool) -> Self {
        Self { cancel, deadline: Deadline::new(stream), stream }
    }

    /// The clock starts over.
    pub fn reset(&self) {
        self.deadline.push();
    }

    /// The same, as something the SSE reader can call for every piece it reads.
    pub fn resetter(&self) -> Box<dyn FnMut() + Send> {
        let deadline = self.deadline.clone();
        Box::new(move || deadline.push())
    }

    /// A stalled stream is retried like a dropped socket. A non-streaming
    /// request that ran out its whole budget is not: the model was working
    /// the entire time, and a retry would start that wait (and bill) again.
    fn ran_out(&self) -> LlmError {
        if self.stream {
            LlmError::new(t!("errors.connectionStalled"))
        } else {
            LlmError::new(t!("errors.requestTimedOut", minutes = COMPLETE_TIMEOUT.as_secs() / 60)).with_retryable(Some(false))
        }
    }

    /// Runs `work` until it is done, the caller stops the request, or the
    /// clock runs out. Either of the last two drops `work`, which ends the
    /// request it was making.
    pub async fn run<T>(&self, work: impl Future<Output = T>) -> Result<T, LlmError> {
        tokio::pin!(work);
        loop {
            let deadline = self.deadline.read();
            tokio::select! {
                biased;
                () = self.cancel.cancelled() => return Err(LlmError::stopped("This operation was aborted")),
                done = &mut work => return Ok(done),
                () = tokio::time::sleep_until(deadline) => {
                    // Something arrived meanwhile and moved the deadline: wait on
                    if self.deadline.read() <= deadline {
                        return Err(self.ran_out());
                    }
                }
            }
        }
    }
}
