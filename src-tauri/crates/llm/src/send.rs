//! Sending a conversation and reading the reply: one attempt, and the retries around it.
//!
//! [`Llm::send_message`] builds the request once (`request/`) and sends it up to three times.
//! One attempt (`attempt_send`) makes the request and reads whichever of three kinds of
//! response the provider gives:
//!
//! - an archive of pictures (`read_archive`; NovelAI),
//! - a complete reply as one JSON document (`read_complete`),
//! - a stream of events (`read_stream`; `sse.rs` cuts it into payloads).
//!
//! What a payload holds is read by `extract.rs`, and reaches the caller through its
//! `ReplyCallbacks` as it arrives. Two things watch every attempt from outside: the caller's
//! stop and a time limit (`watch.rs`).
//!
//! # When a request is sent again
//!
//! - Never after anything reached the callbacks: the user has seen a part of the reply, and a
//!   second attempt would repeat it (and bill it again).
//! - Never after the caller's stop.
//! - Otherwise for a failure that may pass ([`LlmError::is_retryable`]): a rate limit, a server
//!   error, a network failure, a stalled stream. Twice at most, after the wait the provider
//!   asked for or 1 s and then 2 s.
//! - Once more, and without counting as a retry, when the provider refuses a request only
//!   because reasoning was set to off on a model that cannot turn it off: the same request goes
//!   out without that setting.

use crate::Llm;
use crate::config::Config;
use crate::error::{LlmError, LlmErrorKind};
use crate::extract;
use crate::js_compat::{display, number_from_str, number_or_zero, number_value, str_of};
use crate::regex;
use crate::request::{BuiltRequest, build_request};
use crate::sse::{MAX_SSE_IMAGE_LINE_CHARS, MAX_SSE_LINE_CHARS, SseOptions, sse_events};
use crate::watch::Watch;
use crate::wire::Wire;
use futures_util::StreamExt;
use openchat_core::http::{Request, Response};
use openchat_core::js_compat::{js_trim, parse_json, present, truthy};
use openchat_core::text::truncate_chars;
use openchat_core::zip::zip_image_data_urls;
use openchat_core::{CancellationToken, ReplyCallbacks, t};
use regex::Regex;
use serde_json::{Map, Value};
use std::sync::LazyLock;
use std::time::Duration;

/// How often a request that failed is sent again.
const MAX_SEND_RETRIES: u32 = 2;
/// The longest wait between two attempts, however long the provider asked for.
const LONGEST_RETRY_WAIT: Duration = Duration::from_secs(30);

// Error bodies end up in a toast: bound them, whatever the provider sent.
// In characters, never cutting one in two.
const MAX_ERROR_MESSAGE_CHARS: usize = 2000;
const MAX_RAW_ERROR_CHARS: usize = 500;

// NovelAI answers with a zip of PNGs; a few images are a few tens of MB
const MAX_ARCHIVE_BYTES: usize = 256 * 1024 * 1024;
// Complete JSON replies, catalogs and balances are capped before parsing
pub(crate) const MAX_JSON_RESPONSE_BYTES: usize = 64 * 1024 * 1024;
const MAX_ERROR_BODY_BYTES: usize = 4 * 1024 * 1024;

// What OpenRouter answers when reasoning was set to off for a model that always reasons
static REASONING_IS_MANDATORY: LazyLock<Regex> =
    LazyLock::new(|| regex(r"(?i-u:reasoning)[^.]*(?i-u:mandatory|cannot be disabled|can't be disabled)"));

/// A response body as text: UTF-8, broken bytes replaced by U+FFFD, a leading byte order mark
/// dropped. No body is refused over its encoding: what is in it is judged by what reads it.
pub(crate) fn decode_body(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    text.strip_prefix('\u{feff}').unwrap_or(&text).to_owned()
}

/// What a failed response says went wrong, bounded: the provider's own message where its body
/// has one, the start of the body otherwise. "" where the body could not be read.
pub(crate) async fn read_error_body(response: Response) -> String {
    let Ok(bytes) = read_body_capped(response, MAX_ERROR_BODY_BYTES).await else { return String::new() };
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
pub(crate) async fn read_body_capped(mut response: Response, max_bytes: usize) -> Result<Vec<u8>, LlmError> {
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

/// Whether `err` is OpenRouter refusing `request` only because it set reasoning to off on a
/// model that cannot turn it off.
fn reasoning_cannot_be_disabled(request: &BuiltRequest, err: &LlmError) -> bool {
    str_of(request.body.get("reasoning").and_then(|reasoning| reasoning.get("effort"))) == "none"
        && err.kind == LlmErrorKind::Provider
        && err.status == 400
        && REASONING_IS_MANDATORY.is_match(&err.body)
}

/// How long to wait before attempt `attempt + 1`: what the provider asked for, up to
/// `LONGEST_RETRY_WAIT`, or 1 s after the first attempt and 2 s after the second.
fn retry_delay(err: &LlmError, attempt: u32) -> Duration {
    match err.retry_after_ms {
        Some(ms) => Duration::from_millis(ms).min(LONGEST_RETRY_WAIT),
        None => Duration::from_millis(1000 * 2u64.pow(attempt)), // 1s, 2s
    }
}

/// The message for a response that is a failure or cannot be used: `errors.providerError`, with
/// `body` as the detail.
fn provider_error(config: &Config<'_>, status: u16, body: &str) -> String {
    t!("errors.providerError", label = config.label(), status = status, body = body)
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

impl Llm {
    /// Asks `config`'s provider for a reply to `messages` and returns the reply's whole text.
    ///
    /// `messages` and `config` are the page's own (see `request/mod.rs` and `config.rs`). The
    /// reply is streamed unless `config.params.stream_response` is `false` or the provider only
    /// draws pictures. Either way it reaches `callbacks` as it arrives:
    ///
    /// - `on_chunk(text)`: a piece of the reply's text (the whole of it when not streamed);
    /// - `on_reasoning(text)`: a piece of the model's thinking;
    /// - `on_image(dataURL)`: a picture the model made;
    /// - `on_finish_reason(reason)`: once at the end, the provider's stop reason in its own
    ///   word, where it gave one ("length", "max_tokens" or "MAX_TOKENS" mean the reply was cut
    ///   off at the token limit);
    /// - `on_usage(usage)`: once at the end, the token counts where the provider reported any,
    ///   as `{inTokens, outTokens, cachedTokens, cacheWriteTokens, costUSD}` with the fields
    ///   that were not reported left out (see `extract::usage`).
    ///
    /// Cancelling `cancel` stops the request; the result is then an error whose
    /// [`LlmError::is_stopped`] is true, and what was delivered until then stays delivered.
    ///
    /// Transient failures (429/5xx/network) are retried with backoff, but never once any
    /// content has reached the callbacks, and never after a stop (the module's documentation
    /// has the whole rule).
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

    /// One attempt: makes the request and reads the response, under the watch of the caller's
    /// stop and the clock. A response that is not a success is an error with the provider's
    /// status, its message and the wait it asked for.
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
        if !response.ok() {
            // No header must mean "use the default backoff", not zero delay
            let retry_after = response
                .header("retry-after")
                .filter(|header| !js_trim(header).is_empty())
                .map(number_from_str)
                .filter(|seconds| seconds.is_finite() && *seconds >= 0.0)
                .map(|seconds| (seconds * 1000.0) as u64);
            let body = watch.run(read_error_body(response)).await?;
            return Err(LlmError::new(provider_error(config, status, &body))
                .with_status(status)
                .with_body(body)
                .with_retry_after_ms(retry_after));
        }

        if request.zip {
            return read_archive(response, config, &watch, out).await;
        }
        let wire = Wire::of(config.provider());
        if !stream {
            return read_complete(response, config, wire, &watch, out).await;
        }
        read_stream(response, config, wire, &watch, out).await
    }
}

/// Reads a response that is an archive of pictures (NovelAI): every picture goes to `on_image`,
/// the finish reason is "stop", and the reply has no text.
async fn read_archive(response: Response, config: &Config<'_>, watch: &Watch<'_>, out: &mut Delivery<'_>) -> Result<String, LlmError> {
    let status = response.status;
    // Generated images only: one data URL per archived file, no text
    let archive = watch.run(read_body_capped(response, MAX_ARCHIVE_BYTES)).await??;
    // A 200 whose body is not a usable archive is a provider-side fault.
    // Retrying would pay for another generation to get the same answer.
    let images = zip_image_data_urls(&archive).map_err(|err| {
        LlmError::new(provider_error(config, status, &format!("malformed image archive: {}", err.message())))
            .with_status(status)
            .with_retryable(Some(false))
    })?;
    for image in &images {
        out.image(image);
    }
    out.to.finish_reason("stop");
    Ok(String::new())
}

/// Reads a reply that came in one piece, as one JSON document, and hands what it holds to the
/// callbacks in the order reasoning, text, images, finish reason, usage. Returns the text.
async fn read_complete(
    response: Response,
    config: &Config<'_>,
    wire: Wire,
    watch: &Watch<'_>,
    out: &mut Delivery<'_>,
) -> Result<String, LlmError> {
    let status = response.status;
    let bytes = watch.run(read_body_capped(response, MAX_JSON_RESPONSE_BYTES)).await??;
    // A 200 with an unparseable body is a provider bug, not a transient
    // failure: surface it once instead of retrying the whole request.
    let raw = decode_body(&bytes);
    let json = parse_json(&raw)
        .map_err(|err| LlmError::new(provider_error(config, status, &format!("malformed JSON response: {err}"))).with_status(status))?;
    if truthy(json.get("error")) {
        return Err(stream_error(&json["error"], raw));
    }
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
    Ok(text)
}

/// Reads a reply that is streamed: every event's reasoning, text and images go to the
/// callbacks as they arrive, the finish reason and the usage once at the end (the last finish
/// reason an event named; the usage fields of all events merged). An event that is no JSON is
/// skipped. Returns the text of all events together.
async fn read_stream(
    response: Response,
    config: &Config<'_>,
    wire: Wire,
    watch: &Watch<'_>,
    out: &mut Delivery<'_>,
) -> Result<String, LlmError> {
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
        if let Some(mut reported) = extract::usage(wire, &json) {
            let acc = usage.get_or_insert_default();
            if wire == Wire::Claude && reported.contains_key("inTokens") {
                let mut total = number_or_zero(reported.get("inTokens"));
                if !reported.contains_key("cachedTokens") {
                    total += number_or_zero(acc.get("cachedTokens"));
                }
                if !reported.contains_key("cacheWriteTokens") {
                    total += number_or_zero(acc.get("cacheWriteTokens"));
                }
                reported.insert("inTokens".to_owned(), number_value(total));
            }
            acc.extend(reported);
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

/// An error the provider reported inside the stream, after a 200. It has no HTTP status of its
/// own; `code` stands in where it is one. The message is the provider's own, and the kinds that
/// say the request itself is at fault are never retried.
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
