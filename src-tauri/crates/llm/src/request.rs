//! Request building for every provider.
//!
//! Messages may carry attached images as `images: [dataURL, ...]` alongside
//! the plain-text `content`; each builder maps them to its provider's
//! multimodal content-part format.
//!
//! The bodies are built as JSON values, not from typed structs: what the page
//! sent (a number, a missing field) goes out as it came, in the order the
//! JavaScript put the fields in, and a field the page left out is left out.

use crate::error::LlmError;
use crate::js::{display, has_length, number_value, present, str_of, to_number, truthy};
use crate::novelai::novelai_body;
use crate::rules::{accepts_prefill, claude_rejects_sampling, claude_supports_effort, openrouter_claude_rejects_sampling, regex};
use openchat_core::dataurl::parse_data_url;
use openchat_core::shared::{Provider, provider};
use openchat_core::{APP_NAME, t};
use regex::Regex;
use serde_json::{Map, Value, json};
use std::borrow::Cow;
use std::sync::LazyLock;

/// The page's `config`, read the way the JavaScript reads it: any field may
/// be missing, and one of the wrong type counts as missing.
#[derive(Clone, Copy)]
pub(crate) struct Config<'a> {
    raw: &'a Value,
}

impl<'a> Config<'a> {
    pub fn new(raw: &'a Value) -> Self {
        Self { raw }
    }

    pub fn get(&self, key: &str) -> Option<&'a Value> {
        self.raw.get(key)
    }

    pub fn provider(&self) -> &'a str {
        str_of(self.get("provider"))
    }

    pub fn provider_row(&self) -> Option<&'static Provider> {
        provider(self.provider())
    }

    /// The provider's name for a message: its label, or the id where the table has none.
    pub fn label(&self) -> String {
        self.provider_row().map_or_else(|| display(self.get("provider")), |row| row.label.clone())
    }

    pub fn image_only(&self) -> bool {
        self.provider_row().is_some_and(|row| row.image_only)
    }

    /// The model id as text ("" where there is none), for the rules that read it.
    pub fn model(&self) -> Cow<'a, str> {
        match present(self.get("model")) {
            None => Cow::Borrowed(""),
            Some(Value::String(id)) => Cow::Borrowed(id),
            other => Cow::Owned(display(other)),
        }
    }

    /// `config.params.<key>`.
    pub fn param(&self, key: &str) -> Option<&'a Value> {
        self.get("params")?.get(key)
    }

    pub fn api_key(&self) -> String {
        display(self.get("apiKey"))
    }

    /// The endpoint the user set, or the provider's own, without a trailing slash.
    pub fn base_url(&self) -> String {
        let custom = str_of(self.get("baseURL"));
        let base = if custom.is_empty() { self.provider_row().map_or("", |row| row.base_url.as_str()) } else { custom };
        base.trim_end_matches('/').to_owned()
    }
}

/// One request, ready to be sent.
pub(crate) struct BuiltRequest {
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Value,
    /// The answer is a zip of PNGs, never SSE or JSON.
    pub zip: bool,
}

/// Puts `value` under `key` unless it is missing: `JSON.stringify` drops a
/// field that is undefined, and keeps one that is null.
fn put(object: &mut Map<String, Value>, key: &str, value: Option<&Value>) {
    if let Some(value) = value {
        object.insert(key.to_owned(), value.clone());
    }
}

fn cache_breakpoint() -> Value {
    json!({ "type": "ephemeral" })
}

fn is_text_block(block: Option<&Value>) -> bool {
    block.and_then(|b| b.get("type")).and_then(Value::as_str) == Some("text")
}

fn has_role(message: &Value, role: &str) -> bool {
    message.get("role").and_then(Value::as_str) == Some(role)
}

/// Split off the leading run of system messages (joined as one system prompt)
/// from the rest. Claude and Gemini take one top-level system field; later
/// system-role entries (summary, triggered lore, author's note, reminder,
/// post-history) are positional (hoisting them would defeat their placement),
/// so they stay in `rest` for the adapter to send inline as user turns.
fn split_leading_system(messages: &[Value]) -> (String, &[Value]) {
    // Stop at volatile system blocks (e.g. turn-1 recalled passages): hoisting
    // them into the top-level system prompt busts prompt caching and elevates
    // retrieved reference excerpts into system instructions.
    let leading = messages.iter().take_while(|m| has_role(m, "system") && !truthy(m.get("volatile"))).count();
    let system = messages[..leading].iter().map(|m| crate::js::text_or_empty(m.get("content"))).collect::<Vec<_>>().join("\n\n");
    (system, &messages[leading..])
}

/// Attached PDFs of a message (`{name, dataURL}`), for providers that read them.
fn pdf_files<'m>(message: &'m Value, config: &Config) -> Vec<&'m Value> {
    if !config.provider_row().is_some_and(|row| row.pdf_input) {
        return Vec::new();
    }
    let files = message.get("files").and_then(Value::as_array).map_or(&[][..], Vec::as_slice);
    files.iter().filter(|file| parse_data_url(str_of(file.get("dataURL"))).is_some()).collect()
}

fn images(message: &Value) -> &[Value] {
    message.get("images").and_then(Value::as_array).map_or(&[][..], Vec::as_slice)
}

/// The images of a message that are base64 data URLs, as (MIME type, base64).
fn image_data(message: &Value) -> impl Iterator<Item = (&str, &str)> {
    images(message).iter().filter_map(|url| parse_data_url(str_of(Some(url))))
}

/// The base64 of an attached PDF.
fn pdf_data(file: &Value) -> &str {
    parse_data_url(str_of(file.get("dataURL"))).map_or("", |(_, data)| data)
}

/// A message's `content` for the Chat Completions format: the text as it is,
/// or a list of parts once there is an image or a file. `None` where the
/// message has no content at all.
fn openai_content(message: &Value, config: &Config) -> Option<Value> {
    let files = pdf_files(message, config);
    let images = images(message);
    if images.is_empty() && files.is_empty() {
        return message.get("content").cloned();
    }
    let mut parts = Vec::new();
    if truthy(message.get("content")) {
        parts.push(json!({ "type": "text", "text": message["content"] }));
    }
    // The Chat Completions file part (OpenAI and OpenRouter): PDFs only
    for file in files {
        let name = file.get("name").filter(|name| truthy(Some(name))).cloned().unwrap_or_else(|| json!("document.pdf"));
        parts.push(json!({ "type": "file", "file": { "filename": name, "file_data": file["dataURL"] } }));
    }
    for url in images {
        parts.push(json!({ "type": "image_url", "image_url": { "url": url } }));
    }
    Some(Value::Array(parts))
}

// What a model that cannot be prefilled is asked instead (see accepts_prefill)
const CONTINUE_INSTRUCTION: &str = "Continue your previous message from exactly where it stops. Write only what comes next: start with the very next \
characters (with a leading space or line break if one is needed), repeat nothing, and add no introduction.";

fn with_continuation<'m>(messages: &'m [Value], config: &Config) -> Cow<'m, [Value]> {
    if !messages.last().is_some_and(|last| has_role(last, "assistant")) || accepts_prefill(config.raw) {
        return Cow::Borrowed(messages);
    }
    let mut all = messages.to_vec();
    all.push(json!({ "role": "user", "content": CONTINUE_INSTRUCTION }));
    Cow::Owned(all)
}

static OPENAI_REASONING_MODEL: LazyLock<Regex> = LazyLock::new(|| regex(r"^(o[0-9]|gpt-5)"));
static OPENROUTER_ANTHROPIC_MODEL: LazyLock<Regex> = LazyLock::new(|| regex(r"^~?anthropic/"));

/// Anthropic models through OpenRouter only cache the prompt prefix at an
/// explicit breakpoint, which OpenRouter passes through; other vendors cache
/// prefixes implicitly.
fn mark_openrouter_cache(sent: &mut [Value], messages: &[Value]) {
    // The leading system message is the stable block by construction (see
    // promptBuilder.js), so mark its end.
    if let Some(first) = sent.first_mut()
        && has_role(first, "system")
        && let Some(content) = first.get_mut("content").filter(|content| content.is_string())
    {
        *content = json!([{ "type": "text", "text": content.take(), "cache_control": cache_breakpoint() }]);
    }
    // A second breakpoint at the end of an ongoing conversation: the next
    // turn then reads everything up to here at the cached rate instead of
    // paying for the whole history again. Not on a first turn or a
    // one-shot request (title, summary), where a cache write is a
    // surcharge nothing will ever read back. A block marked volatile
    // (passages looked up for this turn only, see promptBuilder.js) will
    // not be there next turn: the breakpoint goes on the message ahead of
    // it, the last one the next request repeats.
    let last = match messages.iter().position(|m| truthy(m.get("volatile"))) {
        None => sent.len().checked_sub(1),
        Some(volatile_at) => volatile_at.checked_sub(1),
    };
    // Never the leading message again: it has its breakpoint
    let Some(last) = last.filter(|at| *at != 0 && *at < sent.len()) else { return };
    if !sent.iter().any(|m| has_role(m, "assistant")) {
        return;
    }
    match sent[last].get_mut("content") {
        Some(content) if content.as_str().is_some_and(|text| !text.is_empty()) => {
            *content = json!([{ "type": "text", "text": content.take(), "cache_control": cache_breakpoint() }]);
        }
        Some(Value::Array(parts)) => {
            if let Some(Value::Object(text)) = parts.iter_mut().rev().find(|part| is_text_block(Some(part))) {
                text.insert("cache_control".to_owned(), cache_breakpoint());
            }
        }
        _ => {}
    }
}

fn openai_compatible_body(messages: &[Value], config: &Config, stream: bool) -> Value {
    let provider = config.provider();
    let model = config.model();
    let openrouter = provider == "openrouter";
    // OpenAI reasoning models (o-series, gpt-5) take max_completion_tokens and
    // reject non-default sampling parameters. Aggregators (OpenRouter, NanoGPT)
    // translate the standard body themselves, so this only applies to the
    // direct OpenAI API.
    let reasoning = OPENAI_REASONING_MODEL.is_match(&model) && provider == "openai";
    // Claude 4.7 and later take no sampling parameters at all, and OpenRouter's
    // model list reports none as supported for them (or for its "-latest"
    // aliases, which point at current models). Leave them out rather than
    // count on the aggregator to drop them on the way through.
    let samplerless = openrouter && openrouter_claude_rejects_sampling(&model);

    let mut sent: Vec<Value> = messages
        .iter()
        .map(|m| {
            let mut out = Map::new();
            put(&mut out, "role", m.get("role"));
            put(&mut out, "content", openai_content(m, config).as_ref());
            Value::Object(out)
        })
        .collect();
    if openrouter && OPENROUTER_ANTHROPIC_MODEL.is_match(&model) {
        mark_openrouter_cache(&mut sent, messages);
    }

    let mut body = Map::new();
    put(&mut body, "model", config.get("model"));
    body.insert("messages".to_owned(), Value::Array(sent));
    if reasoning {
        put(&mut body, "max_completion_tokens", config.param("max_tokens"));
    } else {
        put(&mut body, "max_tokens", config.param("max_tokens"));
        if !samplerless {
            for key in ["temperature", "top_p", "frequency_penalty", "presence_penalty"] {
                put(&mut body, key, config.param(key));
            }
        }
    }
    body.insert("stream".to_owned(), Value::Bool(stream));
    // The aggregators pass provider-specific sampler params straight through
    if (openrouter || provider == "nanogpt") && !samplerless {
        for key in ["min_p", "top_k", "top_a"] {
            if to_number(config.param(key)) > 0.0 {
                put(&mut body, key, config.param(key));
            }
        }
        // Anything but the number 1 goes out, as `!== 1.0` has it
        let off = config.param("repetition_penalty").and_then(Value::as_f64) == Some(1.0);
        if !off {
            put(&mut body, "repetition_penalty", config.param("repetition_penalty"));
        }
    }
    if has_length(config.param("stop_sequences")) {
        put(&mut body, "stop", config.param("stop_sequences"));
    }
    if to_number(config.param("seed")) >= 0.0 {
        put(&mut body, "seed", config.param("seed"));
    }
    // Ask image-capable models for image output (OpenRouter modalities passthrough)
    if truthy(config.get("requestImages")) && openrouter {
        body.insert("modalities".to_owned(), json!(["image", "text"]));
    }
    if openrouter {
        // Exact token accounting rides on the final chunk (free; replaces the
        // chars/4 estimate in cost display)
        body.insert("usage".to_owned(), json!({ "include": true }));
        // PDFs go through OpenRouter's free text extractor. Left to its default,
        // a model without native file input is routed to a paid OCR engine.
        if messages.iter().any(|m| !pdf_files(m, config).is_empty()) {
            body.insert("plugins".to_owned(), json!([{ "id": "file-parser", "pdf": { "engine": "cloudflare-ai" } }]));
        }
    }
    // OpenAI streams omit usage unless asked (non-streaming always reports it)
    if provider == "openai" && stream {
        body.insert("stream_options".to_owned(), json!({ "include_usage": true }));
    }
    // Reasoning-model thinking control (OpenRouter normalizes `effort` per
    // vendor; 'none' disables thinking where the model allows it). 'auto'
    // sends nothing and leaves the model at its own default.
    let effort = config.param("reasoning_effort");
    if openrouter && truthy(effort) && effort.and_then(Value::as_str) != Some("auto") {
        body.insert("reasoning".to_owned(), json!({ "effort": effort }));
    }
    // The direct OpenAI API takes the three levels every reasoning model
    // accepts. 'none' is left out: the o-series rejects it.
    if reasoning && !model.contains("chat") && matches!(effort.and_then(Value::as_str), Some("low" | "medium" | "high")) {
        put(&mut body, "reasoning_effort", effort);
    }
    Value::Object(body)
}

/// One turn of a Claude conversation while it is put together.
struct ClaudeTurn {
    role: Option<Value>,
    content: Vec<Value>,
}

fn claude_blocks(message: &Value, config: &Config) -> Vec<Value> {
    let mut blocks = Vec::new();
    for file in pdf_files(message, config) {
        let source = json!({ "type": "base64", "media_type": "application/pdf", "data": pdf_data(file) });
        blocks.push(json!({ "type": "document", "source": source }));
    }
    for (mime, data) in image_data(message) {
        blocks.push(json!({ "type": "image", "source": { "type": "base64", "media_type": mime, "data": data } }));
    }
    if truthy(message.get("content")) {
        blocks.push(json!({ "type": "text", "text": message["content"] }));
    }
    blocks
}

/// Anthropic: the leading system run goes in the top-level field; the rest
/// ride inline as user turns (the Messages API allows no system role in
/// messages).
fn claude_body(messages: &[Value], config: &Config, stream: bool) -> Value {
    let (system, rest) = split_leading_system(messages);
    let mut turns: Vec<ClaudeTurn> = Vec::new();
    // A volatile message (passages looked up for this turn only, see
    // promptBuilder.js) will not be there next turn. The block ahead of it
    // is the last one the next request repeats, so the cache breakpoint
    // goes there, and the volatile text stays a block of its own.
    let mut volatile = false;
    // Where that block is: (turn, block). Blocks are only ever added after it.
    let mut stable_end: Option<(usize, usize)> = None;
    for message in rest {
        let role = if has_role(message, "system") { Some(json!("user")) } else { message.get("role").cloned() };
        let mut blocks = claude_blocks(message, config);
        if blocks.is_empty() {
            continue;
        }
        let message_is_volatile = truthy(message.get("volatile"));
        if message_is_volatile && !volatile {
            volatile = true;
            stable_end = turns.len().checked_sub(1).map(|turn| (turn, turns[turn].content.len() - 1));
        }
        match turns.last_mut() {
            Some(last) if last.role == role => {
                // Merge same-role turns; adjacent text blocks collapse into one
                if !message_is_volatile && is_text_block(last.content.last()) && is_text_block(blocks.first()) {
                    let first = blocks.remove(0);
                    let last_block = last.content.last_mut().expect("a turn always has a block");
                    let joined = format!("{}\n\n{}", display(last_block.get("text")), display(first.get("text")));
                    last_block["text"] = Value::String(joined);
                }
                last.content.extend(blocks);
            }
            _ => turns.push(ClaudeTurn { role, content: blocks }),
        }
    }
    if turns.first().is_none_or(|first| first.role != Some(json!("user"))) {
        turns.insert(
            0,
            ClaudeTurn { role: Some(json!("user")), content: vec![json!({ "type": "text", "text": "[Begin the conversation]" })] },
        );
        stable_end = stable_end.map(|(turn, block)| (turn + 1, block));
    }
    // The conversation so far, once there is one: a breakpoint on the
    // last block lets the next turn read everything before it from the
    // cache. A first turn or a one-shot request (title, summary) gets
    // none: writing a cache nobody reads back only costs the surcharge.
    if turns.iter().any(|turn| turn.role == Some(json!("assistant"))) {
        let end = if volatile { stable_end } else { turns.len().checked_sub(1).map(|turn| (turn, turns[turn].content.len() - 1)) };
        if let Some((turn, block)) = end
            && let Some(Value::Object(block)) = turns[turn].content.get_mut(block)
        {
            block.insert("cache_control".to_owned(), cache_breakpoint());
        }
    }

    let mut body = Map::new();
    put(&mut body, "model", config.get("model"));
    put(&mut body, "max_tokens", config.param("max_tokens"));
    let sent = turns.into_iter().map(|turn| {
        let mut out = Map::new();
        put(&mut out, "role", turn.role.as_ref());
        out.insert("content".to_owned(), Value::Array(turn.content));
        Value::Object(out)
    });
    body.insert("messages".to_owned(), Value::Array(sent.collect()));
    body.insert("stream".to_owned(), Value::Bool(stream));
    let model = config.model();
    if !claude_rejects_sampling(&model) {
        // Anthropic rejects requests that set both temperature and top_p:
        // a preset that lowers top_p is asking for nucleus sampling, so send
        // only that; otherwise send temperature alone.
        let top_p = config.param("top_p");
        if present(top_p).is_some() && to_number(top_p) < 1.0 {
            put(&mut body, "top_p", top_p);
        } else {
            // Math.min(temperature, 1): the page's own number where it is
            // within the limit, and null where there is none (NaN in JSON)
            let temperature = config.param("temperature");
            let capped = match temperature {
                Some(Value::Number(n)) if n.as_f64().is_some_and(|n| n <= 1.0) => Value::Number(n.clone()),
                // f64::min would turn NaN into the 1
                other => Some(to_number(other)).filter(|n| !n.is_nan()).map_or(Value::Null, |n| number_value(n.min(1.0))),
            };
            body.insert("temperature".to_owned(), capped);
        }
        if to_number(config.param("top_k")) > 0.0 {
            put(&mut body, "top_k", config.param("top_k"));
        }
    }
    // Thinking depth. Claude has no "off" that every model accepts (Opus
    // 5.5 answers a disabled thinking block with a 400), so 'none' asks
    // for the lowest effort instead.
    let effort = config.param("reasoning_effort");
    if truthy(effort) && effort.and_then(Value::as_str) != Some("auto") && claude_supports_effort(&model) {
        let effort = if effort.and_then(Value::as_str) == Some("none") { Some(json!("low")) } else { effort.cloned() };
        body.insert("output_config".to_owned(), json!({ "effort": effort }));
    }
    // Cache the stable prefix: below the model's minimum cacheable length
    // the marker is a no-op, above it every following turn reads the
    // system prompt at the cached-token rate.
    if !system.is_empty() {
        body.insert("system".to_owned(), json!([{ "type": "text", "text": system, "cache_control": cache_breakpoint() }]));
    }
    if has_length(config.param("stop_sequences")) {
        put(&mut body, "stop_sequences", config.param("stop_sequences"));
    }
    Value::Object(body)
}

/// Gemini. Same leading-run split as Claude: positional system entries stay in
/// place as user turns, and the stable systemInstruction + prefix earns
/// Gemini's implicit prompt caching.
fn gemini_body(messages: &[Value], config: &Config) -> Value {
    let (system, rest) = split_leading_system(messages);
    let mut contents = Vec::new();
    for message in rest {
        let mut parts = Vec::new();
        if truthy(message.get("content")) {
            parts.push(json!({ "text": message["content"] }));
        }
        for (mime, data) in image_data(message) {
            parts.push(json!({ "inline_data": { "mime_type": mime, "data": data } }));
        }
        for file in pdf_files(message, config) {
            parts.push(json!({ "inline_data": { "mime_type": "application/pdf", "data": pdf_data(file) } }));
        }
        if !parts.is_empty() {
            let role = if has_role(message, "assistant") { "model" } else { "user" };
            contents.push(json!({ "role": role, "parts": parts }));
        }
    }
    if contents.is_empty() {
        contents.push(json!({ "role": "user", "parts": [{ "text": "[Begin]" }] }));
    }
    let mut generation = Map::new();
    put(&mut generation, "maxOutputTokens", config.param("max_tokens"));
    put(&mut generation, "temperature", config.param("temperature"));
    put(&mut generation, "topP", config.param("top_p"));
    if to_number(config.param("top_k")) > 0.0 {
        put(&mut generation, "topK", config.param("top_k"));
    }
    match config.param("stop_sequences") {
        // Gemini takes five at most
        Some(Value::Array(stops)) if !stops.is_empty() => {
            generation.insert("stopSequences".to_owned(), Value::Array(stops.iter().take(5).cloned().collect()));
        }
        // One sequence given as bare text: the JavaScript cut it at five
        // UTF-16 units, this cuts at five characters
        Some(Value::String(stop)) if !stop.is_empty() => {
            generation.insert("stopSequences".to_owned(), Value::String(stop.chars().take(5).collect()));
        }
        _ => {}
    }
    if truthy(config.get("requestImages")) {
        generation.insert("responseModalities".to_owned(), json!(["TEXT", "IMAGE"]));
    }
    let mut body = Map::new();
    body.insert("contents".to_owned(), Value::Array(contents));
    body.insert("generationConfig".to_owned(), Value::Object(generation));
    if !system.is_empty() {
        body.insert("systemInstruction".to_owned(), json!({ "parts": [{ "text": system }] }));
    }
    Value::Object(body)
}

fn json_headers(extra: &[(&str, String)]) -> Vec<(String, String)> {
    let mut headers = vec![("Content-Type".to_owned(), "application/json".to_owned())];
    headers.extend(extra.iter().map(|(name, value)| ((*name).to_owned(), value.clone())));
    headers
}

pub(crate) fn build_request(messages: &[Value], config: &Config, stream: bool) -> Result<BuiltRequest, LlmError> {
    let base = config.base_url();
    let messages = if config.image_only() { Cow::Borrowed(messages) } else { with_continuation(messages, config) };
    let bearer = || format!("Bearer {}", config.api_key());

    match config.provider() {
        "openrouter" => Ok(BuiltRequest {
            url: format!("{base}/chat/completions"),
            headers: json_headers(&[("Authorization", bearer()), ("X-Title", APP_NAME.to_owned())]),
            body: openai_compatible_body(&messages, config, stream),
            zip: false,
        }),
        "openai" | "nanogpt" => Ok(BuiltRequest {
            url: format!("{base}/chat/completions"),
            headers: json_headers(&[("Authorization", bearer())]),
            body: openai_compatible_body(&messages, config, stream),
            zip: false,
        }),
        "claude" => Ok(BuiltRequest {
            url: format!("{base}/messages"),
            headers: json_headers(&[("x-api-key", config.api_key()), ("anthropic-version", "2023-06-01".to_owned())]),
            body: claude_body(&messages, config, stream),
            zip: false,
        }),
        "gemini" => {
            let method = if stream { "streamGenerateContent?alt=sse" } else { "generateContent" };
            Ok(BuiltRequest {
                url: format!("{base}/models/{}:{method}", display(config.get("model"))),
                // Key goes in a header, not the query string: URLs leak into logs
                headers: json_headers(&[("x-goog-api-key", config.api_key())]),
                body: gemini_body(&messages, config),
                zip: false,
            })
        }
        "novelai" => Ok(BuiltRequest {
            url: format!("{base}/ai/generate-image"),
            headers: json_headers(&[("Authorization", bearer())]),
            body: novelai_body(&messages, config)?,
            zip: true,
        }),
        _ => Err(LlmError::new(t!("errors.unknownProvider", provider = display(config.get("provider"))))),
    }
}
