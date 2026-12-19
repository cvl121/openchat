//! What is sent again and what is not. Every test here runs on a paused
//! clock: a wait between two attempts takes no real time.

use crate::support::{Heard, Server, config, delta, event_stream, pieces, user, with_params};
use bytes::Bytes;
use futures_util::stream;
use openchat_core::http::{FetchError, Response};
use openchat_llm::LlmErrorKind;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::time::Instant;

#[tokio::test(start_paused = true)]
async fn retries_a_429_with_retry_after_and_succeeds_on_the_second_attempt() {
    let server = Server::answering(|seen| {
        if seen.number == 1 {
            return Response::json(429, &json!({ "error": { "message": "rate limited" } })).with_header("Retry-After", "0");
        }
        event_stream(&[delta("after retry")])
    });
    let started = Instant::now();
    let full = server.send(user("hi"), config(json!({}))).await.unwrap();
    assert_eq!(full, "after retry");
    assert_eq!(server.requests(), 2);
    assert_eq!(started.elapsed(), Duration::ZERO);
}

#[tokio::test(start_paused = true)]
async fn persistent_5xx_gives_up_after_the_retry_budget() {
    let server =
        Server::answering(|_| Response::json(503, &json!({ "error": { "message": "overloaded" } })).with_header("Retry-After", "0"));
    let err = server.send(user("hi"), config(json!({}))).await.unwrap_err();
    assert_eq!((err.kind, err.status), (LlmErrorKind::Provider, 503));
    assert_eq!(err.retry_after_ms, Some(0));
    assert_eq!(server.requests(), 3); // initial + 2 retries
}

#[tokio::test(start_paused = true)]
async fn stream_failures_after_content_arrived_are_not_retried() {
    let server = Server::answering(|_| {
        let first = Ok(Bytes::from(format!("data: {}\n\n", delta("partial"))));
        // The socket is destroyed mid-stream
        Response::stream(200, stream::iter([first, Err(FetchError::Body("socket hang up".to_owned()))]))
    });
    let heard = Heard::default();
    let err = server.send_to(user("hi"), config(json!({})), &heard.callbacks()).await.unwrap_err();
    assert_eq!((err.kind, err.message.as_str()), (LlmErrorKind::Network, "socket hang up"));
    assert_eq!(heard.chunks(), ["partial"]);
    assert_eq!(server.requests(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_malformed_200_body_in_non_streaming_mode_fails_once_without_retrying() {
    let server = Server::answering(|_| Response::text(200, "{\"choices\": [oops"));
    let cfg = with_params(config(json!({})), json!({ "stream_response": false }));
    let err = server.send(user("hi"), cfg).await.unwrap_err();
    assert_eq!((err.kind, err.status), (LlmErrorKind::Provider, 200));
    assert!(err.message.starts_with("OpenRouter error (200): malformed JSON response: "), "{}", err.message);
    assert_eq!(server.requests(), 1);
}

#[tokio::test(start_paused = true)]
async fn an_in_stream_error_event_before_any_content_is_retried_like_a_socket_error() {
    let server = Server::answering(|seen| {
        if seen.number == 1 {
            // No HTTP status to go on (status 0): the upstream hiccup
            // arrives inside the stream, before any token
            return Response::chunks(200, [format!("data: {}\n\n", json!({ "error": { "message": "upstream hiccup" } }))]);
        }
        event_stream(&[delta("after retry")])
    });
    let full = server.send(user("hi"), config(json!({}))).await.unwrap();
    assert_eq!(full, "after retry");
    assert_eq!(server.requests(), 2);
}

#[tokio::test(start_paused = true)]
async fn an_in_stream_error_carries_its_code_and_some_kinds_are_never_retried() {
    let error = Arc::new(Mutex::new(json!({})));
    let sent = error.clone();
    let server = Server::answering(move |_| Response::chunks(200, [format!("data: {}\n\n", json!({ "error": *sent.lock().unwrap() }))]));
    let fail = async |with: Value| {
        *error.lock().unwrap() = with;
        server.forget();
        (server.send(user("hi"), config(json!({}))).await.unwrap_err(), server.requests())
    };
    // A code that is a whole number stands in for the status
    let (err, requests) = fail(json!({ "message": "Provider returned error", "code": 502 })).await;
    assert_eq!((err.message.as_str(), err.status, requests), ("Provider returned error", 502, 3));
    assert!(err.body.contains("Provider returned error"));
    let (err, requests) = fail(json!({ "message": "No endpoints found", "code": 404 })).await;
    assert_eq!((err.status, requests), (404, 1));
    let (err, requests) = fail(json!({ "message": "bad", "code": "invalid_api_key" })).await;
    assert_eq!((err.status, requests), (0, 3));
    // Anthropic's own kinds of mistake in the request
    let (err, requests) = fail(json!({ "type": "invalid_request_error", "message": "prompt is too long" })).await;
    assert_eq!((err.retryable, err.status, requests), (Some(false), 0, 1));
    let (err, requests) = fail(json!({ "type": "overloaded_error", "message": "Overloaded" })).await;
    assert_eq!((err.retryable, requests), (None, 3));
    // An error that is only text, and one that says nothing
    let (err, _) = fail(json!("plain text error")).await;
    assert_eq!(err.message, "plain text error");
    let (err, _) = fail(json!({ "details": 1 })).await;
    assert_eq!(err.message, "Stream error");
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
async fn a_retryable_error_without_retry_after_waits_out_the_default_backoff() {
    let server = Server::answering(|seen| {
        if seen.number == 1 {
            return Response::json(503, &json!({ "error": { "message": "overloaded" } })); // no Retry-After at all
        }
        event_stream(&[delta("ok")])
    });
    let started = Instant::now();
    assert_eq!(server.send(user("hi"), config(json!({}))).await.unwrap(), "ok");
    assert_eq!(server.requests(), 2);
    // A missing header used to read as "retry after 0 seconds"
    assert!(started.elapsed() >= Duration::from_millis(900), "first retry waits about a second");
    assert_eq!(started.elapsed(), Duration::from_secs(1));
}

#[tokio::test(start_paused = true)]
async fn the_wait_is_what_the_provider_asked_for_up_to_half_a_minute() {
    let waits = |retry_after: &'static str| async move {
        let server = Server::answering(move |seen| {
            if seen.number == 1 {
                return Response::json(429, &json!({ "error": { "message": "slow down" } })).with_header("retry-after", retry_after);
            }
            event_stream(&[delta("ok")])
        });
        let started = Instant::now();
        server.send(user("hi"), config(json!({}))).await.unwrap();
        started.elapsed()
    };
    assert_eq!(waits("7").await, Duration::from_secs(7));
    assert_eq!(waits("1.5").await, Duration::from_millis(1500));
    assert_eq!(waits("600").await, Duration::from_secs(30));
    // A date, a blank and a negative number are no delay to go by: the default backoff
    assert_eq!(waits("Wed, 21 Oct 2026 07:28:00 GMT").await, Duration::from_secs(1));
    assert_eq!(waits("  ").await, Duration::from_secs(1));
    assert_eq!(waits("-5").await, Duration::from_secs(1));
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

#[tokio::test(start_paused = true)]
async fn error_bodies_are_bounded_and_non_string_provider_messages_stay_readable() {
    let payload = Arc::new(Mutex::new(String::new()));
    let sent = payload.clone();
    let server = Server::answering(move |_| Response::text(400, sent.lock().unwrap().clone()));
    let fail = async |with: String| {
        *payload.lock().unwrap() = with;
        server.send(user("hi"), config(json!({}))).await.unwrap_err()
    };
    assert_eq!(fail(json!({ "error": { "message": "m".repeat(50_000) } }).to_string()).await.body.len(), 2000);
    assert_eq!(fail(json!({ "error": "plain string error" }).to_string()).await.body, "plain string error");
    assert!(fail(json!({ "error": { "message": { "code": 7, "detail": "structured" } } }).to_string()).await.body.contains("structured"));
    assert_eq!(fail(json!({ "unrelated": "x".repeat(5000) }).to_string()).await.body.len(), 500);
    // Gemini's one-element list, a body that is no JSON, and a cut that falls between characters, never inside one
    assert_eq!(fail(json!([{ "error": { "message": "API key not valid" } }]).to_string()).await.body, "API key not valid");
    assert_eq!(fail("<html>Bad Gateway</html>".to_owned()).await.body, "<html>Bad Gateway</html>");
    assert_eq!(fail("語".repeat(800)).await.body, "語".repeat(500));
    // A 400 is the provider's last word: one request each
    assert_eq!(server.requests(), 7);
}

#[tokio::test(start_paused = true)]
async fn openrouter_reasoning_off_on_a_model_that_cannot_turn_it_off_falls_back_to_the_model_default() {
    let mandatory =
        || Response::json(400, &json!({ "error": { "message": "Reasoning is mandatory for this endpoint and cannot be disabled." } }));
    let server = Server::answering(move |seen| {
        if seen.body["reasoning"]["effort"] == "none" {
            return mandatory();
        }
        Response::json(200, &json!({ "choices": [{ "message": { "content": "thought about it" }, "finish_reason": "stop" }] }))
    });
    let cfg = with_params(config(json!({})), json!({ "stream_response": false, "reasoning_effort": "none" }));
    assert_eq!(server.send(user("hi"), cfg.clone()).await.unwrap(), "thought about it");
    let seen: Vec<Value> = server.all().iter().map(|seen| seen.body.get("reasoning").cloned().unwrap_or(Value::Null)).collect();
    assert_eq!(seen, [json!({ "effort": "none" }), Value::Null]); // one retry, without the setting
    // Nothing else about the request changed
    let (first, second) = (&server.all()[0].body, &server.all()[1].body);
    let mut without = first.as_object().unwrap().clone();
    without.shift_remove("reasoning");
    assert_eq!(serde_json::to_string(&without).unwrap(), serde_json::to_string(second).unwrap());

    // Any other 400 is still an error, reported once
    let server = Server::answering(move |_| mandatory());
    let err = server.send(user("hi"), with_params(cfg, json!({ "reasoning_effort": "high" }))).await.unwrap_err();
    assert!(err.message.contains("cannot be disabled"), "{}", err.message);
    assert_eq!(server.requests(), 1);
}

#[tokio::test(start_paused = true)]
async fn non_streaming_timeout_error_is_not_misclassified_as_malformed_json() {
    // The body breaks off (in the JavaScript test: a TimeoutError out of response.json())
    let server = Server::answering(|_| Response::stream(200, stream::iter([Err(FetchError::Body("timed out".to_owned()))])));
    let params = json!({ "max_tokens": 10, "temperature": 1, "top_p": 1, "stream_response": false });
    let err =
        server.send(user("hi"), json!({ "provider": "openai", "model": "gpt-4o", "apiKey": "k", "params": params })).await.unwrap_err();
    // The transport's own error, as it was: not a "malformed JSON" provider error
    assert_eq!((err.kind, err.message.as_str(), err.status), (LlmErrorKind::Network, "timed out", 0));
    // And like any failure of the network, it was tried three times
    assert_eq!(server.requests(), 3);
}

#[tokio::test(start_paused = true)]
async fn a_request_that_never_reaches_the_provider_is_tried_three_times_with_the_transports_own_message() {
    let server = Server::new(|_| Err(FetchError::Network("error sending request: dns error: no such host".to_owned())));
    let started = Instant::now();
    let err = server.send(user("hi"), config(json!({}))).await.unwrap_err();
    assert_eq!((err.kind, err.message.as_str()), (LlmErrorKind::Network, "error sending request: dns error: no such host"));
    assert!(!err.is_stopped());
    assert_eq!(server.requests(), 3);
    assert_eq!(started.elapsed(), Duration::from_secs(3)); // 1 s, then 2 s
}
