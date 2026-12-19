//! Model lists, balances and the connection test.

use crate::support::{BASE, Server, config, start_mock_server};
use openchat_core::http::{FetchError, Response};
use openchat_llm::{Llm, LlmErrorKind, Pricing, build_live_pricing_index, fallback_model_ids, lookup_live_context, lookup_model_pricing};
use serde_json::{Value, json};
use std::time::Duration;

fn ids(models: &[openchat_llm::ModelInfo]) -> Vec<&str> {
    models.iter().map(|m| m.id.as_str()).collect()
}

#[tokio::test]
async fn list_models_falls_back_to_static_list_when_unreachable() {
    // Nothing listens anywhere
    let server = Server::new(|_| Err(FetchError::Network("connection refused".to_owned())));
    let models = server.llm.list_models(&json!({ "provider": "claude", "apiKey": "", "baseURL": "http://127.0.0.1:1" })).await.unwrap();
    assert_eq!(ids(&models), fallback_model_ids("claude"));
    // Priced from the table that ships with the app
    assert_eq!(models[0].pricing, lookup_model_pricing("claude", "claude-opus-5-5"));
    assert_eq!(models[0].context, Value::Null);
    assert_eq!(server.all().iter().map(|seen| seen.url().to_owned()).filter(|url| url.starts_with("http://127.0.0.1:1")).count(), 1);
}

#[tokio::test]
async fn list_models_surfaces_auth_errors_instead_of_falling_back() {
    let server = Server::answering(|_| Response::json(401, &json!({ "error": { "message": "bad key" } })));
    let err = server.llm.list_models(&config(json!({}))).await.unwrap_err();
    assert!(err.message.contains("rejected the API key"), "{}", err.message);
    assert_eq!(err.message, "OpenRouter rejected the API key (HTTP 401) — check it in Settings → API");
    assert_eq!((err.kind, err.status), (LlmErrorKind::Provider, 401));

    // Gemini says it with a 400
    let server = Server::answering(|seen| {
        if seen.url().starts_with(BASE) {
            Response::json(400, &json!([{ "error": { "message": "API key not valid. Please pass a valid API key." } }]))
        } else {
            Response::text(500, "")
        }
    });
    let err = server.llm.list_models(&config(json!({ "provider": "gemini" }))).await.unwrap_err();
    assert_eq!(err.message, "Google Gemini rejected the API key (HTTP 400) — check it in Settings → API");
    // Any other failure is the static list
    let server = Server::answering(|_| Response::text(500, "down"));
    let models = server.llm.list_models(&config(json!({ "provider": "gemini" }))).await.unwrap();
    assert_eq!(ids(&models), fallback_model_ids("gemini"));
}

#[tokio::test]
async fn get_credits_returns_remaining_balance_from_openrouter() {
    let server = Server::answering(|seen| {
        if seen.url() == format!("{BASE}/credits") {
            Response::json(200, &json!({ "data": { "total_credits": 25, "total_usage": 4.5 } }))
        } else {
            Response::text(404, "")
        }
    });
    let credits = server.llm.get_credits(&config(json!({}))).await.unwrap();
    assert_eq!(credits, json!({ "total": 25, "used": 4.5, "remaining": 20.5 }));
    assert_eq!(credits.to_string(), r#"{"total":25,"used":4.5,"remaining":20.5}"#);
    assert_eq!(server.last().header("authorization"), Some("Bearer test-key"));
    // Non-OpenRouter providers have no balance endpoint
    assert_eq!(server.llm.get_credits(&config(json!({ "provider": "nanogpt" }))).await.unwrap(), Value::Null);
    // Nor is there a balance to ask for without a key
    assert_eq!(server.llm.get_credits(&config(json!({ "apiKey": "" }))).await.unwrap(), Value::Null);
    assert_eq!(server.requests(), 1);
    // A failure says so, with the status
    let err = server.llm.get_credits(&config(json!({ "baseURL": format!("{BASE}/elsewhere") }))).await.unwrap_err();
    assert_eq!((err.message.as_str(), err.status), ("Could not fetch credits (HTTP 404)", 404));
}

#[tokio::test]
async fn list_models_flags_image_output_models_from_openrouter_metadata() {
    let server = Server::answering(|_| {
        Response::json(
            200,
            &json!({ "data": [
                { "id": "maker/text-model", "name": "Text", "context_length": 8000, "architecture": { "output_modalities": ["text"] } },
                { "id": "maker/image-model", "name": "Image", "context_length": 32000, "architecture": { "output_modalities": ["image", "text"] } },
            ]}),
        )
    });
    let models = server.llm.list_models(&config(json!({}))).await.unwrap();
    assert!(models.iter().find(|m| m.id == "maker/image-model").unwrap().image_output);
    assert!(!models.iter().find(|m| m.id == "maker/text-model").unwrap().image_output);
    // Sorted by id, and what the page receives is the JavaScript's shape
    assert_eq!(
        serde_json::to_string(&models).unwrap(),
        concat!(
            r#"[{"id":"maker/image-model","name":"Image","context":32000,"imageOutput":true,"pricing":null},"#,
            r#"{"id":"maker/text-model","name":"Text","context":8000,"imageOutput":false,"pricing":null}]"#
        )
    );
    let seen = server.last();
    assert_eq!((seen.url(), seen.header("authorization")), (format!("{BASE}/models").as_str(), Some("Bearer test-key")));
}

#[tokio::test]
async fn nanogpt_list_models_requests_the_detailed_catalog_and_maps_its_fields() {
    let server = Server::answering(|_| {
        Response::json(
            200,
            &json!({ "data": [
                {
                    "id": "anthropic/claude-sonnet-5",
                    "name": "Claude Sonnet 5",
                    "context_length": 1000000,
                    "architecture": { "output_modalities": ["text"] },
                    "pricing": { "prompt": 2, "completion": 10, "currency": "USD", "unit": "per_million_tokens" },
                },
                { "id": "bare-model" }, // basic (non-detailed) entry shape
            ]}),
        )
    });
    let models = server.llm.list_models(&config(json!({ "provider": "nanogpt" }))).await.unwrap();
    assert_eq!(server.last().url(), format!("{BASE}/models?detailed=true"));
    let sonnet = models.iter().find(|m| m.id == "anthropic/claude-sonnet-5").unwrap();
    assert_eq!(sonnet.name, "Claude Sonnet 5");
    assert_eq!(sonnet.context, 1000000);
    assert!(!sonnet.image_output);
    assert_eq!(sonnet.pricing, Some(Pricing { in_per_m: 2.0, out_per_m: 10.0 }));
    let bare = models.iter().find(|m| m.id == "bare-model").unwrap();
    assert_eq!(bare.name, "bare-model");
    assert_eq!(bare.pricing, None);
    assert_eq!(bare.context, Value::Null);
}

#[tokio::test]
async fn gemini_catalog_entries_carry_reference_pricing() {
    let llm = Llm::new(openchat_core::http::fetch_fn(|_| async { Err(FetchError::Network("unused".to_owned())) }));
    let models = llm.map_gemini_models(&json!({
        "models": [
            { "name": "models/gemini-2.5-pro", "displayName": "Gemini 2.5 Pro", "inputTokenLimit": 1048576, "supportedGenerationMethods": ["generateContent"] },
            { "name": "models/embedding-001", "supportedGenerationMethods": ["embedContent"] },
            { "name": "models/some-unpriced-model", "supportedGenerationMethods": ["generateContent"] },
        ],
    }));
    assert_eq!(ids(&models), ["gemini-2.5-pro", "some-unpriced-model"]);
    assert_eq!(models[0].pricing, lookup_model_pricing("gemini", "gemini-2.5-pro"));
    assert!(models[0].pricing.is_some());
    assert_eq!(models[0].context, 1048576);
    assert_eq!(models[0].name, "Gemini 2.5 Pro");
    assert_eq!(models[1].pricing, None);
    assert_eq!(models[1].name, "models/some-unpriced-model");
    assert!(llm.map_gemini_models(&Value::Null).is_empty());
}

#[tokio::test]
async fn model_lists_claude_reports_its_own_context_window_openai_takes_it_from_the_catalog() {
    let index = build_live_pricing_index(
        &serde_json::from_value::<Vec<_>>(
            json!([{ "id": "openai/gpt-4o", "context": 128000, "pricing": { "inPerM": 2.5, "outPerM": 10 } }]),
        )
        .unwrap(),
    );
    assert_eq!(lookup_live_context(Some(&index), "openai", "gpt-4o"), Some(json!(128000)));
    assert_eq!(lookup_live_context(Some(&index), "openai", "gpt-unknown"), None);
    let server = Server::answering(|seen| {
        let target = seen.url();
        if target.starts_with("https://openrouter.ai") {
            return Response::json(
                200,
                &json!({ "data": [{ "id": "openai/gpt-4o", "context_length": 128000, "pricing": { "prompt": "0.0000025", "completion": "0.00001" } }] }),
            );
        }
        if target.contains("anthropic") {
            return Response::json(
                200,
                &json!({ "data": [{ "id": "claude-sonnet-5-5", "display_name": "Claude Sonnet 5.5", "max_input_tokens": 1000000 }] }),
            );
        }
        Response::json(
            200,
            &json!({ "data": [{ "id": "gpt-4o" }, { "id": "gpt-4o-realtime-preview" }, { "id": "text-embedding-3-small" }] }),
        )
    });
    let claude = server.llm.list_models(&json!({ "provider": "claude", "apiKey": "k", "baseURL": "" })).await.unwrap();
    assert_eq!(claude[0].context, 1000000);
    assert_eq!(claude[0].name, "Claude Sonnet 5.5");
    let asked = server.all().into_iter().find(|seen| seen.url().contains("anthropic")).unwrap();
    assert_eq!(asked.url(), "https://api.anthropic.com/v1/models?limit=100");
    assert_eq!((asked.header("x-api-key"), asked.header("anthropic-version")), (Some("k"), Some("2023-06-01")));
    let openai = server.llm.list_models(&json!({ "provider": "openai", "apiKey": "k", "baseURL": "" })).await.unwrap();
    assert_eq!(ids(&openai), ["gpt-4o"]);
    assert_eq!(openai[0].context, 128000);
    // The price is the live catalog's too
    assert_eq!(openai[0].pricing, Some(Pricing { in_per_m: 2.5, out_per_m: 10.0 }));
    // The public catalog was fetched once for the two lists, without a key
    let catalog: Vec<_> = server.all().into_iter().filter(|seen| seen.url().starts_with("https://openrouter.ai")).collect();
    assert_eq!(catalog.len(), 1);
    assert_eq!((catalog[0].url(), catalog[0].header("authorization")), ("https://openrouter.ai/api/v1/models", None));
}

#[tokio::test]
async fn openrouter_negative_pricing_becomes_null() {
    let server = Server::answering(|_| {
        Response::json(
            200,
            &json!({
                "data": [
                    { "id": "openrouter/auto", "name": "Auto", "pricing": { "prompt": "-1", "completion": "-1" } },
                    { "id": "openai/gpt-4o", "name": "GPT-4o", "pricing": { "prompt": "0.0000025", "completion": "0.00001" } },
                ],
            }),
        )
    });
    let models = server.llm.list_models(&json!({ "provider": "openrouter", "apiKey": "k" })).await.unwrap();
    assert_eq!(models.iter().find(|m| m.id == "openrouter/auto").unwrap().pricing, None);
    assert_eq!(models.iter().find(|m| m.id == "openai/gpt-4o").unwrap().pricing, Some(Pricing { in_per_m: 2.5, out_per_m: 10.0 }));
    assert_eq!(server.last().url(), "https://openrouter.ai/api/v1/models");
}

// --- Not in the JavaScript tests --------------------------------------------

#[tokio::test]
async fn model_lists_are_in_the_order_locale_compare_put_them_in() {
    let server = Server::answering(|_| {
        let ids =
            ["vendor/model2", "vendor/model:free", "Vendor/alpha", "vendor/model", "vendor/Beta", "vendor/model-mini", "vendor/alpha"];
        Response::json(200, &json!({ "data": ids.map(|id| json!({ "id": id })) }))
    });
    let models = server.llm.list_models(&config(json!({}))).await.unwrap();
    // Punctuation ahead of digits, case only as a tie-break: not the order of the bytes
    assert_eq!(
        ids(&models),
        ["vendor/alpha", "Vendor/alpha", "vendor/Beta", "vendor/model", "vendor/model-mini", "vendor/model:free", "vendor/model2"]
    );
}

#[tokio::test(start_paused = true)]
async fn the_live_catalog_is_downloaded_once_for_lists_asked_for_together_and_kept_for_six_hours() {
    let server = Server::answering(|seen| {
        if seen.url().starts_with("https://openrouter.ai") {
            return Response::json(
                200,
                &json!({ "data": [{ "id": "openai/gpt-4o", "context_length": 128000, "pricing": { "prompt": "0.000003", "completion": "0.00001" } }] }),
            );
        }
        Response::json(200, &json!({ "data": [{ "id": "gpt-4o" }] }))
    });
    let catalog_fetches = || server.all().iter().filter(|seen| seen.url().starts_with("https://openrouter.ai")).count();
    let openai = json!({ "provider": "openai", "apiKey": "k" });
    let (a, b) = tokio::join!(server.llm.list_models(&openai), server.llm.list_models(&openai));
    // Both lists carry the live price: neither was priced before the download landed
    assert_eq!(a.unwrap()[0].pricing, Some(Pricing { in_per_m: 3.0, out_per_m: 10.0 }));
    assert_eq!(b.unwrap()[0].pricing, Some(Pricing { in_per_m: 3.0, out_per_m: 10.0 }));
    assert_eq!(catalog_fetches(), 1);
    tokio::time::advance(Duration::from_secs(5 * 60 * 60)).await;
    server.llm.list_models(&openai).await.unwrap();
    assert_eq!(catalog_fetches(), 1);
    tokio::time::advance(Duration::from_secs(61 * 60)).await;
    server.llm.list_models(&openai).await.unwrap();
    assert_eq!(catalog_fetches(), 2);
    // OpenRouter's own list and NanoGPT's need no reference prices
    server.llm.list_models(&json!({ "provider": "nanogpt", "apiKey": "k" })).await.unwrap();
    assert_eq!(catalog_fetches(), 2);
}

#[tokio::test(start_paused = true)]
async fn a_catalog_that_cannot_be_fetched_is_left_alone_for_ten_minutes_and_a_hung_list_times_out() {
    let server = Server::new(|seen| {
        if seen.url().starts_with("https://openrouter.ai") {
            return Err(FetchError::Network("offline".to_owned()));
        }
        Ok(Response::json(200, &json!({ "data": [{ "id": "gpt-4o" }] })))
    });
    let catalog_fetches = || server.all().iter().filter(|seen| seen.url().starts_with("https://openrouter.ai")).count();
    let openai = json!({ "provider": "openai", "apiKey": "k" });
    let models = server.llm.list_models(&openai).await.unwrap();
    assert_eq!(models[0].pricing, lookup_model_pricing("openai", "gpt-4o"));
    server.llm.list_models(&openai).await.unwrap();
    assert_eq!(catalog_fetches(), 1);
    tokio::time::advance(Duration::from_secs(11 * 60)).await;
    server.llm.list_models(&openai).await.unwrap();
    assert_eq!(catalog_fetches(), 2);

    // A list that never answers: fifteen seconds, then the static one
    let hung = Server::answering(|_| Response::stream(200, futures_util::stream::pending()));
    let started = tokio::time::Instant::now();
    let models = hung.llm.list_models(&config(json!({ "provider": "nanogpt" }))).await.unwrap();
    assert_eq!(ids(&models), fallback_model_ids("nanogpt"));
    assert_eq!(started.elapsed(), Duration::from_secs(15));
}

#[tokio::test]
async fn the_connection_test_asks_for_two_letters_in_one_piece() {
    let server = start_mock_server();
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
