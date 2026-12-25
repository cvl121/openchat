//! The body of a Chat Completions request: the format OpenRouter, NanoGPT and OpenAI share.
//!
//! The three differ in what they take beyond the common fields, and those differences are
//! decided here by provider id: the aggregators (OpenRouter, NanoGPT) pass extra samplers on to
//! the model, OpenRouter takes a reasoning effort, image output, exact usage and cache
//! breakpoints for Anthropic's models, and the direct OpenAI API has its own fields for
//! reasoning models.

use super::message::{has_role, images, pdf_files};
use super::{cache_breakpoint, is_text_block, put};
use crate::config::Config;
use crate::js_compat::{has_length, to_number};
use crate::rules::{is_openai_reasoning_model, is_openrouter_anthropic, openrouter_claude_rejects_sampling};
use openchat_core::js_compat::truthy;
use serde_json::{Map, Value, json};

/// A message's `content` for the Chat Completions format: the text as it is, or a list of parts
/// once there is an image or a file. `None` where the message has no content at all.
/// Direct OpenAI and NanoGPT reject `image_url`/`file` parts on `assistant` turns; OpenRouter
/// accepts them for multimodal image-editing continuity.
fn openai_content(message: &Value, config: &Config) -> Option<Value> {
    let files = pdf_files(message, config);
    let images = images(message);
    if images.is_empty() && files.is_empty() {
        return message.get("content").cloned();
    }
    if has_role(message, "assistant") && config.provider() != "openrouter" {
        if truthy(message.get("content")) {
            return message.get("content").cloned();
        }
        return Some(json!("[Generated image]"));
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

/// Anthropic models through OpenRouter only cache the prompt prefix at an explicit breakpoint,
/// which OpenRouter passes through; other vendors cache prefixes implicitly.
///
/// `sent` is the list as it goes out, `messages` the page's list it was made from (same length,
/// same order), which still has the `volatile` marks.
fn mark_openrouter_cache(sent: &mut [Value], messages: &[Value]) {
    // The leading system message is the stable block by construction (see
    // src/renderer/js/promptBuilder.js), so mark its end.
    if let Some(first) = sent.first_mut()
        && has_role(first, "system")
        && let Some(content) = first.get_mut("content").filter(|content| content.as_str().is_some_and(|text| !text.is_empty()))
    {
        *content = json!([{ "type": "text", "text": content.take(), "cache_control": cache_breakpoint() }]);
    }
    // A second breakpoint at the end of an ongoing conversation: the next
    // turn then reads everything up to here at the cached rate instead of
    // paying for the whole history again. Not on a first turn or a
    // one-shot request (title, summary), where a cache write is a
    // surcharge nothing will ever read back. A block marked volatile
    // (passages looked up for this turn only, see
    // src/renderer/js/promptBuilder.js) will not be there next turn: the
    // breakpoint goes on the message ahead of it, the last one the next
    // request repeats.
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

/// The `messages` of the body: each of the page's messages as `{role, content}`, with the cache
/// breakpoints where the model needs them marked. Nothing else of a message goes out (the
/// `volatile` mark is the page's own).
fn openai_messages(messages: &[Value], config: &Config, mark_cache: bool) -> Vec<Value> {
    let mut sent: Vec<Value> = messages
        .iter()
        .map(|m| {
            let mut out = Map::new();
            put(&mut out, "role", m.get("role"));
            put(&mut out, "content", openai_content(m, config).as_ref());
            Value::Object(out)
        })
        .collect();
    if mark_cache {
        mark_openrouter_cache(&mut sent, messages);
    }
    sent
}

/// The body for OpenRouter, NanoGPT or OpenAI (`config.provider`). `stream` is the body's own
/// `stream` field. The fields go out in the order they are inserted below.
pub(super) fn openai_compatible_body(messages: &[Value], config: &Config, stream: bool) -> Value {
    let provider = config.provider();
    let model = config.model();
    let openrouter = provider == "openrouter";
    // OpenAI reasoning models (o-series, gpt-5) take max_completion_tokens and
    // reject non-default sampling parameters. Aggregators (OpenRouter, NanoGPT)
    // translate the standard body themselves, so this only applies to the
    // direct OpenAI API.
    let reasoning = is_openai_reasoning_model(&model) && provider == "openai";
    // Claude 4.7 and later take no sampling parameters at all, and OpenRouter's
    // model list reports none as supported for them (or for its "-latest"
    // aliases, which point at current models). Leave them out rather than
    // count on the aggregator to drop them on the way through.
    let samplerless = openrouter && openrouter_claude_rejects_sampling(&model);

    let sent = openai_messages(messages, config, openrouter && is_openrouter_anthropic(&model));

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
    // The aggregators and self-hosted servers pass extra sampler params straight through
    if (openrouter || provider == "nanogpt" || provider == "local") && !samplerless {
        for key in ["min_p", "top_k", "top_a"] {
            if to_number(config.param(key)) > 0.0 {
                put(&mut body, key, config.param(key));
            }
        }
        // A repetition penalty of exactly the number 1 changes nothing and is left out;
        // anything else the page sent goes out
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
