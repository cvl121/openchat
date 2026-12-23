//! The table of prices that ships with the app, and how a price is written (`src/pricing.rs`).

use openchat_llm::{Pricing, STATIC_MODEL_PRICING, lookup_model_pricing};

fn price(in_per_m: f64, out_per_m: f64) -> Option<Pricing> {
    Some(Pricing { in_per_m, out_per_m })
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
fn the_built_in_table_prices_the_three_providers_whose_lists_name_no_prices() {
    let providers: Vec<&str> = STATIC_MODEL_PRICING.iter().map(|(id, _)| *id).collect();
    assert_eq!(providers, ["claude", "openai", "gemini"]);
}

#[test]
fn a_whole_price_reaches_the_page_without_a_fraction() {
    assert_eq!(serde_json::to_string(&price(5.0, 25.0)).unwrap(), r#"{"inPerM":5,"outPerM":25}"#);
    assert_eq!(serde_json::to_string(&price(0.25, 1.25)).unwrap(), r#"{"inPerM":0.25,"outPerM":1.25}"#);
}
