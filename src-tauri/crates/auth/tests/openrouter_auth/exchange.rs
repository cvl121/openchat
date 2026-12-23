//! The code exchange's failures: what the sign-in fails with when OpenRouter refuses, answers
//! without a key, or cannot be reached. In each case the browser tab still gets its page.
//!
//! The request of a successful exchange is checked in `sign_in`, with the sign-in it ends.

use crate::support::{exchange_stub, get, message, start};
use openchat_auth::OpenRouterAuth;
use openchat_core::http::testing::fetch_fn;
use openchat_core::http::{FetchError, Request, Response};
use openchat_core::t;
use serde_json::json;
use std::sync::Arc;

#[tokio::test]
async fn a_refused_exchange_fails_with_the_providers_reason() {
    let auth = Arc::new(OpenRouterAuth::new());
    let (_, fetch) = exchange_stub(403, json!({ "error": { "message": "Invalid code or code_verifier" } }));
    let started = start(&auth, fetch).await;
    let url = started.callback_with("stale", Some(&started.state()));
    let visited = tokio::spawn(async move { get(&url).await });
    let reason = message(started.result().await);
    assert_eq!(reason, t!("errors.signInExchange", detail = "Invalid code or code_verifier"));
    assert!(reason.contains("Invalid code or code_verifier"));
    assert!(visited.await.unwrap().unwrap().body.contains(&t!("auth.pageFailedTitle")));
}

#[tokio::test]
async fn an_accepted_exchange_without_a_key_fails() {
    let auth = Arc::new(OpenRouterAuth::new());
    let (_, fetch) = exchange_stub(200, json!({}));
    let started = start(&auth, fetch).await;
    let url = started.callback_with("c", Some(&started.state()));
    let visited = tokio::spawn(async move { get(&url).await });
    assert_eq!(message(started.result().await), t!("errors.signInExchange", detail = "no key in the response"));
    assert_eq!(visited.await.unwrap().unwrap().status, 200);
}

#[tokio::test]
async fn an_exchange_that_cannot_be_made_fails_with_the_networks_message() {
    let auth = Arc::new(OpenRouterAuth::new());
    // Nothing answers
    let fetch = fetch_fn(|_request: Request| async { Err(FetchError::Network("no route to host".into())) });
    let started = start(&auth, fetch).await;
    let url = started.callback_with("c", Some(&started.state()));
    assert_eq!(get(&url).await.unwrap().status, 200);
    assert_eq!(message(started.result().await), "no route to host");
}

#[tokio::test]
async fn a_refusal_that_is_not_json_is_reported_by_its_status() {
    let auth = Arc::new(OpenRouterAuth::new());
    let fetch = fetch_fn(|_request: Request| async { Ok(Response::text(502, "<html>Bad Gateway</html>")) });
    let started = start(&auth, fetch).await;
    let url = started.callback_with("c", Some(&started.state()));
    assert_eq!(get(&url).await.unwrap().status, 200);
    assert_eq!(message(started.result().await), t!("errors.signInExchange", detail = "HTTP 502"));
}

#[tokio::test]
async fn a_reason_of_any_length_is_cut_to_200_whole_characters() {
    let auth = Arc::new(OpenRouterAuth::new());
    let (_, fetch) = exchange_stub(400, json!({ "message": "語".repeat(500) }));
    let started = start(&auth, fetch).await;
    let url = started.callback_with("c", Some(&started.state()));
    assert_eq!(get(&url).await.unwrap().status, 200);
    assert_eq!(message(started.result().await), t!("errors.signInExchange", detail = "語".repeat(200)));
}
