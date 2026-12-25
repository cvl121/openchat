//! A provider's model list ("catalog"): fetching it, and reading its entries into the shape the
//! model picker takes.
//!
//! Each provider lists its models at an endpoint of its own and in a shape of its own.
//! [`Llm::list_models`] fetches the list (`fetch_catalog`), maps its entries to [`ModelInfo`]
//! (`map_catalog`) and sorts them by id. What a list does not say itself is filled in from
//! elsewhere: prices and context windows for Anthropic, OpenAI and Gemini come from the
//! reference price list (`reference_prices.rs`, brought up to date alongside the fetch), and a
//! list that cannot be fetched is replaced by the one that ships with the app
//! (`fallback_models.rs`).
//!
//! One failure is not papered over: a key the provider rejects ([`is_key_rejection`]) is an
//! error, so that the model picker can say so where the user can fix it.

use crate::Llm;
use crate::config::Config;
use crate::error::{LlmError, LlmErrorKind};
use crate::js_compat::{display, parse_float, str_of};
use crate::pricing::Pricing;
use crate::reference_prices::has_reference_prices;
use crate::regex;
use crate::request::ANTHROPIC_VERSION;
use crate::rules::is_openai_chat_model;
use openchat_core::js_compat::{present, truthy};
use openchat_core::t;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::cmp::Ordering;
use std::sync::LazyLock;

/// One model of a provider's list, in the shape the page takes it:
/// `{id, name, context, imageOutput, pricing}`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelInfo {
    /// The id a request names the model by, as the provider spells it.
    #[serde(default)]
    pub id: String,
    /// The name the model picker shows; the id where the provider gives no other.
    #[serde(default)]
    pub name: String,
    /// The context window as the provider reported it, or null.
    #[serde(default)]
    pub context: Value,
    /// Whether the model can answer with pictures.
    #[serde(default)]
    pub image_output: bool,
    /// The model's list price, or `None` where none is known.
    #[serde(default)]
    pub pricing: Option<Pricing>,
}

// "API key", "api_key", "apikey": how Gemini's error for a bad key names it
static API_KEY_MENTIONED: LazyLock<Regex> = LazyLock::new(|| regex(r"(?i-u)api[ _-]?key"));
// Gemini's list has no field for image output; its image models have "image" in their name
static IMAGE_IN_NAME: LazyLock<Regex> = LazyLock::new(|| regex(r"(?i-u)image"));

/// Whether a failed catalog request means the provider refused the API key: a 401 or a 403
/// from any provider, and from Gemini also a 400 whose body speaks of the API key (Gemini
/// answers a bad key with a plain 400, "API key not valid", rather than 401/403).
pub fn is_key_rejection(provider: &str, err: &LlmError) -> bool {
    if err.kind != LlmErrorKind::Provider {
        return false;
    }
    if err.status == 401 || err.status == 403 {
        return true;
    }
    provider == "gemini" && err.status == 400 && API_KEY_MENTIONED.is_match(&err.body)
}

/// The `data` list of an OpenAI-style catalog. A catalog without one is an
/// empty list; one whose `data` is something else is not a catalog.
fn data_of(json: &Value) -> Result<&[Value], LlmError> {
    match present(json.get("data")) {
        None => Ok(&[]),
        Some(Value::Array(items)) => Ok(items),
        Some(_) => Err(LlmError::malformed("the model list is not a list")),
    }
}

/// An entry's id. One without a text id cannot be chosen or sorted, and is left out.
fn id_of(entry: &Value) -> Option<&str> {
    entry.get("id").and_then(Value::as_str)
}

/// A field of an entry as text, or `fallback` where the entry has none.
fn text_or<'a>(value: Option<&'a Value>, fallback: &'a str) -> String {
    match present(value) {
        Some(Value::String(text)) => text.clone(),
        Some(other) => display(Some(other)),
        None => fallback.to_owned(),
    }
}

/// Whether an entry of an aggregator's list names "image" among its output modalities.
fn writes_images(entry: &Value) -> bool {
    let modalities = entry.get("architecture").and_then(|architecture| architecture.get("output_modalities"));
    modalities.and_then(Value::as_array).is_some_and(|all| all.iter().any(|modality| modality == "image"))
}

/// A catalog's own price object ({prompt, completion}, as numbers or as
/// text), times `scale`, or `None` where it names no usable price.
fn parse_catalog_pricing(pricing: Option<&Value>, scale: f64) -> Option<Pricing> {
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

// The order of ASCII in the root collation of Unicode (CLDR), which the locales the app
// ships in share: white space, then punctuation in this order, then digits, then letters
// with each lower-case letter just ahead of its capital.
const COLLATION_ORDER: &str = "\t\n\u{b}\u{c}\r _-,;:!?.'\"()[]{}@*/\\&#%`^+<=>|~$0123456789";

/// Where a character stands in that order, or `None` for one that does not count.
fn collation_weight(c: char) -> Option<u32> {
    if c.is_ascii_alphabetic() {
        return Some(1000 + u32::from(c.to_ascii_lowercase()));
    }
    if c.is_ascii() {
        // The control characters that are not white space do not count at all
        return COLLATION_ORDER.find(c).map(|at| at as u32);
    }
    Some(10_000 + u32::from(c))
}

/// The order of two model ids in a list a person reads: punctuation sorts ahead of digits and
/// letters, and case decides only between ids that are otherwise the same. Sorting by bytes
/// would put "GPT" ahead of "gemini" and "model2" ahead of "model:free", and the model picker
/// shows this order. Characters outside ASCII sort after it by code point, which is not where
/// the collation puts them; no provider's ids have any.
fn compare_model_ids(a: &str, b: &str) -> Ordering {
    let weights = |s: &'_ str| s.chars().filter_map(collation_weight).collect::<Vec<_>>();
    let capitals = |s: &'_ str| s.chars().filter(|c| collation_weight(*c).is_some()).map(|c| c.is_ascii_uppercase()).collect::<Vec<_>>();
    weights(a).cmp(&weights(b)).then_with(|| capitals(a).cmp(&capitals(b)))
}

/// `models`, sorted by id in the order of [`compare_model_ids`].
fn sorted(mut models: Vec<ModelInfo>) -> Vec<ModelInfo> {
    models.sort_by(|a, b| compare_model_ids(&a.id, &b.id));
    models
}

/// Context window advertised by a local or self-hosted `/models` entry (`context_length`,
/// vLLM's `max_model_len`, LM Studio's `max_context_length`, LiteLLM's `max_input_tokens`,
/// or llama.cpp's `n_ctx` / `meta.n_ctx_train`).
fn local_model_context(entry: &Value) -> Value {
    let positive = |v: Option<&Value>| present(v).filter(|v| v.as_u64().is_some_and(|n| n > 0)).cloned();
    for key in ["context_length", "max_model_len", "max_context_length", "max_input_tokens", "n_ctx"] {
        if let Some(limit) = positive(entry.get(key)) {
            return limit;
        }
    }
    positive(entry.get("meta").and_then(|meta| meta.get("n_ctx_train"))).unwrap_or(Value::Null)
}

/// A local or self-hosted catalog (`{data: [...]}` or Ollama's `{models: [...]}`), keeping
/// every model id without OpenAI name filtering.
fn map_local_models(json: &Value) -> Result<Vec<ModelInfo>, LlmError> {
    let items = match present(json.get("data")) {
        Some(Value::Array(items)) => items.as_slice(),
        Some(_) => return Err(LlmError::malformed("the model list is not a list")),
        None => json.get("models").and_then(Value::as_array).map_or(&[][..], Vec::as_slice),
    };
    let mapped = items.iter().filter_map(|entry| {
        let str_field = |key| entry.get(key).and_then(Value::as_str);
        let id = id_of(entry).or_else(|| str_field("model")).or_else(|| str_field("name"))?.trim();
        if id.is_empty() {
            return None;
        }
        Some(ModelInfo {
            id: id.to_owned(),
            name: text_or(entry.get("name"), id),
            context: local_model_context(entry),
            image_output: writes_images(entry),
            pricing: None,
        })
    });
    Ok(mapped.collect())
}

impl Llm {
    /// The provider's own catalog document. `None` for NovelAI (no catalog
    /// endpoint) and anything unknown: those have only the static list.
    /// Fails as `Llm::fetch_json` fails.
    pub(crate) async fn fetch_catalog(&self, config: &Config<'_>) -> Result<Option<Value>, LlmError> {
        let base = config.base_url();
        let key = config.api_key();
        let trimmed = str_of(config.get("apiKey")).trim();
        let bearer = || ("Authorization", format!("Bearer {key}"));
        let auth_trimmed = || ("Authorization", format!("Bearer {trimmed}"));
        let bearer_if_keyed = || if !trimmed.is_empty() { vec![auth_trimmed()] } else { Vec::new() };
        let (url, headers) = match config.provider() {
            "openrouter" | "local" => (format!("{base}/models"), bearer_if_keyed()),
            "openai" => (format!("{base}/models"), vec![bearer()]),
            // detailed=true adds name, context_length, per-million pricing, and
            // output modalities to the otherwise-bare OpenAI-style list
            "nanogpt" => (format!("{base}/models?detailed=true"), bearer_if_keyed()),
            "claude" => {
                (format!("{base}/models?limit=100"), vec![("x-api-key", key.clone()), ("anthropic-version", ANTHROPIC_VERSION.to_owned())])
            }
            "gemini" => (format!("{base}/models?pageSize=200"), vec![("x-goog-api-key", key.clone())]),
            _ => return Ok(None),
        };
        self.fetch_json(url, headers, None).await.map(Some)
    }

    /// A provider's catalog document, mapped to `list_models`' shape and sorted by id. Entries
    /// without a text id are left out. A provider without an arm here gets its fallback list.
    /// Fails with a `Malformed` error for a document whose `data` is no list.
    pub(crate) fn map_catalog(&self, provider_id: &str, json: &Value) -> Result<Vec<ModelInfo>, LlmError> {
        let aggregator = |scale: f64| -> Result<Vec<ModelInfo>, LlmError> {
            let entries = data_of(json)?.iter().filter_map(|entry| Some((id_of(entry)?, entry)));
            Ok(entries
                .map(|(id, entry)| ModelInfo {
                    id: id.to_owned(),
                    name: text_or(entry.get("name"), id),
                    context: present(entry.get("context_length")).cloned().unwrap_or(Value::Null),
                    image_output: writes_images(entry),
                    pricing: parse_catalog_pricing(entry.get("pricing"), scale),
                })
                .collect())
        };
        let models = match provider_id {
            // OpenRouter reports USD per single token; normalize to per-million
            "openrouter" => aggregator(1e6)?,
            "nanogpt" => aggregator(1.0)?,
            "local" => map_local_models(json)?,
            "openai" => data_of(json)?
                .iter()
                .filter_map(id_of)
                .filter(|id| is_openai_chat_model(id))
                .map(|id| ModelInfo {
                    id: id.to_owned(),
                    name: id.to_owned(),
                    // OpenAI's list names neither: both come from the reference list
                    context: self.reference_context("openai", id),
                    image_output: false,
                    pricing: self.reference_prices.pricing("openai", id),
                })
                .collect(),
            "claude" => data_of(json)?
                .iter()
                .filter_map(|entry| Some((id_of(entry)?, entry)))
                .map(|(id, entry)| ModelInfo {
                    id: id.to_owned(),
                    name: text_or(entry.get("display_name"), id),
                    // The Models API reports the window itself; the reference list covers a gap
                    context: entry
                        .get("max_input_tokens")
                        .filter(|limit| truthy(Some(limit)))
                        .cloned()
                        .unwrap_or_else(|| self.reference_context("claude", id)),
                    image_output: false,
                    pricing: self.reference_prices.pricing("claude", id),
                })
                .collect(),
            "gemini" => return Ok(self.map_gemini_models(json)),
            _ => return Ok(self.fallback_models(provider_id)),
        };
        Ok(sorted(models))
    }

    /// Gemini's model catalog in `list_models`' shape, priced from the reference tables. Only
    /// models that generate content are listed (the catalog also holds embedding models).
    fn map_gemini_models(&self, json: &Value) -> Vec<ModelInfo> {
        let models = json.get("models").and_then(Value::as_array).map_or(&[][..], Vec::as_slice);
        let generates = |entry: &&Value| {
            let methods = entry.get("supportedGenerationMethods").and_then(Value::as_array);
            methods.is_some_and(|all| all.iter().any(|method| method == "generateContent"))
        };
        let mapped = models.iter().filter(generates).filter_map(|entry| {
            // An entry without a name has no id either
            let name = entry.get("name")?.as_str()?;
            let id = name.strip_prefix("models/").unwrap_or(name);
            Some(ModelInfo {
                id: id.to_owned(),
                name: text_or(entry.get("displayName"), name),
                context: present(entry.get("inputTokenLimit")).cloned().unwrap_or(Value::Null),
                image_output: IMAGE_IN_NAME.is_match(name),
                pricing: self.reference_prices.pricing("gemini", id),
            })
        });
        sorted(mapped.collect())
    }

    /// Fetch the live model list for a provider, authenticated with the user's API key where
    /// the provider requires it. `config` is the page's own; its `provider`, `apiKey` and
    /// `baseURL` are read.
    ///
    /// A list that cannot be fetched or read (the network, a server error, a time limit, a
    /// body that is no list) is answered with the fallback list of `fallback_models.rs`, and
    /// the failure goes to the log. A provider without a list endpoint (NovelAI) is answered
    /// with its fallback list without a request.
    ///
    /// The one error is a rejected key ([`is_key_rejection`]: a 401 or 403, or Gemini's 400
    /// that speaks of the key), reported as `errors.keyRejected` with the provider's status,
    /// so the UI can flag a bad key at the model picker instead of at first send.
    pub async fn list_models(&self, config: &Value) -> Result<Vec<ModelInfo>, LlmError> {
        let config = Config::new(config);
        let provider_id = config.provider();
        // Refresh the reference prices for direct-API providers (lazy, TTL'd; the
        // openrouter case is already live by itself). It runs alongside the
        // provider's own list fetch and never fails: a slow reference list only
        // delays the pricing columns, bounded by fetch_json's timeout, and a
        // failed one leaves the static table in charge.
        let custom_endpoint = truthy(config.get("baseURL"));
        let pricing_ready = async {
            if has_reference_prices(provider_id) && !custom_endpoint {
                self.refresh_reference_prices().await;
            }
        };
        let ((), fetched) = tokio::join!(pricing_ready, self.fetch_catalog(&config));
        let listed = match fetched {
            Ok(Some(catalog)) => self.map_catalog(provider_id, &catalog),
            Ok(None) => return Ok(self.fallback_models(provider_id)),
            Err(err) => Err(err),
        };
        let err = match listed {
            Ok(models) => return Ok(models),
            Err(err) => err,
        };
        let label = config.label();
        if is_key_rejection(provider_id, &err) {
            return Err(LlmError::new(t!("errors.keyRejected", label = label, status = err.status)).with_status(err.status));
        }
        if provider_id == "local" && matches!(err.kind, LlmErrorKind::Network | LlmErrorKind::TimedOut) {
            return Err(err);
        }
        eprintln!("[llm] WARN model list for {label} ({}) failed: {err}; using the static fallback list", config.base_url());
        Ok(self.fallback_models(provider_id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_ids_sort_punctuation_ahead_of_digits_and_letters_and_case_only_breaks_a_tie() {
        // The order the root collation gives these ids
        let sorted = [
            "",
            "a b",
            "a_b",
            "a-b",
            "a:b",
            "a.b",
            "a/b",
            "a1",
            "ab",
            "aB",
            "Ab",
            "AB",
            "abc",
            "b",
            "gemini-2.5-flash",
            "GPT-4",
            "gpt-4-turbo",
            "gpt-4.1",
            "gpt-4o",
            "gpt-4o-mini",
            "model:free",
            "model2",
            "o3",
            "openai/gpt-4o",
            "openai/gpt-4o-mini",
            "openai/gpt-4o:extended",
        ];
        let mut shuffled = sorted.to_vec();
        shuffled.reverse();
        shuffled.sort_by(|a, b| compare_model_ids(a, b));
        assert_eq!(shuffled, sorted);
    }
}
