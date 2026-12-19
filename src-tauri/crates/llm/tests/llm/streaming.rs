//! Reading a reply: the event stream, the callbacks, the caller's stop and
//! the stall guard.

use crate::support::{BASE, Heard, Server, config, delta, event_stream, start_mock_server, user, with_params};
use bytes::Bytes;
use futures_util::{StreamExt, stream};
use openchat_core::http::{BodyStream, Response};
use openchat_core::{APP_NAME, CancellationToken, ReplyCallbacks};
use openchat_llm::{LlmError, LlmErrorKind, SseOptions, sse_events};
use serde_json::json;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

fn body_of<const N: usize>(pieces: [&'static str; N]) -> Option<BodyStream> {
    Some(Response::chunks(200, pieces).body)
}

async fn collect(body: Option<BodyStream>, options: SseOptions) -> Result<Vec<String>, LlmError> {
    let mut events = sse_events(body, options);
    let mut out = Vec::new();
    while let Some(data) = events.next().await {
        out.push(data?);
    }
    Ok(out)
}

#[tokio::test]
async fn streams_sse_chunks_and_returns_full_text() {
    let server = start_mock_server();
    let heard = Heard::default();
    let full = server.send_to(user("hi"), config(json!({})), &heard.callbacks()).await.unwrap();
    assert_eq!(full, "Hello from the tavern!");
    assert_eq!(heard.chunks(), ["Hello", " from", " the", " tavern!"]);
    // OpenRouter headers and auth present
    let seen = server.last();
    assert_eq!(seen.url(), format!("{BASE}/chat/completions"));
    assert_eq!(seen.header("authorization"), Some("Bearer test-key"));
    assert_eq!(seen.header("x-title"), Some(APP_NAME));
    assert_eq!(seen.header("content-type"), Some("application/json"));
    assert_eq!(seen.body["model"], "test-model");
    assert_eq!(seen.body["stream"], true);
}

#[tokio::test]
async fn image_requests_add_modalities_and_deliver_images_via_on_image() {
    let server = start_mock_server();
    let heard = Heard::default();
    let cfg = config(json!({ "model": "image-model", "requestImages": true }));
    let full = server.send_to(user("draw an apple"), cfg, &heard.callbacks()).await.unwrap();
    assert_eq!(server.last().body["modalities"], json!(["image", "text"]));
    assert_eq!(heard.images(), ["data:image/png;base64,AAAA"]);
    assert_eq!(full, "");
    assert_eq!(heard.finish().as_deref(), Some("stop"));
}

#[tokio::test]
async fn http_errors_surface_provider_message() {
    let server = start_mock_server();
    let err = server.send(user("hi"), config(json!({ "model": "error-model" }))).await.unwrap_err();
    assert_eq!(err.kind, LlmErrorKind::Provider);
    assert_eq!(err.status, 401);
    assert!(err.message.contains("Invalid API key"), "{}", err.message);
    assert_eq!(err.message, "OpenRouter error (401): Invalid API key");
    assert_eq!(err.body, "Invalid API key");
    assert_eq!(server.requests(), 1);
    // The app passes the message on as its own kind of error
    assert_eq!(openchat_core::Error::from(err).message(), "OpenRouter error (401): Invalid API key");
}

#[tokio::test]
async fn abort_signal_cancels_the_request() {
    let server = start_mock_server();
    let cancel = CancellationToken::new();
    cancel.cancel();
    let err =
        server.llm.send_message(user("hi").as_array().unwrap(), &config(json!({})), &ReplyCallbacks::default(), &cancel).await.unwrap_err();
    assert!(err.is_stopped());
    assert_eq!(err.kind, LlmErrorKind::Stopped);
    // Stopped before anything was sent
    assert_eq!(server.requests(), 0);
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
async fn normal_stop_reason_also_reported_not_just_truncation() {
    let server = start_mock_server(); // sends no finish_reason at all
    let heard = Heard::default();
    server.send_to(user("hi"), config(json!({})), &heard.callbacks()).await.unwrap();
    assert_eq!(heard.finish(), None); // callback only fires when the provider sent one
}

#[tokio::test]
async fn final_sse_event_without_trailing_newline_is_not_dropped() {
    let server = Server::answering(|_| {
        // Last event: no trailing newline, then the socket closes
        Response::chunks(200, [format!("data: {}\n\n", delta("part one")), format!("data: {}", delta(" and the very end"))])
    });
    let full = server.send(user("hi"), config(json!({}))).await.unwrap();
    assert_eq!(full, "part one and the very end");
}

#[tokio::test]
async fn openrouter_asks_for_usage_accounting_and_reports_it_via_on_usage() {
    let server = start_mock_server();
    let heard = Heard::default();
    server.send_to(user("hi"), config(json!({})), &heard.callbacks()).await.unwrap();
    assert_eq!(server.last().body["usage"], json!({ "include": true }));
    assert_eq!(heard.usage(), Some(json!({ "inTokens": 12, "outTokens": 4, "cachedTokens": 8, "costUSD": 0.00042 })));
}

#[tokio::test]
async fn reasoning_deltas_stream_via_on_reasoning_and_stay_out_of_the_content() {
    let server = start_mock_server();
    let heard = Heard::default();
    let full = server.send_to(user("hi"), config(json!({ "model": "reasoning-model" })), &heard.callbacks()).await.unwrap();
    // Both the legacy `reasoning` string and `reasoning_details` entries arrive
    assert_eq!(heard.reasoning(), ["hmm, ", "let me think"]);
    assert_eq!(full, "The answer.");
    assert_eq!(heard.chunks(), ["The answer."]);
}

#[tokio::test]
async fn multi_line_sse_data_fields_are_joined_before_parsing() {
    let server = Server::answering(|_| {
        // One event whose JSON payload is split across several data: lines
        let pretty = serde_json::to_string_pretty(&delta("joined")).unwrap();
        assert!(pretty.lines().count() > 2);
        let first: String = pretty.lines().map(|line| format!("data: {line}\n")).collect();
        Response::chunks(200, [format!("{first}\n"), format!("data: {}\n\n", delta(" up")), "data: [DONE]\n\n".to_owned()])
    });
    let full = server.send(user("hi"), config(json!({}))).await.unwrap();
    assert_eq!(full, "joined up");
}

#[tokio::test]
async fn sse_events_reports_activity_for_every_chunk_including_keep_alive_comments() {
    let chunks = [": OPENROUTER PROCESSING\n\n", ": OPENROUTER PROCESSING\n\n", "data: {\"a\":", "1}\n", "\n", "data: [DONE]\n\n"];
    let activity = Arc::new(AtomicUsize::new(0));
    let counted = activity.clone();
    let options = SseOptions {
        on_activity: Some(Box::new(move || {
            counted.fetch_add(1, Ordering::Relaxed);
        })),
        ..SseOptions::default()
    };
    let events = collect(body_of(chunks), options).await.unwrap();
    assert_eq!(events, ["{\"a\":1}"]);
    assert_eq!(activity.load(Ordering::Relaxed), chunks.len()); // the comments and the split line all counted
}

#[tokio::test]
async fn sse_events_the_line_cap_is_configurable_and_its_error_is_never_retried() {
    let line = format!("data: {}", "y".repeat(3000));
    // Fed in small pieces so the line spans many chunks
    let body = || -> Option<BodyStream> {
        let mut pieces: Vec<Bytes> = line.as_bytes().chunks(500).map(Bytes::copy_from_slice).collect();
        pieces.push(Bytes::from_static(b"\n\n"));
        Some(Response::chunks(200, pieces).body)
    };
    let capped = |max_line_chars: usize| SseOptions { max_line_chars, ..SseOptions::default() };
    assert_eq!(collect(body(), capped(10_000)).await.unwrap(), ["y".repeat(3000)]);
    let err = collect(body(), capped(1000)).await.unwrap_err();
    assert_eq!(err.kind, LlmErrorKind::Provider);
    assert_eq!(err.retryable, Some(false));
    assert!(!err.is_retryable());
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
async fn gemini_extract_images_skips_thought_true_draft_images() {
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

#[tokio::test]
async fn sse_events_a_null_body_yields_nothing_and_multi_line_events_are_bounded() {
    // No body yields nothing instead of failing
    assert_eq!(collect(None, SseOptions::default()).await.unwrap(), Vec::<String>::new());

    // Repeated multi-line data: lines without a blank line respect max_line_chars
    let huge: Vec<String> = (0..20).map(|_| format!("data: {}\n", "x".repeat(200))).collect();
    let err =
        collect(Some(Response::chunks(200, huge).body), SseOptions { max_line_chars: 1024, ..SseOptions::default() }).await.unwrap_err();
    assert_eq!(err.kind, LlmErrorKind::Provider);
    assert_eq!(err.retryable, Some(false));
    assert!(err.message.contains("Stream event exceeded 0 MB without ending"), "{}", err.message);
}

// --- Not in the JavaScript tests: they would have had to wait real minutes --

#[tokio::test]
async fn claude_and_gemini_streams_are_read_in_their_own_formats() {
    let server = Server::answering(|seen| {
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
    });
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
async fn a_character_cut_in_two_by_the_network_arrives_whole() {
    let server = Server::answering(|_| {
        let body = format!("data: {}\n\ndata: [DONE]\n\n", delta("日本語 😀"));
        // Three bytes at a time: every character of the text is cut somewhere
        Response::chunks(200, crate::support::pieces(&body, 3))
    });
    let heard = Heard::default();
    assert_eq!(server.send_to(user("hi"), config(json!({})), &heard.callbacks()).await.unwrap(), "日本語 😀");
    assert_eq!(heard.chunks(), ["日本語 😀"]);
}

#[tokio::test(start_paused = true)]
async fn a_stream_that_stalls_is_given_up_on_and_asked_for_again() {
    // Headers, one keep-alive, then silence. Nothing reached the user, so it is retried.
    let server = Server::answering(|_| {
        let silence = stream::once(async { Ok(Bytes::from_static(b": keep-alive\n\n")) }).chain(stream::pending());
        Response::stream(200, silence)
    });
    let started = tokio::time::Instant::now();
    let err = server.send(user("hi"), config(json!({}))).await.unwrap_err();
    assert_eq!(err.message, "The connection stalled — no data received for 2 minutes");
    assert_eq!((err.kind, err.status, err.retryable), (LlmErrorKind::Provider, 0, None));
    assert_eq!(server.requests(), 3);
    // Three waits of two minutes, and the 1 s and 2 s between the attempts
    assert_eq!(started.elapsed(), Duration::from_secs(3 * 120 + 3));
}

#[tokio::test(start_paused = true)]
async fn keep_alive_comments_hold_a_slow_stream_open_and_a_stall_after_text_is_final() {
    // A comment every 100 seconds for ten minutes, then the reply: never 120 s of silence
    let server = Server::answering(|_| {
        let waiting = stream::unfold(0, |sent| async move {
            tokio::time::sleep(Duration::from_secs(100)).await;
            (sent < 6).then(|| (Ok(Bytes::from_static(b": still thinking\n\n")), sent + 1))
        });
        let reply = stream::iter(crate::support::sse(&[delta("at last")]).into_iter().map(|piece| Ok(Bytes::from(piece))));
        Response::stream(200, waiting.chain(reply))
    });
    assert_eq!(server.send(user("hi"), config(json!({}))).await.unwrap(), "at last");
    assert_eq!(server.requests(), 1);

    // Text, then silence: the user has seen a part of the reply, so no second attempt
    let server = Server::answering(|_| {
        let first = stream::once(async { Ok(Bytes::from(format!("data: {}\n\n", delta("partial")))) });
        Response::stream(200, first.chain(stream::pending()))
    });
    let heard = Heard::default();
    let err = server.send_to(user("hi"), config(json!({})), &heard.callbacks()).await.unwrap_err();
    assert!(err.message.contains("stalled"), "{}", err.message);
    assert_eq!(heard.chunks(), ["partial"]);
    assert_eq!(server.requests(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_reply_in_one_piece_gets_ten_minutes_and_no_second_try() {
    let server = Server::answering(|_| Response::stream(200, stream::pending()));
    let started = tokio::time::Instant::now();
    let cfg = with_params(config(json!({})), json!({ "stream_response": false }));
    let err = server.send(user("hi"), cfg).await.unwrap_err();
    assert_eq!(err.message, "The request timed out — no response after 10 minutes");
    assert_eq!(err.retryable, Some(false));
    assert_eq!(server.requests(), 1);
    assert_eq!(started.elapsed(), Duration::from_secs(600));
}

#[tokio::test(start_paused = true)]
async fn the_callers_stop_ends_a_stream_and_a_wait_between_attempts() {
    // Mid-stream: what arrived was delivered, the rest never comes
    let server = Server::answering(|_| {
        let first = stream::once(async { Ok(Bytes::from(format!("data: {}\n\n", delta("so far")))) });
        Response::stream(200, first.chain(stream::pending()))
    });
    let cancel = CancellationToken::new();
    let heard = Heard::default();
    let stop = cancel.clone();
    let stopper = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(5)).await;
        stop.cancel();
    });
    let messages = user("hi");
    let err = server.llm.send_message(messages.as_array().unwrap(), &config(json!({})), &heard.callbacks(), &cancel).await.unwrap_err();
    stopper.await.unwrap();
    assert!(err.is_stopped());
    assert!(!err.is_retryable());
    assert_eq!(heard.chunks(), ["so far"]);
    assert_eq!(server.requests(), 1);

    // During the backoff after a 503: no second request goes out
    let server =
        Server::answering(|_| Response::json(503, &json!({ "error": { "message": "overloaded" } })).with_header("Retry-After", "20"));
    let cancel = CancellationToken::new();
    let stop = cancel.clone();
    let stopper = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(5)).await;
        stop.cancel();
    });
    let err =
        server.llm.send_message(messages.as_array().unwrap(), &config(json!({})), &ReplyCallbacks::default(), &cancel).await.unwrap_err();
    stopper.await.unwrap();
    assert!(err.is_stopped());
    assert_eq!(server.requests(), 1);
}

#[tokio::test]
async fn a_reply_can_be_produced_on_another_task() {
    // The app spawns every request: the future has to be Send
    let server = start_mock_server();
    let llm = server.llm.clone();
    let heard = Heard::default();
    let callbacks = heard.callbacks();
    let task = tokio::spawn(async move {
        let messages = user("hi");
        llm.send_message(messages.as_array().unwrap(), &config(json!({})), &callbacks, &CancellationToken::new()).await
    });
    assert_eq!(task.await.unwrap().unwrap(), "Hello from the tavern!");
    let listing = server.llm.clone();
    let listed = tokio::spawn(async move { listing.list_models(&config(json!({ "provider": "novelai" }))).await });
    assert_eq!(listed.await.unwrap().unwrap().len(), 8);
    let testing = server.llm.clone();
    let tested = tokio::spawn(async move { testing.test_connection(&config(json!({}))).await });
    assert_eq!(tested.await.unwrap().unwrap().sample, "Hello complete");
}
