//! A provider's model list (`src/catalog.rs`): where it is asked for, how its entries are read,
//! and what happens when it cannot be fetched. The lists that ship with the app are in
//! `fallback_models.rs`; where the prices come from is in `reference_prices.rs`.

use crate::support::{BASE, Server, config, every_provider};
use openchat_core::http::{FetchError, Response};
use openchat_llm::{LlmError, LlmErrorKind, ModelInfo, Pricing, fallback_model_ids, is_key_rejection, lookup_model_pricing};
use serde_json::{Value, json};
use std::time::Duration;

fn ids(models: &[ModelInfo]) -> Vec<&str> {
    models.iter().map(|m| m.id.as_str()).collect()
}

// --- When the list cannot be fetched -----------------------------------------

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
async fn list_models_reports_a_rejected_key_instead_of_falling_back() {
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
}

#[tokio::test]
async fn list_models_falls_back_to_the_static_list_on_a_server_error() {
    // Any failure but a rejected key is the static list
    let server = Server::answering(|_| Response::text(500, "down"));
    let models = server.llm.list_models(&config(json!({ "provider": "gemini" }))).await.unwrap();
    assert_eq!(ids(&models), fallback_model_ids("gemini"));
}

#[tokio::test(start_paused = true)]
async fn a_model_list_that_never_answers_is_given_up_on_after_fifteen_seconds() {
    // A list that never answers: fifteen seconds, then the static one
    let hung = Server::answering(|_| Response::stream(200, futures_util::stream::pending()));
    let started = tokio::time::Instant::now();
    let models = hung.llm.list_models(&config(json!({ "provider": "nanogpt" }))).await.unwrap();
    assert_eq!(ids(&models), fallback_model_ids("nanogpt"));
    assert_eq!(started.elapsed(), Duration::from_secs(15));
}

#[test]
fn a_rejected_key_is_recognized_per_provider_including_the_gemini_400() {
    let failed = |status: u16, body: &str| LlmError::new("x").with_status(status).with_body(body);
    assert!(is_key_rejection("openai", &failed(401, "")));
    assert!(is_key_rejection("claude", &failed(403, "")));
    assert!(is_key_rejection("gemini", &failed(400, "API key not valid. Please pass a valid API key.")));
    // Any other 400, and a 400 from another provider, is not a key problem
    assert!(!is_key_rejection("gemini", &failed(400, "Invalid page size")));
    assert!(!is_key_rejection("openai", &failed(400, "API key not valid")));
    assert!(!is_key_rejection("gemini", &failed(500, "")));
    assert!(!is_key_rejection("gemini", &LlmError::network("network")));
}

// --- Each provider's list ----------------------------------------------------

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
    // Sorted by id, and in the shape the page takes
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
async fn a_negative_price_in_openrouters_list_means_no_price() {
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
    // The reference list cannot be fetched here: the prices are the built-in table's
    let listing = |catalog: Value| {
        Server::answering(move |seen| if seen.url().starts_with(BASE) { Response::json(200, &catalog) } else { Response::text(500, "") })
    };
    let server = listing(json!({
        "models": [
            { "name": "models/gemini-2.5-pro", "displayName": "Gemini 2.5 Pro", "inputTokenLimit": 1048576, "supportedGenerationMethods": ["generateContent"] },
            { "name": "models/embedding-001", "supportedGenerationMethods": ["embedContent"] },
            { "name": "models/some-unpriced-model", "supportedGenerationMethods": ["generateContent"] },
        ],
    }));
    let models = server.llm.list_models(&config(json!({ "provider": "gemini" }))).await.unwrap();
    assert_eq!(ids(&models), ["gemini-2.5-pro", "some-unpriced-model"]);
    assert_eq!(models[0].pricing, lookup_model_pricing("gemini", "gemini-2.5-pro"));
    assert!(models[0].pricing.is_some());
    assert_eq!(models[0].context, 1048576);
    assert_eq!(models[0].name, "Gemini 2.5 Pro");
    assert_eq!(models[1].pricing, None);
    assert_eq!(models[1].name, "models/some-unpriced-model");
    // A document without a list of models is an empty list
    assert!(listing(Value::Null).llm.list_models(&config(json!({ "provider": "gemini" }))).await.unwrap().is_empty());
}

/// A stand-in with OpenRouter's public list (one OpenAI model), Anthropic's list and OpenAI's.
pub fn openrouter_anthropic_and_openai_lists() -> Server {
    Server::answering(|seen| {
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
    })
}

#[tokio::test]
async fn claudes_model_list_reports_its_own_context_window_and_display_name() {
    let server = openrouter_anthropic_and_openai_lists();
    let claude = server.llm.list_models(&json!({ "provider": "claude", "apiKey": "k", "baseURL": "" })).await.unwrap();
    assert_eq!(claude[0].context, 1000000);
    assert_eq!(claude[0].name, "Claude Sonnet 5.5");
    let asked = server.all().into_iter().find(|seen| seen.url().contains("anthropic")).unwrap();
    assert_eq!(asked.url(), "https://api.anthropic.com/v1/models?limit=100");
    assert_eq!((asked.header("x-api-key"), asked.header("anthropic-version")), (Some("k"), Some("2023-06-01")));
}

#[tokio::test]
async fn openais_model_list_holds_its_chat_models_with_window_and_price_from_the_reference_list() {
    let server = openrouter_anthropic_and_openai_lists();
    let openai = server.llm.list_models(&json!({ "provider": "openai", "apiKey": "k", "baseURL": "" })).await.unwrap();
    assert_eq!(ids(&openai), ["gpt-4o"]);
    assert_eq!(openai[0].context, 128000);
    // The price is the reference list's too
    assert_eq!(openai[0].pricing, Some(Pricing { in_per_m: 2.5, out_per_m: 10.0 }));
}

// --- The list as the page gets it --------------------------------------------

#[tokio::test]
async fn model_lists_are_sorted_with_punctuation_ahead_of_digits_and_case_only_as_a_tie_break() {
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

#[test]
fn a_model_reaches_the_page_as_id_name_context_image_output_and_pricing() {
    let model = ModelInfo { id: "m".into(), name: "M".into(), context: json!(8000), image_output: false, pricing: None };
    assert_eq!(serde_json::to_string(&model).unwrap(), r#"{"id":"m","name":"M","context":8000,"imageOutput":false,"pricing":null}"#);
}

#[tokio::test]
async fn a_model_list_can_be_fetched_on_another_task() {
    // The app spawns every request: the future has to be Send
    let server = every_provider();
    let listing = server.llm.clone();
    let listed = tokio::spawn(async move { listing.list_models(&config(json!({ "provider": "novelai" }))).await });
    assert_eq!(listed.await.unwrap().unwrap().len(), 8);
}

#[tokio::test]
async fn local_list_models_keeps_arbitrary_ids_reads_server_context_fields_and_surfaces_connection_failures() {
    let server = Server::answering(|_| {
        Response::json(
            200,
            &json!({ "data": [
                { "id": "llama3.3:latest", "meta": { "n_ctx_train": 131072 } },
                { "id": "Qwen/Qwen2.5-32B-Instruct", "max_model_len": 32768 },
                { "id": "mistral-nemo", "max_context_length": 128000 },
            ]}),
        )
    });
    let models = server.llm.list_models(&json!({ "provider": "local", "apiKey": "", "baseURL": BASE })).await.unwrap();
    assert_eq!(ids(&models), ["llama3.3:latest", "mistral-nemo", "Qwen/Qwen2.5-32B-Instruct"]);
    assert_eq!(models[0].context, 131072);
    assert_eq!(models[1].context, 128000);
    assert_eq!(models[2].context, 32768);
    assert_eq!(server.last().header("authorization"), None);

    // An unreachable local server reports the connection error instead of pretending 0 models exist
    let offline = Server::new(|_| Err(FetchError::Network("connection refused".to_owned())));
    let local_cfg = json!({ "provider": "local", "apiKey": "", "baseURL": "http://127.0.0.1:11434/v1" });
    let err = offline.llm.list_models(&local_cfg).await.unwrap_err();
    assert_eq!(err.kind, LlmErrorKind::Network);

    // A reachable server that lacks GET /models (404) falls back to an empty list so manual entry works
    let no_listing = Server::answering(|_| Response::text(404, "not found"));
    let empty = no_listing.llm.list_models(&json!({ "provider": "local", "apiKey": "", "baseURL": BASE })).await.unwrap();
    assert!(empty.is_empty());
}
