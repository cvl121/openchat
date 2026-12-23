//! The body of a request to Google's Gemini API (`generateContent`, and
//! `streamGenerateContent`, which takes the same body: streaming is chosen by the URL).

use super::message::{has_role, image_data, pdf_data, pdf_files, split_leading_system};
use super::put;
use crate::config::Config;
use crate::js_compat::to_number;
use openchat_core::js_compat::truthy;
use serde_json::{Map, Value, json};

/// Gemini. Same leading-run split as Claude: positional system entries stay in place as user
/// turns, and the stable systemInstruction + prefix earns Gemini's implicit prompt caching.
/// The fields go out in the order they are inserted below.
pub(super) fn gemini_body(messages: &[Value], config: &Config) -> Value {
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
        // One sequence given as bare text is cut at five characters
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
