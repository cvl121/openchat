//! What a failed reply says: the message, the status and the body of an `LlmError`
//! (`src/error.rs`, and `read_error_body` in `src/send.rs`). Whether a failure is sent again is
//! in `retries.rs`.

use crate::support::{Server, config, every_provider, user};
use openchat_core::http::Response;
use openchat_llm::LlmErrorKind;
use serde_json::json;
use std::sync::{Arc, Mutex};

#[tokio::test]
async fn http_errors_surface_provider_message() {
    let server = every_provider();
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
