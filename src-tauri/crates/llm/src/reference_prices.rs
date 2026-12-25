//! The reference price list: current prices and context windows for the models of Anthropic,
//! OpenAI and Gemini, taken from OpenRouter's public model list.
//!
//! Those three providers' own model lists name no prices, and OpenAI's names no context window.
//! OpenRouter's `/models` endpoint is public (no key) and lists most major models with
//! pass-through prices that track the providers' own list prices. Its "vendor/slug" ids are
//! mapped onto the native providers, so a user of a direct API sees current prices; the table
//! in `pricing.rs` is the fallback when the list could not be fetched or lacks a model.
//!
//! What is here:
//!
//! - [`ReferencePriceList`]: the list as a lookup by provider and model id
//!   ([`build_reference_price_list`], [`lookup_reference_price`],
//!   [`lookup_reference_context`]). Pure data.
//! - `ReferencePrices`: the list one [`Llm`] keeps, with the time it was fetched.
//! - `Llm::refresh_reference_prices`: fetching it. That happens lazily when a model list is
//!   asked for (`catalog.rs`), never on a timer: at most once in `REFERENCE_PRICES_TTL`, and
//!   after a failure not again for `REFERENCE_PRICES_RETRY`.
//!
//! This module and `catalog.rs` use each other: the refresh fetches and reads OpenRouter's list
//! with the catalog's functions, and the catalog prices a provider's entries from the list.

use crate::Llm;
use crate::catalog::ModelInfo;
use crate::config::Config;
use crate::pricing::{Pricing, lookup_model_pricing};
use openchat_core::js_compat::present;
use openchat_core::sync::lock;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::time::Instant;

/// OpenRouter's name for a vendor, and the provider id the app knows that vendor's own API by.
const OPENROUTER_VENDOR_TO_PROVIDER: &[(&str, &str)] = &[("openai", "openai"), ("anthropic", "claude"), ("google", "gemini")];

/// The providers whose prices the reference list can stand in for.
pub(crate) fn has_reference_prices(provider: &str) -> bool {
    OPENROUTER_VENDOR_TO_PROVIDER.iter().any(|(_, native)| *native == provider)
}

/// "claude-opus-4.8", "claude-opus-4-8", and dated snapshots ("-YYYYMMDD" or "-YYYY-MM-DD") share one key.
fn normalize_model_id(id: &str) -> String {
    let id = id.to_lowercase().replace('.', "-");
    let b = id.as_bytes();
    // A trailing "-YYYY-MM-DD": OpenAI dated snapshots such as "gpt-4.1-2025-04-14"
    let hyphen_dated = b.len() >= 11
        && b[b.len() - 11] == b'-'
        && b[b.len() - 6] == b'-'
        && b[b.len() - 3] == b'-'
        && b[b.len() - 10..b.len() - 6].iter().all(u8::is_ascii_digit)
        && b[b.len() - 5..b.len() - 3].iter().all(u8::is_ascii_digit)
        && b[b.len() - 2..].iter().all(u8::is_ascii_digit);
    if hyphen_dated {
        return id[..b.len() - 11].to_owned();
    }
    // A trailing "-" and eight digits: Anthropic dated snapshots
    let compact_dated = b.len() >= 9 && b[b.len() - 9] == b'-' && b[b.len() - 8..].iter().all(u8::is_ascii_digit);
    if compact_dated { id[..b.len() - 9].to_owned() } else { id }
}

/// What the list knows of one model.
#[derive(Debug, Clone, PartialEq)]
struct ReferenceEntry {
    pricing: Pricing,
    /// The context window as OpenRouter reports it, or null.
    context: Value,
    /// The entry came from a ":variant" listing (":free", ":extended"), not the base one.
    variant: bool,
}

/// "provider|normalized id" → price and context window, out of an OpenRouter model list.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ReferencePriceList {
    entries: HashMap<String, ReferenceEntry>,
}

impl ReferencePriceList {
    /// Whether the list has this "provider|normalized id" key.
    pub fn contains_key(&self, key: &str) -> bool {
        self.entries.contains_key(key)
    }

    /// How many models the list has a price for.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the list has no model at all.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    fn get(&self, provider: &str, model_id: &str) -> Option<&ReferenceEntry> {
        if model_id.is_empty() {
            return None;
        }
        self.entries.get(&format!("{provider}|{}", normalize_model_id(model_id)))
    }
}

/// Build the list from an OpenRouter model list. The context window rides along: OpenAI's own
/// model list reports none, and without one the app falls back to its small manual context size
/// for models that take hundreds of thousands of tokens.
///
/// An entry without a price, of a vendor that is no provider of the app, or without a
/// "vendor/slug" id is left out.
pub fn build_reference_price_list(openrouter_models: &[ModelInfo]) -> ReferencePriceList {
    let mut list = ReferencePriceList::default();
    for model in openrouter_models {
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
        if list.entries.get(&key).is_none_or(|existing| existing.variant && !variant) {
            list.entries.insert(key, ReferenceEntry { pricing, context: model.context.clone(), variant });
        }
    }
    list
}

/// Pricing for a native provider/model from a reference list, or `None`.
pub fn lookup_reference_price(list: Option<&ReferencePriceList>, provider: &str, model_id: &str) -> Option<Pricing> {
    Some(list?.get(provider, model_id)?.pricing)
}

/// Context window for a native provider/model from a reference list, or `None`.
pub fn lookup_reference_context(list: Option<&ReferencePriceList>, provider: &str, model_id: &str) -> Option<Value> {
    present(Some(&list?.get(provider, model_id)?.context)).cloned()
}

/// How long a fetched list is used before it is fetched again.
const REFERENCE_PRICES_TTL: Duration = Duration::from_secs(6 * 60 * 60);
/// How long a failed fetch is left alone before the next one.
const REFERENCE_PRICES_RETRY: Duration = Duration::from_secs(10 * 60);

/// When the list was last fetched, and when fetching it last failed.
#[derive(Default)]
struct RefreshClock {
    fetched_at: Option<Instant>,
    failed_at: Option<Instant>,
}

/// The reference list one [`Llm`] keeps for as long as it lives, shared by all its requests.
#[derive(Default)]
pub(crate) struct ReferencePrices {
    /// The list as it was last fetched; `None` until a fetch has succeeded. A new list replaces
    /// the old one whole, in one assignment.
    list: Mutex<Option<Arc<ReferencePriceList>>>,
    /// Held for as long as a download runs: a caller that arrives meanwhile
    /// waits here for that same download.
    clock: tokio::sync::Mutex<RefreshClock>,
}

impl ReferencePrices {
    fn list(&self) -> Option<Arc<ReferencePriceList>> {
        lock(&self.list).clone()
    }

    fn set_list(&self, list: ReferencePriceList) {
        *lock(&self.list) = Some(Arc::new(list));
    }

    /// The context window the list reports for a model, or `None`.
    pub fn context(&self, provider: &str, model_id: &str) -> Option<Value> {
        lookup_reference_context(self.list().as_deref(), provider, model_id)
    }

    /// The list's price where it has one, the built-in table's otherwise.
    pub fn pricing(&self, provider: &str, model_id: &str) -> Option<Pricing> {
        lookup_reference_price(self.list().as_deref(), provider, model_id).or_else(|| lookup_model_pricing(provider, model_id))
    }
}

impl Llm {
    /// The context window the reference list reports for a model, as JSON: null where it
    /// reports none.
    pub(crate) fn reference_context(&self, provider: &str, model_id: &str) -> Value {
        self.reference_prices.context(provider, model_id).unwrap_or(Value::Null)
    }

    /// Brings the reference list up to date where it is missing or old. Never fails: when the
    /// list cannot be fetched the old one (or the built-in table) stays in charge.
    pub(crate) async fn refresh_reference_prices(&self) {
        // A caller that arrives while the list is still downloading waits
        // (on this lock) for that same download; returning at once would price
        // its list from the static table and leave those prices cached in the page.
        let mut clock = self.reference_prices.clock.lock().await;
        let now = Instant::now();
        let fresh = |at: Option<Instant>, lifetime: Duration| at.is_some_and(|at| now.duration_since(at) < lifetime);
        if self.reference_prices.list().is_some() && fresh(clock.fetched_at, REFERENCE_PRICES_TTL) {
            return;
        }
        if fresh(clock.failed_at, REFERENCE_PRICES_RETRY) {
            return;
        }
        // OpenRouter's own endpoint, without a key: the list is public
        let openrouter = json!({ "provider": "openrouter", "apiKey": "", "baseURL": "" });
        let list = match self.fetch_catalog(&Config::new(&openrouter)).await {
            Ok(Some(catalog)) => self.map_catalog("openrouter", &catalog).map(|models| build_reference_price_list(&models)),
            Ok(None) => Ok(Default::default()),
            Err(err) => Err(err),
        };
        match list {
            Ok(list) if !list.is_empty() => {
                self.reference_prices.set_list(list);
                clock.fetched_at = Some(Instant::now());
            }
            // Offline (or an empty list): the static table covers it; retry
            // after the short backoff
            _ => clock.failed_at = Some(Instant::now()),
        }
    }
}
