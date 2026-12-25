//! Reading a reply, streamed or in one piece, in each provider's format: what reaches the
//! callbacks and what `send_message` returns (`src/send.rs`, `src/extract.rs`). The event
//! stream itself is in `sse.rs`; stops and time limits are in `stops_and_time_limits.rs`.

use crate::support::{BASE, Heard, Server, config, delta, event_stream, every_provider, user, with_params};
use openchat_core::CancellationToken;
use openchat_core::http::Response;
use serde_json::json;

// --- The OpenAI-compatible format --------------------------------------------

#[tokio::test]
async fn streams_sse_chunks_and_returns_full_text() {
    let server = every_provider();
    let heard = Heard::default();
    let full = server.send_to(user("hi"), config(json!({})), &heard.callbacks()).await.unwrap();
    assert_eq!(full, "Hello from the provider!");
    assert_eq!(heard.chunks(), ["Hello", " from", " the", " provider!"]);
}

#[tokio::test]
async fn non_streaming_mode_returns_complete_text() {
    let server = every_provider();
    let full = server.send(user("hi"), with_params(config(json!({})), json!({ "stream_response": false }))).await.unwrap();
    assert_eq!(full, "Hello complete");
}

#[tokio::test]
async fn non_streaming_responses_also_report_usage() {
    let server = every_provider();
    let heard = Heard::default();
    let cfg = with_params(config(json!({})), json!({ "stream_response": false }));
    server.send_to(user("hi"), cfg, &heard.callbacks()).await.unwrap();
    // No cache/cost fields in this payload → the optional keys are absent
    assert_eq!(heard.usage(), Some(json!({ "inTokens": 12, "outTokens": 4 })));
}

#[tokio::test]
async fn streamed_usage_reports_cached_tokens_and_the_exact_cost_via_on_usage() {
    let server = every_provider();
    let heard = Heard::default();
    server.send_to(user("hi"), config(json!({})), &heard.callbacks()).await.unwrap();
    assert_eq!(heard.usage(), Some(json!({ "inTokens": 12, "outTokens": 4, "cachedTokens": 8, "costUSD": 0.00042 })));
}

#[tokio::test]
async fn a_streamed_image_arrives_via_on_image_with_the_finish_reason_and_no_text() {
    let server = every_provider();
    let heard = Heard::default();
    let cfg = config(json!({ "model": "image-model", "requestImages": true }));
    let full = server.send_to(user("draw an apple"), cfg, &heard.callbacks()).await.unwrap();
    assert_eq!(heard.images(), ["data:image/png;base64,AAAA"]);
    assert_eq!(full, "");
    assert_eq!(heard.finish().as_deref(), Some("stop"));
}

#[tokio::test]
async fn image_outputs_in_stream_deltas_fire_on_image() {
    let server = Server::answering(|_| {
        event_stream(&[
            delta("Here you go"),
            json!({ "choices": [{ "delta": { "images": [{ "type": "image_url", "image_url": { "url": "data:image/png;base64,IMG" } }] } }] }),
        ])
    });
    let heard = Heard::default();
    let full = server.send_to(user("draw"), config(json!({})), &heard.callbacks()).await.unwrap();
    assert_eq!(full, "Here you go");
    assert_eq!(heard.images(), ["data:image/png;base64,IMG"]);
}

#[tokio::test]
async fn finish_reason_length_surfaces_via_on_finish_reason() {
    let server = Server::answering(|_| {
        event_stream(&[delta("Cut off mid-sen"), json!({ "choices": [{ "delta": {}, "finish_reason": "length" }] })])
    });
    let heard = Heard::default();
    let full = server.send_to(user("hi"), config(json!({})), &heard.callbacks()).await.unwrap();
    assert_eq!(full, "Cut off mid-sen");
    assert_eq!(heard.finish().as_deref(), Some("length"));
}

#[tokio::test]
async fn no_finish_reason_is_reported_when_the_provider_sent_none() {
    let server = every_provider(); // sends no finish_reason at all
    let heard = Heard::default();
    server.send_to(user("hi"), config(json!({})), &heard.callbacks()).await.unwrap();
    assert_eq!(heard.finish(), None); // callback only fires when the provider sent one
}

#[tokio::test]
async fn reasoning_deltas_stream_via_on_reasoning_and_stay_out_of_the_content() {
    let server = every_provider();
    let heard = Heard::default();
    let full = server.send_to(user("hi"), config(json!({ "model": "reasoning-model" })), &heard.callbacks()).await.unwrap();
    // Both the plain `reasoning` string and `reasoning_details` entries arrive
    assert_eq!(heard.reasoning(), ["hmm, ", "let me think"]);
    assert_eq!(full, "The answer.");
    assert_eq!(heard.chunks(), ["The answer."]);

    // DeepSeek / NanoGPT / vLLM style `reasoning_content` deltas and empty `"usage": {}` objects
    let compat = Server::answering(|_| {
        event_stream(&[
            json!({ "choices": [{ "delta": { "reasoning_content": "step 1" } }], "usage": {} }),
            json!({ "choices": [{ "delta": { "content": "done" }, "finish_reason": "stop" }], "usage": {} }),
        ])
    });
    let compat_heard = Heard::default();
    assert_eq!(compat.send_to(user("hi"), config(json!({ "provider": "nanogpt" })), &compat_heard.callbacks()).await.unwrap(), "done");
    assert_eq!(compat_heard.reasoning(), ["step 1"]);
    assert_eq!(compat_heard.usage(), None);
}

#[tokio::test]
async fn non_streaming_200_error_payloads_surface_as_errors_instead_of_empty_replies() {
    let payload = json!({ "error": { "message": "Upstream provider overloaded", "code": 502 } });
    let server = Server::answering(move |_| Response::json(200, &payload));
    let err = server.llm.test_connection(&config(json!({}))).await.unwrap_err();
    assert_eq!(err.status, 502);
    assert!(err.message.contains("Upstream provider overloaded"), "{}", err.message);
}

#[tokio::test]
async fn an_event_that_holds_half_a_surrogate_pair_is_still_read() {
    // A provider that cuts a streamed emoji in two sends each half as an escape of its own
    let server = Server::answering(|_| {
        let halves = [r#"{"choices":[{"delta":{"content":"x\ud83d"}}]}"#, r#"{"choices":[{"delta":{"content":"\ude00y"}}]}"#];
        Response::chunks(200, halves.map(|payload| format!("data: {payload}\n\n")))
    });
    let heard = Heard::default();
    let full = server.send_to(user("hi"), config(json!({})), &heard.callbacks()).await.unwrap();
    assert_eq!(heard.chunks(), ["x\u{fffd}", "\u{fffd}y"]);
    assert_eq!(full, "x\u{fffd}\u{fffd}y");
}

// --- Claude ------------------------------------------------------------------

#[tokio::test]
async fn a_claude_reply_in_one_piece_reports_its_text_stop_reason_and_usage_with_the_cache_tokens_added_in() {
    let server = every_provider();
    let cfg = with_params(config(json!({ "provider": "claude", "model": "claude-sonnet-5" })), json!({ "stream_response": false }));
    let heard = Heard::default();
    let text = server.send_to(user("hi"), cfg, &heard.callbacks()).await.unwrap();
    assert_eq!(text, "Claude says hi");
    // Anthropic's input_tokens excludes cache reads/writes: inTokens sums all three
    assert_eq!(heard.usage(), Some(json!({ "inTokens": 152, "outTokens": 7, "cachedTokens": 100, "cacheWriteTokens": 10 })));
    assert_eq!(heard.finish().as_deref(), Some("end_turn"));
}

/// A stand-in that streams a reply in Claude's format on `/messages` and in Gemini's elsewhere.
fn streaming_claude_and_gemini() -> Server {
    Server::answering(|seen| {
        if seen.url().ends_with("/messages") {
            event_stream(&[
                json!({ "type": "message_start", "message": { "usage": { "input_tokens": 10, "cache_read_input_tokens": 90 } } }),
                json!({ "type": "content_block_delta", "delta": { "type": "thinking_delta", "thinking": "hm" } }),
                json!({ "type": "content_block_delta", "delta": { "type": "text_delta", "text": "Bon" } }),
                json!({ "type": "content_block_delta", "delta": { "type": "text_delta", "text": "jour" } }),
                json!({ "type": "message_delta", "delta": { "stop_reason": "max_tokens" }, "usage": { "output_tokens": 3 } }),
                json!({ "type": "message_stop" }),
            ])
        } else {
            event_stream(&[
                json!({ "candidates": [{ "content": { "parts": [{ "text": "plan", "thought": true }, { "text": "Hal" }] } }], "usageMetadata": { "promptTokenCount": 7, "candidatesTokenCount": 1 } }),
                json!({ "candidates": [{ "content": { "parts": [{ "text": "lo" }, { "inline_data": { "data": "QUJD" } }] }, "finishReason": "STOP" }], "usageMetadata": { "promptTokenCount": 7, "candidatesTokenCount": 2, "thoughtsTokenCount": 4 } }),
            ])
        }
    })
}

#[tokio::test]
async fn a_claude_stream_is_read_in_its_own_format_and_its_usage_merged_from_two_events() {
    let server = streaming_claude_and_gemini();
    let heard = Heard::default();
    let text = server
        .send_to(user("hi"), config(json!({ "provider": "claude", "model": "claude-sonnet-5-5" })), &heard.callbacks())
        .await
        .unwrap();
    assert_eq!(text, "Bonjour");
    assert_eq!(heard.chunks(), ["Bon", "jour"]);
    assert_eq!(heard.reasoning(), ["hm"]);
    assert_eq!(heard.finish().as_deref(), Some("max_tokens"));
    // The fields of two events, merged: the prompt's size and the reply's
    assert_eq!(heard.usage(), Some(json!({ "inTokens": 100, "cachedTokens": 90, "outTokens": 3 })));
    assert_eq!(server.last().body["stream"], true);
}

// --- Gemini ------------------------------------------------------------------

#[tokio::test]
async fn a_gemini_reply_in_one_piece_reports_its_text_and_usage() {
    let server = every_provider();
    let cfg = with_params(config(json!({ "provider": "gemini", "model": "test-model" })), json!({ "stream_response": false }));
    let heard = Heard::default();
    let text = server.send_to(user("hi"), cfg, &heard.callbacks()).await.unwrap();
    assert_eq!(text, "Gemini says hi");
    assert_eq!(heard.usage(), Some(json!({ "inTokens": 30, "outTokens": 5, "cachedTokens": 20 })));
}

#[tokio::test]
async fn a_gemini_stream_is_read_in_its_own_format_with_thoughts_as_reasoning() {
    let server = streaming_claude_and_gemini();
    let heard = Heard::default();
    let text = server.send_to(user("hi"), config(json!({ "provider": "gemini", "model": "g" })), &heard.callbacks()).await.unwrap();
    assert_eq!(text, "Hallo");
    assert_eq!(heard.reasoning(), ["plan"]);
    assert_eq!(heard.images(), ["data:image/png;base64,QUJD"]);
    assert_eq!(heard.finish().as_deref(), Some("STOP"));
    assert_eq!(heard.usage(), Some(json!({ "inTokens": 7, "outTokens": 6 })));
    assert_eq!(server.last().url(), format!("{BASE}/models/g:streamGenerateContent?alt=sse"));
}

#[tokio::test]
async fn a_prompt_gemini_blocks_surfaces_its_reason_though_no_candidate_comes_back() {
    let blocked = json!({ "promptFeedback": { "blockReason": "PROHIBITED_CONTENT" } });
    for stream in [true, false] {
        let blocked = blocked.clone();
        let server =
            Server::answering(move |_| Response::text(200, if stream { format!("data: {blocked}\n\n") } else { blocked.to_string() }));
        let heard = Heard::default();
        let params = json!({ "max_tokens": 10, "temperature": 1, "top_p": 1, "stream_response": stream });
        let cfg = json!({ "provider": "gemini", "model": "m", "apiKey": "k", "params": params });
        let text = server.send_to(user("q"), cfg, &heard.callbacks()).await.unwrap();
        assert_eq!(text, "");
        assert_eq!(heard.finish().as_deref(), Some("PROHIBITED_CONTENT"));
        let method = if stream { "streamGenerateContent?alt=sse" } else { "generateContent" };
        assert_eq!(server.last().url(), format!("https://generativelanguage.googleapis.com/v1beta/models/m:{method}"));
    }
}

#[tokio::test]
async fn gemini_draft_images_marked_as_thoughts_are_not_delivered() {
    let server = Server::answering(|_| {
        Response::json(
            200,
            &json!({
                "candidates": [{
                    "content": {
                        "parts": [
                            { "thought": true, "inlineData": { "mimeType": "image/png", "data": "RFJBRlQ=" } },
                            { "inlineData": { "mimeType": "image/png", "data": "RklOQUw=" } },
                        ],
                    },
                    "finishReason": "STOP",
                }],
            }),
        )
    });
    let heard = Heard::default();
    let params = json!({ "max_tokens": 10, "temperature": 1, "top_p": 1, "stream_response": false });
    let cfg = json!({ "provider": "gemini", "model": "gemini-3-image", "apiKey": "k", "params": params });
    server.send_to(user("draw"), cfg, &heard.callbacks()).await.unwrap();
    assert_eq!(heard.images(), ["data:image/png;base64,RklOQUw="]);
}

// --- Off the caller's task --------------------------------------------------

#[tokio::test]
async fn a_reply_can_be_produced_on_another_task() {
    // The app spawns every request: the future has to be Send
    let server = every_provider();
    let llm = server.llm.clone();
    let heard = Heard::default();
    let callbacks = heard.callbacks();
    let task = tokio::spawn(async move {
        let messages = user("hi");
        llm.send_message(messages.as_array().unwrap(), &config(json!({})), &callbacks, &CancellationToken::new()).await
    });
    assert_eq!(task.await.unwrap().unwrap(), "Hello from the provider!");
}
