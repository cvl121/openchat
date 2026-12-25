//! The body of a request to Google's Gemini API (`generateContent`, and
//! `streamGenerateContent`, which takes the same body: streaming is chosen by the URL).

use super::message::{has_role, image_data, pdf_data, pdf_files, split_leading_system};
use super::put;
use crate::config::Config;
use crate::js_compat::to_number;
use openchat_core::js_compat::truthy;
use serde_json::{Map, Value, json};

/// Gemini. Same leading-run split as Claude: positional system entries stay in place as user
/// turns (merged with neighbouring same-role turns so `contents` strictly alternates starting
/// with `user`), and the stable `systemInstruction` + prefix earns Gemini's implicit prompt
/// caching. Unsigned `inline_data` images/PDFs on `assistant` (`model`) turns are omitted so
/// Gemini 3 does not reject them for missing `thoughtSignature`s.
pub(super) fn gemini_body(messages: &[Value], config: &Config) -> Value {
    let (system, rest) = split_leading_system(messages);
    let mut contents: Vec<Value> = Vec::new();
    for message in rest {
        let is_assistant = has_role(message, "assistant");
        let images = image_data(message);
        let files = pdf_files(message, config);
        let mut parts = Vec::new();
        if truthy(message.get("content")) {
            parts.push(json!({ "text": message["content"] }));
        }
        if !is_assistant {
            for (mime, data) in &images {
                parts.push(json!({ "inline_data": { "mime_type": mime, "data": data } }));
            }
            for file in &files {
                parts.push(json!({ "inline_data": { "mime_type": "application/pdf", "data": pdf_data(file) } }));
            }
        } else if parts.is_empty() && (!images.is_empty() || !files.is_empty()) {
            parts.push(json!({ "text": "[Generated image]" }));
        }
        if !parts.is_empty() {
            let role = if is_assistant { "model" } else { "user" };
            match contents.last_mut() {
                Some(last) if last.get("role").and_then(Value::as_str) == Some(role) => {
                    if let Some(existing) = last.get_mut("parts").and_then(Value::as_array_mut) {
                        existing.extend(parts);
                    }
                }
                _ => contents.push(json!({ "role": role, "parts": parts })),
            }
        }
    }
    if contents.first().and_then(|first| first.get("role")).and_then(Value::as_str) != Some("user") {
        contents.insert(0, json!({ "role": "user", "parts": [{ "text": "[Begin]" }] }));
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
        Some(Value::String(stop)) if !stop.is_empty() => {
            generation.insert("stopSequences".to_owned(), json!([stop]));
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
