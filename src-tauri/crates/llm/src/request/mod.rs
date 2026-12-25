//! Building the request for one reply: the URL, the headers and the JSON body, for every
//! provider.
//!
//! [`build_request`] picks the provider; the body comes from the file of its format:
//!
//! - `openai.rs`: Chat Completions, which OpenRouter, NanoGPT and OpenAI share.
//! - `claude.rs`: Anthropic's Messages API.
//! - `gemini.rs`: Google's `generateContent`.
//! - `novelai.rs`: NovelAI's image generation (one picture per request, no conversation).
//! - `message.rs`: reading one of the page's messages, which the builders share.
//!
//! # What the page sends
//!
//! `messages` is the list `src/renderer/js/promptBuilder.js` builds: the system prompt and, if
//! there is one, the summary of compressed messages as leading `system` messages; the
//! conversation as `user` and `assistant` messages; and, placed among those, a `system` message
//! with the conversation's instructions and one with the retrieved passages. The last is marked
//! `volatile: true`: it differs on every turn, and a prompt cache must not be keyed on it. A
//! message may carry attachments beside its text: `images` (data URLs) and `files` (PDFs, as
//! `{name, dataURL}`); each builder maps them to its provider's content parts.
//!
//! # Why the bodies are JSON values and not typed structs
//!
//! What the page sent goes out as it came: a number is not rewritten (the page's `1` is not sent
//! as `1.0`), and a field the page left out is left out, so that the provider applies its own
//! default. A body's fields are written in the order the code inserts them (serde_json keeps
//! insertion order here), which the tests pin byte for byte.

mod claude;
mod gemini;
mod message;
mod novelai;
mod openai;

use crate::config::Config;
use crate::error::LlmError;
use crate::js_compat::{display, str_of};
use crate::rules::accepts_prefill;
use message::has_role;
use openchat_core::{APP_NAME, t};
use serde_json::{Map, Value, json};
use std::borrow::Cow;

/// The version of Anthropic's API this app speaks, sent as the `anthropic-version` header with
/// every request to it (a conversation, and the model list in `catalog.rs`). The rules for
/// Claude models in `rules.rs` describe what this version accepts.
pub(crate) const ANTHROPIC_VERSION: &str = "2023-06-01";

/// One request, ready to be sent: a POST of `body` as JSON to `url`.
pub(crate) struct BuiltRequest {
    /// Where the request goes: the provider's endpoint, or the one the user set in its place.
    pub url: String,
    /// The headers, the API key among them.
    pub headers: Vec<(String, String)>,
    /// The body. It stays a value until it is sent, because one retry changes it (see
    /// `send.rs`: reasoning that cannot be turned off).
    pub body: Value,
    /// The answer is a zip of PNGs, never SSE or JSON.
    pub zip: bool,
}

/// Puts `value` under `key` unless it is missing. A field the page did not send is not sent to
/// the provider either; one it sent as null goes out as null.
fn put(object: &mut Map<String, Value>, key: &str, value: Option<&Value>) {
    if let Some(value) = value {
        object.insert(key.to_owned(), value.clone());
    }
}

/// The marker that ends a cacheable prefix of a prompt, for Anthropic's models (directly, and
/// through OpenRouter, which passes it on).
fn cache_breakpoint() -> Value {
    json!({ "type": "ephemeral" })
}

/// Whether a content block is a text block (`{"type": "text", …}`).
fn is_text_block(block: Option<&Value>) -> bool {
    block.and_then(|b| b.get("type")).and_then(Value::as_str) == Some("text")
}

// What a model that cannot be prefilled is asked instead (see rules::accepts_prefill)
const CONTINUE_INSTRUCTION: &str = "Continue your previous message from exactly where it stops. Write only what comes next: start with the very next \
characters (with a leading space or line break if one is needed), repeat nothing, and add no introduction.";

/// `messages`, with a user turn asking for the rest added where the list ends in a partial
/// reply (an `assistant` message last) and the model would not continue it in place. A model
/// that does continue a prefill gets the list as it is.
fn with_continuation<'m>(messages: &'m [Value], config: &Config) -> Cow<'m, [Value]> {
    if !messages.last().is_some_and(|last| has_role(last, "assistant")) || accepts_prefill(config.provider(), &config.model()) {
        return Cow::Borrowed(messages);
    }
    let mut all = messages.to_vec();
    all.push(json!({ "role": "user", "content": CONTINUE_INSTRUCTION }));
    Cow::Owned(all)
}

/// The headers of a JSON request: the content type, then `extra`.
fn json_headers(extra: &[(&str, String)]) -> Vec<(String, String)> {
    let mut headers = vec![("Content-Type".to_owned(), "application/json".to_owned())];
    headers.extend(extra.iter().map(|(name, value)| ((*name).to_owned(), value.clone())));
    headers
}

/// The request that asks `config`'s provider for a reply to `messages`.
///
/// `stream` asks for the reply as an event stream (`true`) or in one piece (`false`). It is
/// ignored for NovelAI, whose answer is always one archive of pictures; `send.rs` passes `false`
/// for it.
///
/// Fails without a request when the provider id is not one of the arms below
/// (`errors.unknownProvider`), and for NovelAI when no user message holds a prompt to draw.
/// The API key is not checked: a missing or wrong one is the provider's error to report.
pub(crate) fn build_request(messages: &[Value], config: &Config, stream: bool) -> Result<BuiltRequest, LlmError> {
    let base = config.base_url();
    let messages = if config.image_only() { Cow::Borrowed(messages) } else { with_continuation(messages, config) };
    let bearer = || format!("Bearer {}", config.api_key());

    match config.provider() {
        "openrouter" => Ok(BuiltRequest {
            url: format!("{base}/chat/completions"),
            headers: json_headers(&[("Authorization", bearer()), ("X-Title", APP_NAME.to_owned())]),
            body: openai::openai_compatible_body(&messages, config, stream),
            zip: false,
        }),
        "openai" | "nanogpt" => Ok(BuiltRequest {
            url: format!("{base}/chat/completions"),
            headers: json_headers(&[("Authorization", bearer())]),
            body: openai::openai_compatible_body(&messages, config, stream),
            zip: false,
        }),
        "local" => {
            if config.model().trim().is_empty() {
                return Err(LlmError::new(t!("errors.noModelSelected")).with_retryable(Some(false)));
            }
            let key = str_of(config.get("apiKey")).trim();
            let auth = (!key.is_empty()).then(|| ("Authorization", format!("Bearer {key}")));
            let extra: Vec<(&str, String)> = auth.into_iter().collect();
            Ok(BuiltRequest {
                url: format!("{base}/chat/completions"),
                headers: json_headers(&extra),
                body: openai::openai_compatible_body(&messages, config, stream),
                zip: false,
            })
        }
        "claude" => Ok(BuiltRequest {
            url: format!("{base}/messages"),
            headers: json_headers(&[("x-api-key", config.api_key()), ("anthropic-version", ANTHROPIC_VERSION.to_owned())]),
            body: claude::claude_body(&messages, config, stream),
            zip: false,
        }),
        "gemini" => {
            let method = if stream { "streamGenerateContent?alt=sse" } else { "generateContent" };
            let raw_model = display(config.get("model"));
            let model_id = raw_model.strip_prefix("models/").unwrap_or(&raw_model);
            Ok(BuiltRequest {
                url: format!("{base}/models/{model_id}:{method}"),
                // Key goes in a header, not the query string: URLs leak into logs
                headers: json_headers(&[("x-goog-api-key", config.api_key())]),
                body: gemini::gemini_body(&messages, config),
                zip: false,
            })
        }
        "novelai" => Ok(BuiltRequest {
            url: format!("{base}/ai/generate-image"),
            headers: json_headers(&[("Authorization", bearer())]),
            body: novelai::novelai_body(&messages, config)?,
            zip: true,
        }),
        _ => Err(LlmError::new(t!("errors.unknownProvider", provider = display(config.get("provider"))))),
    }
}
