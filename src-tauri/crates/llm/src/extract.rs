//! What a provider's payload holds, per wire format: the text, the
//! reasoning, the images, why the model stopped, what it cost. The same
//! functions read one streamed event and a complete response where the two
//! are shaped alike.

use crate::js::{display, number_value, present, str_of, text_or_empty, to_number, truthy};
use serde_json::{Map, Value};

/// The three formats the providers speak. Everything that is not Claude or
/// Gemini shares the OpenAI-compatible chat/completions one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Wire {
    Claude,
    Gemini,
    OpenAi,
}

impl Wire {
    pub fn of(provider: &str) -> Self {
        match provider {
            "claude" => Wire::Claude,
            "gemini" => Wire::Gemini,
            _ => Wire::OpenAi,
        }
    }
}

/// Text that is there and not empty.
fn some_text(value: Option<&Value>) -> Option<String> {
    truthy(value).then(|| text_or_empty(value))
}

fn gemini_parts(json: &Value) -> Option<&Vec<Value>> {
    json.get("candidates")?.get(0)?.get("content")?.get("parts")?.as_array()
}

/// The text of Gemini's parts that are thoughts, or of those that are not.
/// Multi-part chunks happen in image-output mode (text after an image part).
/// Thought summaries (`thought: true`) are reasoning, not content.
fn gemini_text(json: &Value, thoughts: bool) -> Option<String> {
    let parts = gemini_parts(json)?;
    let wanted = parts.iter().filter(|part| truthy(part.get("thought")) == thoughts);
    Some(wanted.map(|part| text_or_empty(part.get("text"))).collect())
}

/// OpenRouter: legacy `reasoning` string, or structured `reasoning_details`
/// entries carrying text/summary. `holder` is a delta or a whole message.
fn openai_reasoning(holder: Option<&Value>) -> Option<String> {
    let holder = holder.filter(|holder| truthy(Some(holder)))?;
    if let Some(Value::String(reasoning)) = holder.get("reasoning")
        && !reasoning.is_empty()
    {
        return Some(reasoning.clone());
    }
    let details = holder.get("reasoning_details")?.as_array()?;
    let text: String = details.iter().map(|detail| text_or_empty(present(detail.get("text")).or_else(|| detail.get("summary")))).collect();
    (!text.is_empty()).then_some(text)
}

fn first_choice(json: &Value) -> Option<&Value> {
    json.get("choices")?.get(0)
}

/// The reply text in one streamed payload.
pub(crate) fn chunk(wire: Wire, json: &Value) -> Option<String> {
    match wire {
        Wire::Claude => {
            if str_of(json.get("type")) != "content_block_delta" {
                return None;
            }
            some_text(json.get("delta")?.get("text"))
        }
        Wire::Gemini => gemini_text(json, false).filter(|text| !text.is_empty()),
        Wire::OpenAi => some_text(first_choice(json)?.get("delta")?.get("content")),
    }
}

/// Reasoning/thinking text in a streamed payload. Reasoning models (GLM,
/// DeepSeek R1, o-series via some providers) stream their thinking BEFORE any
/// content: dropping it makes the app look hung for minutes while tokens are
/// billed invisibly, and keeps the idle stall-guard from ever firing.
pub(crate) fn reasoning_chunk(wire: Wire, json: &Value) -> Option<String> {
    match wire {
        Wire::Claude => {
            // Extended-thinking blocks stream as thinking_delta events
            let delta = json.get("delta")?;
            if str_of(json.get("type")) != "content_block_delta" || str_of(delta.get("type")) != "thinking_delta" {
                return None;
            }
            some_text(delta.get("thinking"))
        }
        Wire::Gemini => gemini_text(json, true).filter(|text| !text.is_empty()),
        Wire::OpenAi => openai_reasoning(first_choice(json)?.get("delta")),
    }
}

/// The reply text of a complete (non-streaming) payload.
pub(crate) fn complete(wire: Wire, json: &Value) -> String {
    match wire {
        Wire::Claude => {
            let blocks = json.get("content").and_then(Value::as_array).map_or(&[][..], Vec::as_slice);
            blocks.iter().map(|block| text_or_empty(block.get("text"))).collect()
        }
        Wire::Gemini => gemini_text(json, false).unwrap_or_default(),
        Wire::OpenAi => text_or_empty(first_choice(json).and_then(|choice| choice.get("message")?.get("content"))),
    }
}

/// Reasoning text in a complete (non-streaming) payload, or `None`.
pub(crate) fn reasoning_complete(wire: Wire, json: &Value) -> Option<String> {
    match wire {
        Wire::Claude => {
            let blocks = json.get("content")?.as_array()?;
            let thinking = blocks.iter().filter(|block| str_of(block.get("type")) == "thinking");
            let text: String = thinking.map(|block| text_or_empty(block.get("thinking"))).collect();
            (!text.is_empty()).then_some(text)
        }
        Wire::Gemini => gemini_text(json, true).filter(|text| !text.is_empty()),
        Wire::OpenAi => openai_reasoning(first_choice(json)?.get("message")),
    }
}

/// Why the model stopped, from a streamed or complete payload.
/// 'length' / 'max_tokens' / 'MAX_TOKENS' mean the response was truncated by
/// the max-tokens limit: callers surface that to the user.
pub(crate) fn finish_reason(wire: Wire, json: &Value) -> Option<&Value> {
    match wire {
        Wire::Claude => present(json.get("delta").and_then(|delta| delta.get("stop_reason"))).or_else(|| present(json.get("stop_reason"))),
        // A blocked prompt gets no candidate at all, only the reason
        Wire::Gemini => present(json.get("candidates").and_then(|all| all.get(0)?.get("finishReason")))
            .or_else(|| present(json.get("promptFeedback").and_then(|feedback| feedback.get("blockReason")))),
        Wire::OpenAi => present(first_choice(json).and_then(|choice| choice.get("finish_reason"))),
    }
}

/// `a + b + …` over values that may be missing (counted as 0).
fn sum(values: &[Option<&Value>]) -> Value {
    number_value(values.iter().map(|value| present(*value).map_or(0.0, |v| to_number(Some(v)))).sum())
}

/// `value ?? 0`.
fn or_zero(value: Option<&Value>) -> Value {
    present(value).cloned().unwrap_or_else(|| Value::from(0))
}

/// Token usage in a streamed or complete payload, normalized to
/// {inTokens?, outTokens?, cachedTokens?, cacheWriteTokens?, costUSD?}.
/// inTokens is the TOTAL prompt size on every provider; cachedTokens (reads)
/// and cacheWriteTokens are subsets billed at discounted/premium rates, and
/// costUSD is the provider's own exact charge when it reports one (OpenRouter).
/// Streamed payloads may report the fields across separate events (Claude) or
/// cumulatively per chunk (Gemini): callers merge, so a field that is not
/// reported is left out and never overwrites a merged value.
pub(crate) fn usage(wire: Wire, json: &Value) -> Option<Map<String, Value>> {
    let mut out = Map::new();
    match wire {
        Wire::Claude => {
            // message_start carries input_tokens; message_delta carries output_tokens.
            // Anthropic's input_tokens EXCLUDES cache reads/writes: sum them so
            // inTokens means "total prompt tokens" like everywhere else.
            let nested = json.get("message").and_then(|message| message.get("usage"));
            let usage = present(nested).or_else(|| json.get("usage")).filter(|usage| truthy(Some(usage)))?;
            let cache_read = present(usage.get("cache_read_input_tokens"));
            let cache_write = present(usage.get("cache_creation_input_tokens"));
            if let Some(input) = present(usage.get("input_tokens")) {
                out.insert("inTokens".to_owned(), sum(&[Some(input), cache_read, cache_write]));
            }
            if let Some(output) = present(usage.get("output_tokens")) {
                out.insert("outTokens".to_owned(), output.clone());
            }
            if let Some(cache_read) = cache_read {
                out.insert("cachedTokens".to_owned(), cache_read.clone());
            }
            if let Some(cache_write) = cache_write {
                out.insert("cacheWriteTokens".to_owned(), cache_write.clone());
            }
        }
        Wire::Gemini => {
            let usage = json.get("usageMetadata").filter(|usage| truthy(Some(usage)))?;
            out.insert("inTokens".to_owned(), or_zero(usage.get("promptTokenCount")));
            out.insert("outTokens".to_owned(), sum(&[usage.get("candidatesTokenCount"), usage.get("thoughtsTokenCount")]));
            // Implicitly-cached subset of promptTokenCount
            if let Some(cached) = present(usage.get("cachedContentTokenCount")) {
                out.insert("cachedTokens".to_owned(), cached.clone());
            }
        }
        Wire::OpenAi => {
            // OpenAI-compatible: a usage object on the final chunk (or the complete
            // response). OpenRouter/OpenAI send it when asked via the request body.
            let usage = json.get("usage").filter(|usage| truthy(Some(usage)))?;
            out.insert("inTokens".to_owned(), or_zero(usage.get("prompt_tokens")));
            out.insert("outTokens".to_owned(), or_zero(usage.get("completion_tokens")));
            if let Some(cached) = present(usage.get("prompt_tokens_details").and_then(|details| details.get("cached_tokens"))) {
                out.insert("cachedTokens".to_owned(), cached.clone());
            }
            // OpenRouter reports the exact charge in USD
            if let Some(cost) = usage.get("cost").filter(|cost| cost.is_number()) {
                out.insert("costUSD".to_owned(), cost.clone());
            }
        }
    }
    Some(out)
}

/// Image outputs (data URLs) in a streamed or complete response payload.
pub(crate) fn images(wire: Wire, json: &Value) -> Vec<String> {
    match wire {
        Wire::Gemini => {
            let parts = gemini_parts(json).map_or(&[][..], Vec::as_slice);
            let inline = parts
                .iter()
                .filter(|part| !truthy(part.get("thought")))
                .filter_map(|part| present(part.get("inlineData")).or_else(|| part.get("inline_data")))
                .filter(|data| truthy(data.get("data")));
            inline
                .map(|data| {
                    let mime = present(data.get("mimeType")).or_else(|| present(data.get("mime_type")));
                    format!(
                        "data:{};base64,{}",
                        mime.map_or_else(|| "image/png".to_owned(), |mime| display(Some(mime))),
                        display(data.get("data"))
                    )
                })
                .collect()
        }
        Wire::Claude => Vec::new(),
        Wire::OpenAi => {
            // OpenRouter image-capable models attach images to the delta/message
            let choice = first_choice(json);
            let field = |holder: &str| present(choice?.get(holder)?.get("images"));
            let images = field("delta").or_else(|| field("message")).and_then(Value::as_array).map_or(&[][..], Vec::as_slice);
            images
                .iter()
                .filter_map(|image| present(image.get("image_url").and_then(|inner| inner.get("url"))).or_else(|| image.get("url")))
                .filter_map(|url| url.as_str().filter(|url| !url.is_empty()).map(str::to_owned))
                .collect()
        }
    }
}
