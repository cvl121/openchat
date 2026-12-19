//! Sending a conversation and reading the reply: one attempt, and the
//! retries around it.

use crate::Llm;
use crate::error::{LlmError, LlmErrorKind};
use crate::extract::{self, Wire};
use crate::js::{decode_body, display, number_from_str, parse_json, present, str_of, trim, truthy};
use crate::request::{BuiltRequest, Config, build_request};
use crate::rules::regex;
use crate::sse::{MAX_SSE_IMAGE_LINE_CHARS, MAX_SSE_LINE_CHARS, SseOptions, sse_events};
use futures_util::StreamExt;
use openchat_core::http::{Request, Response};
use openchat_core::text::truncate_chars;
use openchat_core::zip::zip_image_data_urls;
use openchat_core::{CancellationToken, ReplyCallbacks, t};
use regex::Regex;
use serde_json::{Map, Value};
use std::future::Future;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;
use tokio::time::Instant;

const MAX_SEND_RETRIES: u32 = 2;
// Streaming: abort when no bytes arrive for this long (a stalled socket).
const STREAM_IDLE_TIMEOUT: Duration = Duration::from_secs(120);
// Non-streaming: the whole reply arrives at once, so a long generation looks
// exactly like a stall: bound the request end-to-end far more generously.
const COMPLETE_TIMEOUT: Duration = Duration::from_secs(10 * 60);

// Error bodies end up in a toast: bound them, whatever the provider sent.
// In characters, never cutting one in two (the JavaScript cut at UTF-16 units).
const MAX_ERROR_MESSAGE_CHARS: usize = 2000;
const MAX_RAW_ERROR_CHARS: usize = 500;

// NovelAI answers with a zip of PNGs; a few images are a few tens of MB
const MAX_ARCHIVE_BYTES: usize = 256 * 1024 * 1024;

static REASONING_IS_MANDATORY: LazyLock<Regex> =
    LazyLock::new(|| regex(r"(?i-u:reasoning)[^.]*(?i-u:mandatory|cannot be disabled|can't be disabled)"));

/// What a failed response says went wrong, bounded: the provider's own
/// message where its body has one, the start of the body otherwise.
pub(crate) async fn read_error_body(response: Response) -> String {
    let Ok(bytes) = response.into_bytes().await else { return String::new() };
    let text = decode_body(&bytes);
    let Ok(parsed) = parse_json(&text) else { return truncate_chars(&text, MAX_RAW_ERROR_CHARS).to_owned() };
    // Gemini wraps some errors in a one-element array
    let json = match &parsed {
        Value::Array(items) => items.first(),
        other => Some(other),
    };
    let field = |key: &str| json.and_then(|json| json.get(key));
    let message = present(field("error").and_then(|error| error.get("message")))
        .or_else(|| present(field("message")))
        .or_else(|| field("error").filter(|error| error.is_string()));
    match message {
        None => truncate_chars(&text, MAX_RAW_ERROR_CHARS).to_owned(),
        Some(Value::String(message)) => truncate_chars(message, MAX_ERROR_MESSAGE_CHARS).to_owned(),
        Some(other) => truncate_chars(&other.to_string(), MAX_ERROR_MESSAGE_CHARS).to_owned(),
    }
}

/// Read a response body into one buffer, refusing to buffer more than `max_bytes`.
async fn read_body_capped(mut response: Response, max_bytes: usize) -> Result<Vec<u8>, LlmError> {
    let mut all = Vec::new();
    while let Some(piece) = response.body.next().await {
        let piece = piece?;
        if all.len() + piece.len() > max_bytes {
            return Err(LlmError::new(format!("Response exceeded {} MB", max_bytes >> 20))
                .with_status(response.status)
                .with_retryable(Some(false)));
        }
        all.extend_from_slice(&piece);
    }
    Ok(all)
}

fn reasoning_cannot_be_disabled(request: &BuiltRequest, err: &LlmError) -> bool {
    str_of(request.body.get("reasoning").and_then(|reasoning| reasoning.get("effort"))) == "none"
        && err.kind == LlmErrorKind::Provider
        && err.status == 400
        && REASONING_IS_MANDATORY.is_match(&err.body)
}

fn retry_delay(err: &LlmError, attempt: u32) -> Duration {
    match err.retry_after_ms {
        Some(ms) => Duration::from_millis(ms.min(30_000)),
        None => Duration::from_millis(1000 * 2u64.pow(attempt)), // 1s, 2s
    }
}

/// The caller's callbacks, with a note of whether anything the user can see
/// went through them: once it has, the request is never sent again.
struct Delivery<'a> {
    to: &'a ReplyCallbacks,
    delivered: bool,
}

impl Delivery<'_> {
    fn chunk(&mut self, text: &str) {
        self.delivered = true;
        self.to.chunk(text);
    }

    fn image(&mut self, data_url: &str) {
        self.delivered = true;
        self.to.image(data_url);
    }

    /// Reasoning is user-visible too: once any arrived, a retry would replay it.
    fn reasoning(&mut self, text: &str) {
        self.delivered = true;
        self.to.reasoning(text);
    }
}

/// What ends an attempt from outside: the caller's stop, and the clock.
/// A stalled connection would otherwise hang until manual stop. Streaming:
/// give up if no bytes arrive for STREAM_IDLE_TIMEOUT (reset on headers and
/// on every piece read). Non-streaming: one overall COMPLETE_TIMEOUT budget,
/// since nothing arrives until the model has finished.
struct Watch<'a> {
    cancel: &'a CancellationToken,
    deadline: Arc<Mutex<Instant>>,
    stream: bool,
}

fn budget(stream: bool) -> Duration {
    if stream { STREAM_IDLE_TIMEOUT } else { COMPLETE_TIMEOUT }
}

fn read_deadline(deadline: &Mutex<Instant>) -> Instant {
    *deadline.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn push_deadline(deadline: &Mutex<Instant>, stream: bool) {
    *deadline.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Instant::now() + budget(stream);
}

impl<'a> Watch<'a> {
    fn new(cancel: &'a CancellationToken, stream: bool) -> Self {
        Self { cancel, deadline: Arc::new(Mutex::new(Instant::now() + budget(stream))), stream }
    }

    /// The clock starts over.
    fn reset(&self) {
        push_deadline(&self.deadline, self.stream);
    }

    /// The same, as something the SSE reader can call for every piece it reads.
    fn resetter(&self) -> Box<dyn FnMut() + Send> {
        let (deadline, stream) = (self.deadline.clone(), self.stream);
        Box::new(move || push_deadline(&deadline, stream))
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
    async fn run<T>(&self, work: impl Future<Output = T>) -> Result<T, LlmError> {
        tokio::pin!(work);
        loop {
            let deadline = read_deadline(&self.deadline);
            tokio::select! {
                biased;
                () = self.cancel.cancelled() => return Err(LlmError::stopped("This operation was aborted")),
                done = &mut work => return Ok(done),
                () = tokio::time::sleep_until(deadline) => {
                    // Something arrived meanwhile and moved the deadline: wait on
                    if read_deadline(&self.deadline) <= deadline {
                        return Err(self.ran_out());
                    }
                }
            }
        }
    }
}

impl Llm {
    /// Stream a chat completion. Calls `on_chunk(text)` as tokens arrive,
    /// `on_image(dataURL)` for image outputs (image-capable models),
    /// `on_reasoning(text)` for the model's thinking, `on_finish_reason(reason)`
    /// with the provider's stop reason (e.g. 'length' when the response was
    /// truncated by the max-tokens limit), and `on_usage({inTokens, outTokens})`
    /// with the provider-reported token counts when available. Returns the full
    /// response text. Stopped through `cancel`.
    ///
    /// Transient failures (429/5xx/network) are retried with backoff, but never
    /// once any content has reached the callbacks, and never after a stop.
    pub async fn send_message(
        &self,
        messages: &[Value],
        config: &Value,
        callbacks: &ReplyCallbacks,
        cancel: &CancellationToken,
    ) -> Result<String, LlmError> {
        let config = Config::new(config);
        // Image-only providers answer with one archive per request: nothing to
        // stream, and the generous non-streaming timeout suits a diffusion run
        let stream = config.param("stream_response") != Some(&Value::Bool(false)) && !config.image_only();
        let mut request = build_request(messages, &config, stream)?;
        let mut delivery = Delivery { to: callbacks, delivered: false };
        let mut attempt = 0;
        loop {
            let err = match self.attempt_send(&request, &config, stream, &mut delivery, cancel).await {
                Ok(text) => return Ok(text),
                Err(err) => err,
            };
            // Reasoning set to off on a model that cannot turn it off (OpenRouter:
            // "Reasoning is mandatory for this endpoint and cannot be disabled").
            // Off means off where the model allows it: send the request again at
            // the model's own default instead of failing every message.
            if reasoning_cannot_be_disabled(&request, &err) && !delivery.delivered && !cancel.is_cancelled() {
                if let Value::Object(body) = &mut request.body {
                    body.shift_remove("reasoning");
                }
                continue;
            }
            if delivery.delivered || attempt >= MAX_SEND_RETRIES || !err.is_retryable() || cancel.is_cancelled() {
                return Err(err);
            }
            tokio::select! {
                biased;
                () = cancel.cancelled() => return Err(LlmError::stopped("Aborted")),
                () = tokio::time::sleep(retry_delay(&err, attempt)) => {}
            }
            attempt += 1;
        }
    }

    async fn attempt_send(
        &self,
        request: &BuiltRequest,
        config: &Config<'_>,
        stream: bool,
        out: &mut Delivery<'_>,
        cancel: &CancellationToken,
    ) -> Result<String, LlmError> {
        let watch = Watch::new(cancel, stream);
        let mut outgoing = Request::post(&request.url);
        for (name, value) in &request.headers {
            outgoing = outgoing.header(name, value);
        }
        // Inside the watch, so that a request stopped before it began is never made
        let response = watch.run(async { self.fetch.fetch(outgoing.body(request.body.to_string())).await }).await??;
        if stream {
            watch.reset(); // headers arrived: the idle clock starts over
        }
        let status = response.status;
        let provider_error = |body: &str| t!("errors.providerError", label = config.label(), status = status, body = body);
        if !response.ok() {
            // No header must mean "use the default backoff", not zero delay
            let retry_after = response
                .header("retry-after")
                .filter(|header| !trim(header).is_empty())
                .map(number_from_str)
                .filter(|seconds| seconds.is_finite() && *seconds >= 0.0)
                .map(|seconds| (seconds * 1000.0) as u64);
            let body = watch.run(read_error_body(response)).await?;
            return Err(LlmError::new(provider_error(&body)).with_status(status).with_body(body).with_retry_after_ms(retry_after));
        }

        if request.zip {
            // Generated images only: one data URL per archived file, no text
            let archive = watch.run(read_body_capped(response, MAX_ARCHIVE_BYTES)).await??;
            // A 200 whose body is not a usable archive is a provider-side fault.
            // Retrying would pay for another generation to get the same answer.
            let images = zip_image_data_urls(&archive).map_err(|err| {
                LlmError::new(provider_error(&format!("malformed image archive: {}", err.message())))
                    .with_status(status)
                    .with_retryable(Some(false))
            })?;
            for image in &images {
                out.image(image);
            }
            out.to.finish_reason("stop");
            return Ok(String::new());
        }

        let wire = Wire::of(config.provider());
        if !stream {
            let bytes = watch.run(response.into_bytes()).await??;
            // A 200 with an unparseable body is a provider bug, not a transient
            // failure: surface it once instead of retrying the whole request.
            let json = parse_json(&decode_body(&bytes))
                .map_err(|err| LlmError::new(provider_error(&format!("malformed JSON response: {err}"))).with_status(status))?;
            if let Some(think) = extract::reasoning_complete(wire, &json) {
                out.reasoning(&think);
            }
            let text = extract::complete(wire, &json);
            if !text.is_empty() {
                out.chunk(&text);
            }
            for image in extract::images(wire, &json) {
                out.image(&image);
            }
            let reason = extract::finish_reason(wire, &json);
            if truthy(reason) {
                out.to.finish_reason(&display(reason));
            }
            if let Some(usage) = extract::usage(wire, &json) {
                out.to.usage(&Value::Object(usage));
            }
            return Ok(text);
        }

        let mut full = String::new();
        let mut finish_reason: Option<Value> = None;
        let mut usage: Option<Map<String, Value>> = None;
        // The idle clock restarts on every chunk read, not per parsed event: a
        // provider sending keep-alive comments while a model thinks, or a multi-MB
        // image line still arriving, is a live connection.
        let mut events = sse_events(
            Some(response.body),
            SseOptions {
                on_activity: Some(watch.resetter()),
                max_line_chars: if truthy(config.get("requestImages")) { MAX_SSE_IMAGE_LINE_CHARS } else { MAX_SSE_LINE_CHARS },
            },
        );
        while let Some(data) = watch.run(events.next()).await? {
            let data = data?;
            let Ok(json) = parse_json(&data) else { continue };
            if truthy(json.get("error")) {
                return Err(stream_error(&json["error"], data));
            }
            if let Some(think) = extract::reasoning_chunk(wire, &json) {
                out.reasoning(&think);
            }
            if let Some(text) = extract::chunk(wire, &json) {
                full.push_str(&text);
                out.chunk(&text);
            }
            for image in extract::images(wire, &json) {
                out.image(&image);
            }
            if let Some(reason) = extract::finish_reason(wire, &json) {
                finish_reason = Some(reason.clone());
            }
            if let Some(reported) = extract::usage(wire, &json) {
                usage.get_or_insert_default().extend(reported);
            }
        }
        if truthy(finish_reason.as_ref()) {
            out.to.finish_reason(&display(finish_reason.as_ref()));
        }
        if let Some(usage) = usage {
            out.to.usage(&Value::Object(usage));
        }
        Ok(full)
    }
}

/// An error the provider reported inside the stream, after a 200. It has no
/// HTTP status of its own; `code` stands in where it is one.
fn stream_error(error: &Value, data: String) -> LlmError {
    let message = match present(error.get("message")) {
        Some(Value::String(message)) => message.clone(),
        Some(other) => other.to_string(),
        None => error.as_str().unwrap_or("Stream error").to_owned(),
    };
    let code = error.get("code").and_then(Value::as_f64).filter(|code| code.fract() == 0.0);
    let status = code.filter(|code| (0.0..=f64::from(u16::MAX)).contains(code)).map_or(0, |code| code as u16);
    let kind = str_of(error.get("type"));
    let never_retried = matches!(kind, "invalid_request_error" | "authentication_error" | "permission_error" | "not_found_error");
    LlmError::new(message).with_status(status).with_body(data).with_retryable(never_retried.then_some(false))
}
