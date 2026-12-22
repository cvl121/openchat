//! What ends an attempt from outside (`Watch` in `src/send.rs`): the caller's stop, and the
//! clock. The tests of the clock run on a paused one, so two minutes of silence take no real
//! time.

use crate::support::{Heard, Server, config, delta, every_provider, sse, user, with_params};
use bytes::Bytes;
use futures_util::{StreamExt, stream};
use openchat_core::http::Response;
use openchat_core::{CancellationToken, ReplyCallbacks};
use openchat_llm::LlmErrorKind;
use serde_json::json;
use std::time::Duration;

// --- The caller's stop -------------------------------------------------------

#[tokio::test]
async fn a_request_stopped_before_it_began_is_never_made() {
    let server = every_provider();
    let cancel = CancellationToken::new();
    cancel.cancel();
    let err =
        server.llm.send_message(user("hi").as_array().unwrap(), &config(json!({})), &ReplyCallbacks::default(), &cancel).await.unwrap_err();
    assert!(err.is_stopped());
    assert_eq!(err.kind, LlmErrorKind::Stopped);
    // Stopped before anything was sent
    assert_eq!(server.requests(), 0);
}

#[tokio::test(start_paused = true)]
async fn the_callers_stop_ends_a_stream_and_keeps_what_was_delivered() {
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
}

#[tokio::test(start_paused = true)]
async fn the_callers_stop_ends_the_wait_between_two_attempts() {
    // During the backoff after a 503: no second request goes out
    let server =
        Server::answering(|_| Response::json(503, &json!({ "error": { "message": "overloaded" } })).with_header("Retry-After", "20"));
    let cancel = CancellationToken::new();
    let stop = cancel.clone();
    let stopper = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(5)).await;
        stop.cancel();
    });
    let messages = user("hi");
    let err =
        server.llm.send_message(messages.as_array().unwrap(), &config(json!({})), &ReplyCallbacks::default(), &cancel).await.unwrap_err();
    stopper.await.unwrap();
    assert!(err.is_stopped());
    assert_eq!(server.requests(), 1);
}

// --- The clock ---------------------------------------------------------------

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
async fn keep_alive_comments_hold_a_slow_stream_open() {
    // A comment every 100 seconds for ten minutes, then the reply: never 120 s of silence
    let server = Server::answering(|_| {
        let waiting = stream::unfold(0, |sent| async move {
            tokio::time::sleep(Duration::from_secs(100)).await;
            (sent < 6).then(|| (Ok(Bytes::from_static(b": still thinking\n\n")), sent + 1))
        });
        let reply = stream::iter(sse(&[delta("at last")]).into_iter().map(|piece| Ok(Bytes::from(piece))));
        Response::stream(200, waiting.chain(reply))
    });
    assert_eq!(server.send(user("hi"), config(json!({}))).await.unwrap(), "at last");
    assert_eq!(server.requests(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_stall_after_text_arrived_is_final() {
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
