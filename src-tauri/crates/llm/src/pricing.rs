//! What a model costs: [`Pricing`], and the table of prices that ships with the app.
//!
//! Where the price in a model list comes from depends on the provider:
//!
//! - OpenRouter and NanoGPT name prices in their own model lists (`catalog.rs` reads them). A
//!   model they name no price for has none.
//! - Anthropic, OpenAI and Gemini name none. Their models are priced from OpenRouter's public
//!   list, used as a reference (`reference_prices.rs`); where that list could not be fetched or
//!   does not have the model, from the table here, [`STATIC_MODEL_PRICING`], which needs no
//!   network.
//!
//! The page multiplies these prices by token counts to show what a reply cost. They are list
//! prices: an estimate, not a bill.

use crate::js_compat::number_value;
use serde::ser::SerializeStruct;
use serde::{Deserialize, Serialize, Serializer};

/// List prices in USD per million tokens. The page takes it as `{inPerM, outPerM}`.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
pub struct Pricing {
    /// What a million tokens of prompt cost.
    #[serde(rename = "inPerM")]
    pub in_per_m: f64,
    /// What a million tokens of reply cost.
    #[serde(rename = "outPerM")]
    pub out_per_m: f64,
}

impl Serialize for Pricing {
    /// `{"inPerM": 5, "outPerM": 25}`: a whole price is written without a ".0".
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut out = serializer.serialize_struct("Pricing", 2)?;
        out.serialize_field("inPerM", &number_value(self.in_per_m))?;
        out.serialize_field("outPerM", &number_value(self.out_per_m))?;
        out.end()
    }
}

const fn price(in_per_m: f64, out_per_m: f64) -> Pricing {
    Pricing { in_per_m, out_per_m }
}

/// List prices in USD per million tokens, per provider, for the providers whose model list
/// names no prices (Anthropic, OpenAI, Gemini). Matched by exact model id first, then longest
/// key prefix, so dated ids like "claude-sonnet-4-6-20251114" or preview suffixes still
/// resolve ([`lookup_model_pricing`]). Approximate list prices as of early 2026; cost estimates
/// are heuristics, not billing.
pub const STATIC_MODEL_PRICING: &[(&str, &[(&str, Pricing)])] = &[
    (
        "claude",
        &[
            ("claude-fable-5", price(10.0, 50.0)),
            ("claude-mythos-5", price(10.0, 50.0)),
            ("claude-opus-5", price(5.0, 25.0)),
            ("claude-opus-4-8", price(5.0, 25.0)),
            ("claude-opus-4-7", price(5.0, 25.0)),
            ("claude-opus-4-6", price(5.0, 25.0)),
            ("claude-opus-4-5", price(5.0, 25.0)),
            ("claude-opus-4-1", price(15.0, 75.0)),
            ("claude-opus-4-2025", price(15.0, 75.0)),
            ("claude-sonnet-5", price(3.0, 15.0)),
            ("claude-sonnet-4", price(3.0, 15.0)),
            // Haiku 5.5 is tiered: this is the rate for prompts up to 100,000 tokens
            // (longer prompts cost five times as much)
            ("claude-haiku-5-5", price(0.1, 0.5)),
            ("claude-haiku-4-5", price(1.0, 5.0)),
            ("claude-3-5-haiku", price(0.8, 4.0)),
            ("claude-3-haiku", price(0.25, 1.25)),
        ],
    ),
    (
        "openai",
        &[
            ("gpt-5.1", price(1.25, 10.0)),
            ("gpt-5-mini", price(0.25, 2.0)),
            ("gpt-5-nano", price(0.05, 0.4)),
            ("gpt-5", price(1.25, 10.0)),
            ("gpt-4o-mini", price(0.15, 0.6)),
            ("gpt-4o", price(2.5, 10.0)),
            ("chatgpt-4o-latest", price(5.0, 15.0)),
            ("gpt-4.1-mini", price(0.4, 1.6)),
            ("gpt-4.1-nano", price(0.1, 0.4)),
            ("gpt-4.1", price(2.0, 8.0)),
            ("gpt-4-turbo", price(10.0, 30.0)),
            ("o3-mini", price(1.1, 4.4)),
            ("o3", price(2.0, 8.0)),
            ("o4-mini", price(1.1, 4.4)),
        ],
    ),
    (
        "gemini",
        &[
            ("gemini-3.1-pro", price(2.0, 12.0)),
            ("gemini-3-pro", price(2.0, 12.0)),
            ("gemini-2.5-pro", price(1.25, 10.0)),
            ("gemini-2.5-flash-lite", price(0.1, 0.4)),
            ("gemini-2.5-flash", price(0.3, 2.5)),
            ("gemini-2.0-flash", price(0.1, 0.4)),
        ],
    ),
];

/// The price of a model in [`STATIC_MODEL_PRICING`], or `None` when the table has none for it.
/// Exact id, then longest prefix.
pub fn lookup_model_pricing(provider: &str, model_id: &str) -> Option<Pricing> {
    let (_, table) = STATIC_MODEL_PRICING.iter().find(|(id, _)| *id == provider)?;
    if model_id.is_empty() {
        return None;
    }
    if let Some((_, pricing)) = table.iter().find(|(key, _)| *key == model_id) {
        return Some(*pricing);
    }
    let mut best: Option<&(&str, Pricing)> = None;
    for entry in *table {
        if model_id.starts_with(entry.0) && best.is_none_or(|b| entry.0.len() > b.0.len()) {
            best = Some(entry);
        }
    }
    best.map(|(_, pricing)| *pricing)
}
