//! The event stream of a streamed reply (`src/sse.rs`): how the bytes of a body become
//! payloads, whatever pieces they arrive in, and where a line is too long. Some tests read a
//! body with `sse_events` directly, the others through `send_message`.

use crate::support::{Heard, Server, config, delta, pieces, user};
use bytes::Bytes;
use openchat_core::http::{BodyStream, Response};
use openchat_llm::{LlmError, LlmErrorKind, SseOptions, sse_events};
use serde_json::json;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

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

// --- Events ------------------------------------------------------------------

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
async fn a_character_cut_in_two_by_the_network_arrives_whole() {
    let server = Server::answering(|_| {
        let body = format!("data: {}\n\ndata: [DONE]\n\n", delta("日本語 😀"));
        // Three bytes at a time: every character of the text is cut somewhere
        Response::chunks(200, pieces(&body, 3))
    });
    let heard = Heard::default();
    assert_eq!(server.send_to(user("hi"), config(json!({})), &heard.callbacks()).await.unwrap(), "日本語 😀");
    assert_eq!(heard.chunks(), ["日本語 😀"]);
}

#[tokio::test]
async fn sse_events_without_a_body_has_no_events() {
    // No body yields nothing instead of failing
    assert_eq!(collect(None, SseOptions::default()).await.unwrap(), Vec::<String>::new());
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

// --- The limit on a line -----------------------------------------------------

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
async fn sse_events_bounds_an_event_of_many_data_lines_like_one_long_line() {
    // Repeated multi-line data: lines without a blank line respect max_line_chars
    let huge: Vec<String> = (0..20).map(|_| format!("data: {}\n", "x".repeat(200))).collect();
    let err =
        collect(Some(Response::chunks(200, huge).body), SseOptions { max_line_chars: 1024, ..SseOptions::default() }).await.unwrap_err();
    assert_eq!(err.kind, LlmErrorKind::Provider);
    assert_eq!(err.retryable, Some(false));
    assert!(err.message.contains("Stream event exceeded 0 MB without ending"), "{}", err.message);
}

#[tokio::test(start_paused = true)]
async fn a_stream_line_that_never_ends_is_cut_off_at_the_buffer_cap() {
    let server = Server::answering(|_| {
        // One real token first so the failure is not retried, then 5 MB with no newline
        let body = format!("data: {}\n\ndata: {}", delta("x"), "y".repeat(5 * 1024 * 1024));
        Response::chunks(200, pieces(&body, 64 * 1024))
    });
    let err = server.send(user("hi"), config(json!({}))).await.unwrap_err();
    assert_eq!(err.kind, LlmErrorKind::Provider);
    assert_eq!(err.message, "Stream line exceeded 4 MB without a newline");
    assert_eq!(server.requests(), 1);
}

#[tokio::test(start_paused = true)]
async fn image_requests_accept_a_streamed_image_far_past_the_text_line_cap() {
    let url = format!("data:image/png;base64,{}", "A".repeat(5 * 1024 * 1024));
    let line =
        format!("data: {}\n\ndata: [DONE]\n\n", json!({ "choices": [{ "delta": { "images": [{ "image_url": { "url": url } }] } }] }));
    let server = Server::answering(move |_| Response::chunks(200, pieces(&line, 64 * 1024)));
    let heard = Heard::default();
    server.send_to(user("draw"), config(json!({ "requestImages": true })), &heard.callbacks()).await.unwrap();
    assert_eq!(heard.images().len(), 1);
    assert_eq!(heard.images()[0].len(), url.len());
    // The same line on a text request trips the cap: once, though nothing was delivered yet
    server.forget();
    let err = server.send(user("draw"), config(json!({}))).await.unwrap_err();
    assert_eq!(err.kind, LlmErrorKind::Provider);
    assert!(err.message.contains("without a newline"), "{}", err.message);
    assert_eq!(server.requests(), 1);
}
