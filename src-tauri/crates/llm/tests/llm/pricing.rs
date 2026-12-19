//! Prices, model-id rules and the static tables.

use openchat_core::shared::{chat_provider_ids, image_provider_ids, provider, providers};
use openchat_llm::{
    FALLBACK_MODELS, LlmError, ModelInfo, STATIC_MODEL_PRICING, build_live_pricing_index, fallback_model_ids, is_key_rejection,
    is_openai_chat_model, lookup_live_pricing, lookup_model_pricing,
};
use serde_json::json;

fn price(in_per_m: f64, out_per_m: f64) -> Option<openchat_llm::Pricing> {
    Some(openchat_llm::Pricing { in_per_m, out_per_m })
}

#[test]
fn live_pricing_index_vendor_mapping_id_normalization_variant_precedence() {
    let models: Vec<ModelInfo> = serde_json::from_value(json!([
        { "id": "anthropic/claude-opus-4.8", "pricing": { "inPerM": 5, "outPerM": 25 } },
        { "id": "openai/gpt-4o:extended", "pricing": { "inPerM": 9, "outPerM": 99 } },
        { "id": "openai/gpt-4o", "pricing": { "inPerM": 2.5, "outPerM": 10 } },
        { "id": "google/gemini-3.1-pro-preview", "pricing": { "inPerM": 2, "outPerM": 12 } },
        { "id": "mistralai/mistral-large", "pricing": { "inPerM": 2, "outPerM": 6 } }, // vendor not mapped to a native provider
        { "id": "deepseek/deepseek-chat", "pricing": null }, // catalog entry without pricing
    ]))
    .unwrap();
    let built = build_live_pricing_index(&models);
    let index = Some(&built);
    // OpenRouter's dotted version maps onto the native dashed id
    assert_eq!(lookup_live_pricing(index, "claude", "claude-opus-4-8"), price(5.0, 25.0));
    // Dated snapshots normalize onto the same key
    assert_eq!(lookup_live_pricing(index, "claude", "claude-opus-4-8-20260101"), price(5.0, 25.0));
    // The base listing wins over a ":variant" even when the variant came first
    assert_eq!(lookup_live_pricing(index, "openai", "gpt-4o"), price(2.5, 10.0));
    assert_eq!(lookup_live_pricing(index, "gemini", "gemini-3.1-pro-preview"), price(2.0, 12.0));
    // Unmapped vendors and priceless entries stay out of the index
    assert_eq!(lookup_live_pricing(index, "deepseek", "deepseek-chat"), None);
    assert!(!built.contains_key("kimi|mistral-large"));
    assert_eq!(built.len(), 3);
    assert_eq!(lookup_live_pricing(None, "openai", "gpt-4o"), None);
}

#[test]
fn lookup_model_pricing_exact_ids_dated_id_prefixes_and_longest_prefix_wins() {
    // Exact match
    assert_eq!(lookup_model_pricing("claude", "claude-sonnet-5"), price(3.0, 15.0));
    // Dated snapshot resolves via prefix
    assert_eq!(lookup_model_pricing("claude", "claude-haiku-4-5-20251001"), price(1.0, 5.0));
    // Longest prefix wins: opus-4-1 must not fall into the opus-4-x $5 tier
    assert_eq!(lookup_model_pricing("claude", "claude-opus-4-1-20250805").unwrap().in_per_m, 15.0);
    assert_eq!(lookup_model_pricing("claude", "claude-opus-4-8").unwrap().in_per_m, 5.0);
    // Gemini flash-lite must beat the shorter "gemini-2.5-flash" prefix
    assert_eq!(lookup_model_pricing("gemini", "gemini-2.5-flash-lite-preview").unwrap().in_per_m, 0.1);
    assert_eq!(lookup_model_pricing("gemini", "gemini-2.5-flash-preview-05-20").unwrap().in_per_m, 0.3);
    // Unknown model / provider without a table
    assert_eq!(lookup_model_pricing("openai", "some-experimental-model"), None);
    assert_eq!(lookup_model_pricing("nanogpt", "gpt-4o"), None);
    assert_eq!(lookup_model_pricing("openrouter", "openai/gpt-4o"), None);
    assert_eq!(lookup_model_pricing("claude", ""), None);
}

#[test]
fn prices_reach_the_page_as_javascript_wrote_them() {
    // A whole price has no ".0", and the table is the JavaScript one
    assert_eq!(serde_json::to_string(&price(5.0, 25.0)).unwrap(), r#"{"inPerM":5,"outPerM":25}"#);
    assert_eq!(serde_json::to_string(&price(0.25, 1.25)).unwrap(), r#"{"inPerM":0.25,"outPerM":1.25}"#);
    let providers: Vec<&str> = STATIC_MODEL_PRICING.iter().map(|(id, _)| *id).collect();
    assert_eq!(providers, ["claude", "openai", "gemini"]);
    let model = ModelInfo { id: "m".into(), name: "M".into(), context: json!(8000), image_output: false, pricing: None };
    assert_eq!(serde_json::to_string(&model).unwrap(), r#"{"id":"m","name":"M","context":8000,"imageOutput":false,"pricing":null}"#);
}

#[test]
fn default_models_point_at_gemini_3_1_pro() {
    assert_eq!(provider("openrouter").unwrap().default_model, "google/gemini-3.1-pro-preview");
    assert_eq!(provider("nanogpt").unwrap().default_model, "google/gemini-3.1-pro-preview");
    assert_eq!(provider("gemini").unwrap().default_model, "gemini-3.1-pro-preview");
}

#[test]
fn every_provider_is_hosted_keyed_and_covered_by_fallback_models() {
    // Key sets must match exactly: a fallback list for a removed provider is stale
    let mut known: Vec<&str> = providers().keys().map(String::as_str).collect();
    let mut covered: Vec<&str> = FALLBACK_MODELS.iter().map(|(id, _)| *id).collect();
    known.sort_unstable();
    covered.sort_unstable();
    assert_eq!(known, covered);
    for (id, row) in providers() {
        assert!(row.base_url.starts_with("https://"), "{id}");
        assert!(row.requires_key, "{id}");
        assert!(!fallback_model_ids(id).is_empty(), "no fallback models for {id}");
        assert!(fallback_model_ids(id).contains(&row.default_model.as_str()), "default model of {id} missing from fallbacks");
    }
}

#[test]
fn the_claude_fallback_list_holds_only_ids_that_are_still_served() {
    assert!(!fallback_model_ids("claude").iter().any(|id| id.starts_with("claude-3-5-")));
    assert!(fallback_model_ids("claude").contains(&"claude-opus-5-5"));
    assert!(fallback_model_ids("no-such-provider").is_empty());
}

#[test]
fn novelai_is_image_only_and_hidden_from_chat_providers_image_providers_include_it() {
    assert!(provider("novelai").unwrap().image_only);
    assert!(!chat_provider_ids().contains(&"novelai"));
    assert!(chat_provider_ids().contains(&"openrouter"));
    assert_eq!(image_provider_ids(), ["openrouter", "gemini", "novelai"]);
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

#[test]
fn openai_only_chat_models_are_listed() {
    for id in ["gpt-4o", "gpt-4o-mini", "gpt-4.1", "o3", "o4-mini", "gpt-5.1", "chatgpt-4o-latest", "gpt-4o-search-preview"] {
        assert!(is_openai_chat_model(id), "{id}");
    }
    for id in [
        "gpt-4o-realtime-preview",
        "gpt-4o-audio-preview",
        "gpt-4o-transcribe",
        "gpt-4o-mini-tts",
        "gpt-image-1",
        "gpt-3.5-turbo-instruct",
        "text-embedding-3-small",
        "whisper-1",
        "dall-e-3",
        "gpt-5-codex",
        "o3-pro",
        "o3-deep-research",
        "gpt-5-pro-2025-10-06",
    ] {
        assert!(!is_openai_chat_model(id), "{id}");
    }
}
