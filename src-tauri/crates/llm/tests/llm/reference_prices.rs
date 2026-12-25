//! The reference price list (`src/reference_prices.rs`): OpenRouter's public model list as the
//! source of prices and context windows for Anthropic, OpenAI and Gemini; what is taken from
//! it, and when it is fetched.

use crate::catalog::openrouter_anthropic_and_openai_lists;
use crate::support::Server;
use openchat_core::http::{FetchError, Response};
use openchat_llm::{
    ModelInfo, Pricing, build_reference_price_list, lookup_model_pricing, lookup_reference_context, lookup_reference_price,
};
use serde_json::json;
use std::time::Duration;

fn price(in_per_m: f64, out_per_m: f64) -> Option<Pricing> {
    Some(Pricing { in_per_m, out_per_m })
}

// --- What is taken from OpenRouter's list ------------------------------------

#[test]
fn the_reference_list_maps_vendors_to_providers_normalizes_ids_and_prefers_the_base_listing() {
    let models: Vec<ModelInfo> = serde_json::from_value(json!([
        { "id": "anthropic/claude-opus-4.8", "pricing": { "inPerM": 5, "outPerM": 25 } },
        { "id": "openai/gpt-4o:extended", "pricing": { "inPerM": 9, "outPerM": 99 } },
        { "id": "openai/gpt-4o", "pricing": { "inPerM": 2.5, "outPerM": 10 } },
        { "id": "openai/gpt-4.1", "context": 1047576, "pricing": { "inPerM": 2.0, "outPerM": 8.0 } },
        { "id": "google/gemini-3.1-pro-preview", "pricing": { "inPerM": 2, "outPerM": 12 } },
        { "id": "mistralai/mistral-large", "pricing": { "inPerM": 2, "outPerM": 6 } }, // vendor not mapped to a native provider
        { "id": "deepseek/deepseek-chat", "pricing": null }, // an entry without pricing
    ]))
    .unwrap();
    let built = build_reference_price_list(&models);
    let list = Some(&built);
    // OpenRouter's dotted version maps onto the native dashed id
    assert_eq!(lookup_reference_price(list, "claude", "claude-opus-4-8"), price(5.0, 25.0));
    // Dated snapshots normalize onto the same key
    assert_eq!(lookup_reference_price(list, "claude", "claude-opus-4-8-20260101"), price(5.0, 25.0));
    // The base listing wins over a ":variant" even when the variant came first
    assert_eq!(lookup_reference_price(list, "openai", "gpt-4o"), price(2.5, 10.0));
    // Hyphenated "-YYYY-MM-DD" OpenAI dated snapshots normalize onto the base listing too
    assert_eq!(lookup_reference_price(list, "openai", "gpt-4.1-2025-04-14"), price(2.0, 8.0));
    assert_eq!(lookup_reference_context(list, "openai", "gpt-4.1-2025-04-14"), Some(json!(1047576)));
    assert_eq!(lookup_reference_price(list, "gemini", "gemini-3.1-pro-preview"), price(2.0, 12.0));
    // Unmapped vendors and priceless entries stay out of the list
    assert_eq!(lookup_reference_price(list, "deepseek", "deepseek-chat"), None);
    assert!(!built.contains_key("kimi|mistral-large"));
    assert_eq!(built.len(), 4);
    assert_eq!(lookup_reference_price(None, "openai", "gpt-4o"), None);
}

#[test]
fn the_context_window_rides_along_with_the_price() {
    let list = build_reference_price_list(
        &serde_json::from_value::<Vec<_>>(
            json!([{ "id": "openai/gpt-4o", "context": 128000, "pricing": { "inPerM": 2.5, "outPerM": 10 } }]),
        )
        .unwrap(),
    );
    assert_eq!(lookup_reference_context(Some(&list), "openai", "gpt-4o"), Some(json!(128000)));
    assert_eq!(lookup_reference_context(Some(&list), "openai", "gpt-unknown"), None);
}

// --- When the list is fetched ------------------------------------------------

#[tokio::test]
async fn the_reference_list_is_fetched_once_for_two_providers_lists_and_without_a_key() {
    let server = openrouter_anthropic_and_openai_lists();
    server.llm.list_models(&json!({ "provider": "claude", "apiKey": "k", "baseURL": "" })).await.unwrap();
    server.llm.list_models(&json!({ "provider": "openai", "apiKey": "k", "baseURL": "" })).await.unwrap();
    // The public list was fetched once for the two lists, without a key
    let fetched: Vec<_> = server.all().into_iter().filter(|seen| seen.url().starts_with("https://openrouter.ai")).collect();
    assert_eq!(fetched.len(), 1);
    assert_eq!((fetched[0].url(), fetched[0].header("authorization")), ("https://openrouter.ai/api/v1/models", None));
}

#[tokio::test(start_paused = true)]
async fn the_reference_list_is_downloaded_once_for_lists_asked_for_together_and_kept_for_six_hours() {
    let server = Server::answering(|seen| {
        if seen.url().starts_with("https://openrouter.ai") {
            return Response::json(
                200,
                &json!({ "data": [{ "id": "openai/gpt-4o", "context_length": 128000, "pricing": { "prompt": "0.000003", "completion": "0.00001" } }] }),
            );
        }
        Response::json(200, &json!({ "data": [{ "id": "gpt-4o" }] }))
    });
    let reference_fetches = || server.all().iter().filter(|seen| seen.url().starts_with("https://openrouter.ai")).count();
    let openai = json!({ "provider": "openai", "apiKey": "k" });
    let (a, b) = tokio::join!(server.llm.list_models(&openai), server.llm.list_models(&openai));
    // Both lists carry the reference price: neither was priced before the download landed
    assert_eq!(a.unwrap()[0].pricing, Some(Pricing { in_per_m: 3.0, out_per_m: 10.0 }));
    assert_eq!(b.unwrap()[0].pricing, Some(Pricing { in_per_m: 3.0, out_per_m: 10.0 }));
    assert_eq!(reference_fetches(), 1);
    tokio::time::advance(Duration::from_secs(5 * 60 * 60)).await;
    server.llm.list_models(&openai).await.unwrap();
    assert_eq!(reference_fetches(), 1);
    tokio::time::advance(Duration::from_secs(61 * 60)).await;
    server.llm.list_models(&openai).await.unwrap();
    assert_eq!(reference_fetches(), 2);
    // OpenRouter's own list and NanoGPT's need no reference prices
    server.llm.list_models(&json!({ "provider": "nanogpt", "apiKey": "k" })).await.unwrap();
    assert_eq!(reference_fetches(), 2);
}

#[tokio::test(start_paused = true)]
async fn a_reference_list_that_cannot_be_fetched_is_left_alone_for_ten_minutes() {
    let server = Server::new(|seen| {
        if seen.url().starts_with("https://openrouter.ai") {
            return Err(FetchError::Network("offline".to_owned()));
        }
        Ok(Response::json(200, &json!({ "data": [{ "id": "gpt-4o" }] })))
    });
    let reference_fetches = || server.all().iter().filter(|seen| seen.url().starts_with("https://openrouter.ai")).count();
    let openai = json!({ "provider": "openai", "apiKey": "k" });
    let models = server.llm.list_models(&openai).await.unwrap();
    // Meanwhile the price is the built-in table's
    assert_eq!(models[0].pricing, lookup_model_pricing("openai", "gpt-4o"));
    server.llm.list_models(&openai).await.unwrap();
    assert_eq!(reference_fetches(), 1);
    tokio::time::advance(Duration::from_secs(11 * 60)).await;
    server.llm.list_models(&openai).await.unwrap();
    assert_eq!(reference_fetches(), 2);
}
