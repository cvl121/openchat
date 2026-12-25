//! The body of a request to Anthropic's Messages API.
//!
//! The API differs from Chat Completions in three ways that shape this file: the system prompt
//! is a top-level field and no message may have the system role; the turns have to alternate,
//! beginning with a user turn; and a prompt is cached only up to a breakpoint the request marks
//! (`cache_control`).

use super::message::{has_role, image_data, pdf_data, pdf_files, split_leading_system};
use super::{cache_breakpoint, is_text_block, put};
use crate::config::Config;
use crate::js_compat::{display, has_length, number_value, to_number};
use crate::rules::{claude_rejects_sampling, claude_supports_effort};
use openchat_core::js_compat::{present, truthy};
use serde_json::{Map, Value, json};

/// One turn of a Claude conversation while it is put together.
struct ClaudeTurn {
    role: Option<Value>,
    content: Vec<Value>,
}

/// One of the page's messages as content blocks: its PDFs, its images, then its text. Empty for
/// a message that has none of the three. Direct Anthropic Messages API rejects `image` and
/// `document` blocks on `assistant` turns, so prior generated images/files on assistant replies
/// are omitted (or replaced by a short placeholder when the reply had no text).
fn claude_blocks(message: &Value, config: &Config) -> Vec<Value> {
    let mut blocks = Vec::new();
    let is_assistant = has_role(message, "assistant");
    let files = pdf_files(message, config);
    let images = image_data(message);
    if !is_assistant {
        for file in &files {
            let source = json!({ "type": "base64", "media_type": "application/pdf", "data": pdf_data(file) });
            blocks.push(json!({ "type": "document", "source": source }));
        }
        for (mime, data) in &images {
            blocks.push(json!({ "type": "image", "source": { "type": "base64", "media_type": mime, "data": data } }));
        }
    }
    if truthy(message.get("content")) {
        blocks.push(json!({ "type": "text", "text": message["content"] }));
    } else if is_assistant && (!images.is_empty() || !files.is_empty()) {
        blocks.push(json!({ "type": "text", "text": "[Generated image]" }));
    }
    blocks
}

/// The turns of the conversation: `rest` (everything after the system prompt) with a system
/// message sent as a user turn, neighbouring turns of one role merged, a user turn in front
/// where the first is not one, and the cache breakpoint of an ongoing conversation set.
fn claude_turns(rest: &[Value], config: &Config) -> Vec<ClaudeTurn> {
    let mut turns: Vec<ClaudeTurn> = Vec::new();
    // A volatile message (passages looked up for this turn only, see
    // src/renderer/js/promptBuilder.js) will not be there next turn. The
    // block ahead of it is the last one the next request repeats, so the
    // cache breakpoint goes there, and the volatile text stays a block of
    // its own.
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
    turns
}

/// Puts the sampling parameters `model` takes into `body`: `top_p` or `temperature`, never
/// both, and `top_k`. A model that rejects sampling parameters gets none.
fn claude_sampling(body: &mut Map<String, Value>, config: &Config, model: &str) {
    if !claude_rejects_sampling(model) {
        // Anthropic rejects requests that set both temperature and top_p:
        // a preset that lowers top_p is asking for nucleus sampling, so send
        // only that; otherwise send temperature alone.
        let top_p = config.param("top_p");
        if present(top_p).is_some() && to_number(top_p) < 1.0 {
            put(body, "top_p", top_p);
        } else {
            // The API takes a temperature in [0, 1]: keep the page's own number
            // where it is within the limit, clamp where it is outside, and omit
            // the field when the page sent no number (older Claude rejects null).
            let temperature = config.param("temperature");
            if present(temperature).is_some() {
                let capped = match temperature {
                    Some(Value::Number(n)) if n.as_f64().is_some_and(|n| (0.0..=1.0).contains(&n)) => Some(Value::Number(n.clone())),
                    other => Some(to_number(other)).filter(|n| !n.is_nan()).map(|n| number_value(n.clamp(0.0, 1.0))),
                };
                if let Some(capped) = capped {
                    body.insert("temperature".to_owned(), capped);
                }
            }
        }
        if to_number(config.param("top_k")) > 0.0 {
            put(body, "top_k", config.param("top_k"));
        }
    }
}

/// Anthropic: the leading system run goes in the top-level field; the rest ride inline as user
/// turns (the Messages API allows no system role in messages). `stream` is the body's own
/// `stream` field. The fields go out in the order they are inserted below.
pub(super) fn claude_body(messages: &[Value], config: &Config, stream: bool) -> Value {
    let (system, rest) = split_leading_system(messages);
    let turns = claude_turns(rest, config);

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
    claude_sampling(&mut body, config, &model);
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
    match config.param("stop_sequences") {
        Some(Value::String(stop)) if !stop.is_empty() => {
            body.insert("stop_sequences".to_owned(), json!([stop]));
        }
        other if has_length(other) => {
            put(&mut body, "stop_sequences", other);
        }
        _ => {}
    }
    Value::Object(body)
}
