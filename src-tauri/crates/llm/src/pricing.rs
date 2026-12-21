//! What a model costs: a table that ships with the app, and the public
//! OpenRouter catalog where it could be fetched.

use crate::catalog::ModelInfo;
use crate::js::{number_value, parse_float, present, truthy};
use serde::ser::SerializeStruct;
use serde::{Deserialize, Serialize, Serializer};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Arc, RwLock};
use std::time::Duration;
use tokio::time::Instant;

/// List prices in USD per million tokens.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
pub struct Pricing {
    #[serde(rename = "inPerM")]
    pub in_per_m: f64,
    #[serde(rename = "outPerM")]
    pub out_per_m: f64,
}

impl Serialize for Pricing {
    /// `{"inPerM": 5, "outPerM": 25}`: whole prices without a ".0", as the page always got them.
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

/// Reference list prices in USD per million tokens, used for providers whose
/// model-list API doesn't report pricing (only OpenRouter does). Matched by
/// exact model id first, then longest key prefix, so dated ids like
/// "claude-sonnet-4-6-20251114" or preview suffixes still resolve. Approximate
/// list prices as of early 2026; cost estimates are heuristics, not billing.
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

/// Reference pricing for a model, or `None` when unknown. Exact id, then longest prefix.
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

// --- Live reference pricing from the public OpenRouter catalog --------------
// OpenRouter's /models endpoint is public (no key) and lists most major
// models with pass-through prices that track the providers' own list prices.
// Its "vendor/slug" ids are mapped onto the native providers so direct API
// users get current prices; the static table above is the offline fallback.
// Refreshed lazily when a model list is fetched, never on a timer.

const OPENROUTER_VENDOR_TO_PROVIDER: &[(&str, &str)] = &[("openai", "openai"), ("anthropic", "claude"), ("google", "gemini")];

/// The providers whose prices the OpenRouter catalog can stand in for.
pub(crate) fn is_live_priced(provider: &str) -> bool {
    OPENROUTER_VENDOR_TO_PROVIDER.iter().any(|(_, native)| *native == provider)
}

/// "claude-opus-4.8", "claude-opus-4-8", and dated snapshots share one key.
fn normalize_model_id(id: &str) -> String {
    let id = id.to_lowercase().replace('.', "-");
    let bytes = id.as_bytes();
    // A trailing "-" and eight digits: the date of a snapshot
    let dated = bytes.len() >= 9 && bytes[bytes.len() - 9] == b'-' && bytes[bytes.len() - 8..].iter().all(u8::is_ascii_digit);
    if dated { id[..id.len() - 9].to_owned() } else { id }
}

#[derive(Debug, Clone, PartialEq)]
struct LiveEntry {
    pricing: Pricing,
    context: Value,
    variant: bool,
}

/// "provider|normalized id" → price and context window, out of an OpenRouter model list.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LivePricingIndex {
    entries: HashMap<String, LiveEntry>,
}

impl LivePricingIndex {
    /// Whether the index has this "provider|normalized id" key.
    pub fn contains_key(&self, key: &str) -> bool {
        self.entries.contains_key(key)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    fn get(&self, provider: &str, model_id: &str) -> Option<&LiveEntry> {
        if model_id.is_empty() {
            return None;
        }
        self.entries.get(&format!("{provider}|{}", normalize_model_id(model_id)))
    }
}

/// Build the index from an OpenRouter model list. The context window rides
/// along: OpenAI's own model list reports none, and without one the app falls
/// back to its small manual context size for models that take hundreds of
/// thousands of tokens.
pub fn build_live_pricing_index(or_models: &[ModelInfo]) -> LivePricingIndex {
    let mut index = LivePricingIndex::default();
    for model in or_models {
        let Some(pricing) = model.pricing else { continue };
        let Some((vendor, slug)) = model.id.split_once('/') else { continue };
        let Some((_, provider)) = OPENROUTER_VENDOR_TO_PROVIDER.iter().find(|(id, _)| *id == vendor) else { continue };
        if slug.is_empty() {
            continue;
        }
        // Variants (":free", ":extended") only fill gaps; the base listing wins
        let variant = slug.contains(':');
        let base = slug.split(':').next().unwrap_or(slug);
        let key = format!("{provider}|{}", normalize_model_id(base));
        if index.entries.get(&key).is_none_or(|existing| existing.variant && !variant) {
            index.entries.insert(key, LiveEntry { pricing, context: model.context.clone(), variant });
        }
    }
    index
}

/// Pricing for a native provider/model from a live index, or `None`.
pub fn lookup_live_pricing(index: Option<&LivePricingIndex>, provider: &str, model_id: &str) -> Option<Pricing> {
    Some(index?.get(provider, model_id)?.pricing)
}

/// Context window for a native provider/model from a live index, or `None`.
pub fn lookup_live_context(index: Option<&LivePricingIndex>, provider: &str, model_id: &str) -> Option<Value> {
    present(Some(&index?.get(provider, model_id)?.context)).cloned()
}

/// A catalog's own price object ({prompt, completion}, as numbers or as
/// text), times `scale`, or `None` where it names no usable price.
pub(crate) fn parse_catalog_pricing(pricing: Option<&Value>, scale: f64) -> Option<Pricing> {
    let pricing = pricing.filter(|pricing| truthy(Some(pricing)))?;
    let raw = |key: &str| match present(pricing.get(key)) {
        None => 0.0,
        Some(Value::String(text)) if text.is_empty() => 0.0,
        Some(value) => parse_float(value),
    };
    let (raw_in, raw_out) = (raw("prompt"), raw("completion"));
    // Variable-priced router models (e.g. openrouter/auto) send "-1" sentinels
    if !raw_in.is_finite() || !raw_out.is_finite() || raw_in < 0.0 || raw_out < 0.0 {
        return None;
    }
    Some(Pricing { in_per_m: raw_in * scale, out_per_m: raw_out * scale })
}

pub(crate) const LIVE_PRICING_TTL: Duration = Duration::from_secs(6 * 60 * 60);
pub(crate) const LIVE_PRICING_RETRY: Duration = Duration::from_secs(10 * 60);

/// When the catalog was last fetched, and when fetching it last failed.
#[derive(Default)]
pub(crate) struct LiveClock {
    pub fetched_at: Option<Instant>,
    pub failed_at: Option<Instant>,
}

/// The live catalog one `Llm` keeps (the JavaScript kept it for the whole module).
#[derive(Default)]
pub(crate) struct LiveCatalog {
    index: RwLock<Option<Arc<LivePricingIndex>>>,
    /// Held for as long as a download runs: a caller that arrives meanwhile
    /// waits here for that same download.
    pub clock: tokio::sync::Mutex<LiveClock>,
}

impl LiveCatalog {
    pub fn index(&self) -> Option<Arc<LivePricingIndex>> {
        self.index.read().unwrap_or_else(|poisoned| poisoned.into_inner()).clone()
    }

    pub fn set_index(&self, index: LivePricingIndex) {
        *self.index.write().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(Arc::new(index));
    }

    pub fn context(&self, provider: &str, model_id: &str) -> Option<Value> {
        lookup_live_context(self.index().as_deref(), provider, model_id)
    }

    /// The live price where the catalog has one, the table's otherwise.
    pub fn pricing(&self, provider: &str, model_id: &str) -> Option<Pricing> {
        lookup_live_pricing(self.index().as_deref(), provider, model_id).or_else(|| lookup_model_pricing(provider, model_id))
    }
}
