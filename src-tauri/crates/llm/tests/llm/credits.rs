//! The balance of an account (`src/credits.rs`): OpenRouter's in USD, NovelAI's in Anlas.

use crate::support::{BASE, Server, config, every_provider};
use openchat_core::http::Response;
use openchat_llm::LlmErrorKind;
use serde_json::{Value, json};

/// A stand-in that knows OpenRouter's balance endpoint and nothing else.
fn openrouter_with_a_balance() -> Server {
    Server::answering(|seen| {
        if seen.url() == format!("{BASE}/credits") {
            Response::json(200, &json!({ "data": { "total_credits": 25, "total_usage": 4.5 } }))
        } else {
            Response::text(404, "")
        }
    })
}

#[tokio::test]
async fn get_credits_returns_remaining_balance_from_openrouter() {
    let server = openrouter_with_a_balance();
    let credits = server.llm.get_credits(&config(json!({}))).await.unwrap();
    assert_eq!(credits, json!({ "total": 25, "used": 4.5, "remaining": 20.5 }));
    assert_eq!(credits.to_string(), r#"{"total":25,"used":4.5,"remaining":20.5}"#);
    assert_eq!(server.last().header("authorization"), Some("Bearer test-key"));
    assert_eq!(server.requests(), 1);
}

#[tokio::test]
async fn get_credits_is_null_and_asks_nothing_without_a_balance_endpoint_or_without_a_key() {
    let server = openrouter_with_a_balance();
    // Non-OpenRouter providers have no balance endpoint
    assert_eq!(server.llm.get_credits(&config(json!({ "provider": "nanogpt" }))).await.unwrap(), Value::Null);
    // Nor is there a balance to ask for without a key
    assert_eq!(server.llm.get_credits(&config(json!({ "apiKey": "" }))).await.unwrap(), Value::Null);
    assert_eq!(server.requests(), 0);
}

#[tokio::test]
async fn get_credits_failure_names_the_status() {
    let server = openrouter_with_a_balance();
    // A failure says so, with the status
    let err = server.llm.get_credits(&config(json!({ "baseURL": format!("{BASE}/elsewhere") }))).await.unwrap_err();
    assert_eq!((err.message.as_str(), err.status), ("Could not fetch credits (HTTP 404)", 404));
}

#[tokio::test]
async fn novelai_credits_are_the_anlas_left_of_the_subscription_plus_the_purchased_ones() {
    let server = every_provider();
    let credits = server.llm.get_credits(&config(json!({ "provider": "novelai" }))).await.unwrap();
    assert_eq!(credits, json!({ "unit": "anlas", "remaining": 13267 }));
    assert_eq!(credits.to_string(), r#"{"unit":"anlas","remaining":13267}"#);
}

#[tokio::test]
async fn novelai_credits_flag_a_rejected_key() {
    let server = every_provider();
    let err = server.llm.get_credits(&config(json!({ "provider": "novelai", "apiKey": "wrong" }))).await.unwrap_err();
    assert_eq!((err.kind, err.status), (LlmErrorKind::Provider, 401));
    assert!(err.message.contains("NovelAI rejected the API key"), "{}", err.message);
}
