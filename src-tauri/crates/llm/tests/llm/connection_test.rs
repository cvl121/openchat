//! The connection test (`src/connection_test.rs`).

use crate::support::{Server, config, every_provider};
use openchat_core::http::Response;
use openchat_llm::LlmErrorKind;
use serde_json::json;
use std::time::Duration;

#[tokio::test]
async fn the_connection_test_asks_for_two_letters_in_one_piece() {
    let server = every_provider();
    let cfg = config(json!({ "model": "some/model" }));
    let result = server.llm.test_connection(&cfg).await.unwrap();
    assert!(result.ok);
    assert_eq!(result.sample, "Hello complete");
    let value = serde_json::to_value(&result).unwrap();
    assert_eq!(value.as_object().unwrap().keys().collect::<Vec<_>>(), ["ok", "latencyMs", "sample"]);
    let body = server.last().body;
    assert_eq!(body["messages"], json!([{ "role": "user", "content": "Say \"ok\" and nothing else." }]));
    assert_eq!((&body["max_tokens"], &body["stream"], body.get("stop"), body.get("seed")), (&json!(512), &json!(false), None, None));
    // The rest of the user's settings go along
    assert_eq!(body["temperature"], 0.7);
}

#[tokio::test]
async fn the_connection_test_fails_with_the_providers_status_for_a_rejected_key() {
    let server = every_provider();
    // A rejected key is the provider's error
    let err = server.llm.test_connection(&config(json!({ "model": "error-model" }))).await.unwrap_err();
    assert_eq!(err.status, 401);
}

#[tokio::test(start_paused = true)]
async fn the_connection_test_gives_up_after_thirty_seconds() {
    let server = Server::answering(|_| Response::stream(200, futures_util::stream::pending()));
    let started = tokio::time::Instant::now();
    let err = server.llm.test_connection(&config(json!({}))).await.unwrap_err();
    assert_eq!(err.kind, LlmErrorKind::TimedOut);
    assert_eq!(started.elapsed(), Duration::from_secs(30));
}

#[tokio::test]
async fn novelai_connection_test_asks_for_the_balance_and_generates_nothing() {
    let server = every_provider();
    let result = server.llm.test_connection(&config(json!({ "provider": "novelai" }))).await.unwrap();
    assert!(result.ok);
    assert_eq!(result.sample, "13267 Anlas");
    assert!(server.last().url().ends_with("/user/subscription"));
}

#[tokio::test]
async fn novelai_empty_key_fails_the_connection_test_as_a_rejected_key() {
    let server = every_provider();
    let err = server.llm.test_connection(&json!({ "provider": "novelai", "apiKey": "" })).await.unwrap_err();
    assert_eq!((err.kind, err.status, err.retryable), (LlmErrorKind::Provider, 401, Some(false)));
    assert_eq!(server.requests(), 0);
}

#[tokio::test]
async fn a_connection_test_can_run_on_another_task() {
    // The app spawns every request: the future has to be Send
    let server = every_provider();
    let testing = server.llm.clone();
    let tested = tokio::spawn(async move { testing.test_connection(&config(json!({}))).await });
    assert_eq!(tested.await.unwrap().unwrap().sample, "Hello complete");
}
