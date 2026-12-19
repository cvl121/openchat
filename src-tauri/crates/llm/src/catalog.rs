//! What a provider offers and what is left to spend there: model lists,
//! balances, and the connection test.

use crate::Llm;
use crate::error::{LlmError, LlmErrorKind};
use crate::js::{decode_body, display, locale_compare, number_value, parse_json, present, str_of, to_number, truthy};
use crate::pricing::{LIVE_PRICING_RETRY, LIVE_PRICING_TTL, Pricing, build_live_pricing_index, is_live_priced, parse_catalog_pricing};
use crate::request::Config;
use crate::rules::{is_openai_chat_model, regex};
use crate::send::read_error_body;
use openchat_core::http::Request;
use openchat_core::shared::provider;
use openchat_core::text::truncate_chars;
use openchat_core::{CancellationToken, ReplyCallbacks, t};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::sync::LazyLock;
use std::time::Duration;
use tokio::time::Instant;

/// One model of a provider's list, in the shape the page takes it:
/// `{id, name, context, imageOutput, pricing}`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelInfo {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    /// The context window as the provider reported it, or null.
    #[serde(default)]
    pub context: Value,
    #[serde(default)]
    pub image_output: bool,
    #[serde(default)]
    pub pricing: Option<Pricing>,
}

/// What `test_connection` answers: `{ok, latencyMs, sample}`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionTest {
    pub ok: bool,
    pub latency_ms: u64,
    pub sample: String,
}

/// The models offered where a provider's list cannot be fetched.
pub const FALLBACK_MODELS: &[(&str, &[&str])] = &[
    (
        "openrouter",
        &[
            "google/gemini-3.1-pro-preview",
            "google/gemini-3.5-flash",
            "google/gemini-3.1-flash-image",
            "anthropic/claude-opus-4.8",
            "anthropic/claude-sonnet-4-6",
            "anthropic/claude-haiku-4-5",
            "openai/gpt-4o",
            "openai/gpt-4o-mini",
            "openai/o4-mini",
            "meta-llama/llama-3.3-70b-instruct",
            "meta-llama/llama-3.1-405b-instruct",
            "mistralai/mistral-large",
            "deepseek/deepseek-r1",
            "qwen/qwen-2.5-72b-instruct",
            "cohere/command-r-plus",
            "nousresearch/hermes-3-llama-3.1-405b",
        ],
    ),
    ("openai", &["gpt-4o", "gpt-4o-mini", "gpt-4.1", "gpt-4.1-mini", "o3", "o3-mini", "o4-mini", "gpt-4-turbo", "chatgpt-4o-latest"]),
    (
        "claude",
        &["claude-opus-5-5", "claude-sonnet-5-5", "claude-haiku-5-5", "claude-opus-4-8", "claude-sonnet-4-6", "claude-haiku-4-5-20251001"],
    ),
    (
        "gemini",
        &[
            "gemini-3.1-pro-preview",
            "gemini-2.5-pro",
            "gemini-2.5-flash",
            "gemini-2.0-flash",
            "gemini-2.0-flash-lite",
            "gemini-1.5-pro",
            "gemini-1.5-flash",
        ],
    ),
    (
        "nanogpt",
        &[
            "google/gemini-3.1-pro-preview",
            "anthropic/claude-sonnet-5",
            "anthropic/claude-sonnet-latest",
            "openai/gpt-5.6-sol",
            "openai/gpt-5.6-luna",
            "x-ai/grok-4.6",
            "deepseek/deepseek-v3.2",
            "meta-llama/llama-4-maverick",
            "meta-llama/llama-3.3-70b-instruct",
        ],
    ),
    // NovelAI has no model-list endpoint; this IS the catalog (ids verified
    // against the API's model validation, newest first)
    (
        "novelai",
        &[
            "nai-diffusion-5-full",
            "nai-diffusion-5-curated",
            "nai-diffusion-4-5-full",
            "nai-diffusion-4-5-curated",
            "nai-diffusion-4-full",
            "nai-diffusion-4-curated-preview",
            "nai-diffusion-3",
            "nai-diffusion-furry-3",
        ],
    ),
];

/// The static model ids of one provider (none for a provider the table does not know).
pub fn fallback_model_ids(provider: &str) -> &'static [&'static str] {
    FALLBACK_MODELS.iter().find(|(id, _)| *id == provider).map_or(&[], |(_, models)| models)
}

// Human-readable names for providers whose ids are the only thing we have
const MODEL_DISPLAY_NAMES: &[(&str, &[(&str, &str)])] = &[(
    "novelai",
    &[
        ("nai-diffusion-5-full", "NAI Diffusion V5 Full"),
        ("nai-diffusion-5-curated", "NAI Diffusion V5 Curated"),
        ("nai-diffusion-4-5-full", "NAI Diffusion V4.5 Full"),
        ("nai-diffusion-4-5-curated", "NAI Diffusion V4.5 Curated"),
        ("nai-diffusion-4-full", "NAI Diffusion V4 Full"),
        ("nai-diffusion-4-curated-preview", "NAI Diffusion V4 Curated"),
        ("nai-diffusion-3", "NAI Diffusion Anime V3"),
        ("nai-diffusion-furry-3", "NAI Diffusion Furry V3"),
    ],
)];

fn display_name(provider: &str, id: &str) -> Option<&'static str> {
    let (_, names) = MODEL_DISPLAY_NAMES.iter().find(|(known, _)| *known == provider)?;
    names.iter().find(|(known, _)| *known == id).map(|(_, name)| *name)
}

static API_KEY_MENTIONED: LazyLock<Regex> = LazyLock::new(|| regex(r"(?i-u)api[ _-]?key"));
static IMAGE_IN_NAME: LazyLock<Regex> = LazyLock::new(|| regex(r"(?i-u)image"));

/// Whether a failed catalog request means the provider refused the API key.
/// Gemini answers a bad key with a plain 400 ("API key not valid") rather
/// than 401/403.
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

fn text_or<'a>(value: Option<&'a Value>, fallback: &'a str) -> String {
    match present(value) {
        Some(Value::String(text)) => text.clone(),
        Some(other) => display(Some(other)),
        None => fallback.to_owned(),
    }
}

fn writes_images(entry: &Value) -> bool {
    let modalities = entry.get("architecture").and_then(|architecture| architecture.get("output_modalities"));
    modalities.and_then(Value::as_array).is_some_and(|all| all.iter().any(|modality| modality == "image"))
}

fn sorted(mut models: Vec<ModelInfo>) -> Vec<ModelInfo> {
    models.sort_by(|a, b| locale_compare(&a.id, &b.id));
    models
}

impl Llm {
    fn reference_context(&self, provider: &str, model_id: &str) -> Value {
        self.live.context(provider, model_id).unwrap_or(Value::Null)
    }

    /// The static model list in `list_models`' output shape.
    fn fallback_models(&self, provider_id: &str) -> Vec<ModelInfo> {
        // An image-only provider's every model is an image model
        let image_output = provider(provider_id).is_some_and(|row| row.image_only);
        fallback_model_ids(provider_id)
            .iter()
            .map(|id| ModelInfo {
                id: (*id).to_owned(),
                name: display_name(provider_id, id).unwrap_or(id).to_owned(),
                context: self.reference_context(provider_id, id),
                image_output,
                pricing: self.live.pricing(provider_id, id),
            })
            .collect()
    }

    /// GET a JSON document with a hard timeout: catalog and balance lookups
    /// have no streaming to reset an idle clock, so a hung socket would
    /// otherwise pin the model picker forever. A non-2xx status is an error
    /// carrying the status; `error_for(status)` customizes its message.
    async fn fetch_json(
        &self,
        url: String,
        headers: Vec<(&str, String)>,
        error_for: Option<&(dyn Fn(u16) -> String + Send + Sync)>,
    ) -> Result<Value, LlmError> {
        let work = async {
            let mut request = Request::get(url);
            for (name, value) in headers {
                request = request.header(name, value);
            }
            let response = self.fetch.fetch(request).await?;
            if !response.ok() {
                let status = response.status;
                // The body says why (Gemini reports a bad key as a plain 400)
                let body = read_error_body(response).await;
                let message = error_for.map_or_else(|| format!("HTTP {status}"), |error_for| error_for(status));
                return Err(LlmError::new(message).with_status(status).with_body(body));
            }
            let bytes = response.into_bytes().await?;
            parse_json(&decode_body(&bytes)).map_err(|err| LlmError::malformed(err.to_string()))
        };
        tokio::time::timeout(Duration::from_secs(15), work).await.unwrap_or_else(|_| Err(LlmError::timed_out()))
    }

    /// Brings the live catalog up to date where it is missing or old.
    async fn ensure_live_pricing(&self) {
        // A caller that arrives while the catalog is still downloading waits
        // (on this lock) for that same download; returning at once would price
        // its list from the static table and leave those prices cached in the page.
        let mut clock = self.live.clock.lock().await;
        let now = Instant::now();
        let fresh = |at: Option<Instant>, lifetime: Duration| at.is_some_and(|at| now.duration_since(at) < lifetime);
        if self.live.index().is_some() && fresh(clock.fetched_at, LIVE_PRICING_TTL) {
            return;
        }
        if fresh(clock.failed_at, LIVE_PRICING_RETRY) {
            return;
        }
        let openrouter = json!({ "provider": "openrouter", "apiKey": "", "baseURL": "" });
        let index = match self.fetch_catalog(&Config::new(&openrouter)).await {
            Ok(Some(catalog)) => self.map_catalog("openrouter", &catalog).map(|models| build_live_pricing_index(&models)),
            Ok(None) => Ok(Default::default()),
            Err(err) => Err(err),
        };
        match index {
            Ok(index) if !index.is_empty() => {
                self.live.set_index(index);
                clock.fetched_at = Some(Instant::now());
            }
            // Offline (or an empty catalog): the static table covers it; retry
            // after the short backoff
            _ => clock.failed_at = Some(Instant::now()),
        }
    }

    /// The provider's own catalog document. `None` for NovelAI (no catalog
    /// endpoint) and anything unknown: those have only the static list.
    async fn fetch_catalog(&self, config: &Config<'_>) -> Result<Option<Value>, LlmError> {
        let base = config.base_url();
        let key = config.api_key();
        let bearer = || ("Authorization", format!("Bearer {key}"));
        let bearer_if_keyed = || if truthy(config.get("apiKey")) { vec![bearer()] } else { Vec::new() };
        let (url, headers) = match config.provider() {
            "openrouter" => (format!("{base}/models"), bearer_if_keyed()),
            "openai" => (format!("{base}/models"), vec![bearer()]),
            // detailed=true adds name, context_length, per-million pricing, and
            // output modalities to the otherwise-bare OpenAI-style list
            "nanogpt" => (format!("{base}/models?detailed=true"), bearer_if_keyed()),
            "claude" => {
                (format!("{base}/models?limit=100"), vec![("x-api-key", key.clone()), ("anthropic-version", "2023-06-01".to_owned())])
            }
            "gemini" => (format!("{base}/models?pageSize=200"), vec![("x-goog-api-key", key.clone())]),
            _ => return Ok(None),
        };
        self.fetch_json(url, headers, None).await.map(Some)
    }

    /// A provider's catalog document, mapped to `list_models`' shape.
    fn map_catalog(&self, provider_id: &str, json: &Value) -> Result<Vec<ModelInfo>, LlmError> {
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
            "openai" => data_of(json)?
                .iter()
                .filter_map(id_of)
                .filter(|id| is_openai_chat_model(id))
                .map(|id| ModelInfo {
                    id: id.to_owned(),
                    name: id.to_owned(),
                    // reference prices come from the live index when it landed
                    context: self.reference_context("openai", id),
                    image_output: false,
                    pricing: self.live.pricing("openai", id),
                })
                .collect(),
            "claude" => data_of(json)?
                .iter()
                .filter_map(|entry| Some((id_of(entry)?, entry)))
                .map(|(id, entry)| ModelInfo {
                    id: id.to_owned(),
                    name: text_or(entry.get("display_name"), id),
                    // The Models API reports the window itself; the catalog covers a gap
                    context: entry
                        .get("max_input_tokens")
                        .filter(|limit| truthy(Some(limit)))
                        .cloned()
                        .unwrap_or_else(|| self.reference_context("claude", id)),
                    image_output: false,
                    pricing: self.live.pricing("claude", id),
                })
                .collect(),
            "gemini" => return Ok(self.map_gemini_models(json)),
            _ => return Ok(self.fallback_models(provider_id)),
        };
        Ok(sorted(models))
    }

    /// Gemini's model catalog in `list_models`' shape, priced from the reference tables.
    pub fn map_gemini_models(&self, json: &Value) -> Vec<ModelInfo> {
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
                pricing: self.live.pricing("gemini", id),
            })
        });
        sorted(mapped.collect())
    }

    /// Fetch the live model list for a provider, authenticated with the user's
    /// API key where the provider requires it. Network failures fall back to a
    /// static list; auth failures (401/403) are an error so the UI can flag a
    /// bad key at the model picker instead of at first send.
    /// Each model: `{ id, name, context, imageOutput, pricing }`.
    pub async fn list_models(&self, config: &Value) -> Result<Vec<ModelInfo>, LlmError> {
        let config = Config::new(config);
        let provider_id = config.provider();
        // Refresh live catalog prices for direct-API providers (lazy, TTL'd; the
        // openrouter case is already live by itself). It runs alongside the
        // provider's own list fetch and never fails: a slow catalog only delays
        // the pricing columns, bounded by fetch_json's timeout, and a failed one
        // leaves the static table in charge.
        let pricing_ready = async {
            if is_live_priced(provider_id) {
                self.ensure_live_pricing().await;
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
        eprintln!("[llm] WARN model list for {label} ({}) failed: {err}; using the static fallback list", config.base_url());
        Ok(self.fallback_models(provider_id))
    }

    /// Remaining prepaid balance for providers that expose one.
    /// OpenRouter: `{ total, used, remaining }` in USD.
    /// NovelAI: `{ unit: 'anlas', remaining }`, the image-generation currency
    /// (subscription allowance plus purchased), which has no USD total.
    /// Null if unsupported.
    pub async fn get_credits(&self, config: &Value) -> Result<Value, LlmError> {
        let config = Config::new(config);
        if !truthy(config.get("apiKey")) {
            return Ok(Value::Null);
        }
        let base = config.base_url();
        let bearer = vec![("Authorization", format!("Bearer {}", config.api_key()))];
        let plus = |a: Option<&Value>, b: Option<&Value>, sign: f64| {
            let number = |value: Option<&Value>| present(value).map_or(0.0, |value| to_number(Some(value)));
            number_value(number(a) + sign * number(b))
        };
        match config.provider() {
            "novelai" => {
                let label = provider("novelai").map_or("NovelAI", |row| row.label.as_str());
                let error_for = move |status: u16| match status {
                    401 | 403 => t!("errors.keyRejected", label = label, status = status),
                    _ => t!("errors.creditsFailed", status = status),
                };
                let json = self.fetch_json(format!("{base}/user/subscription"), bearer, Some(&error_for)).await?;
                let steps = json.get("trainingStepsLeft");
                let left = |key: &str| steps.and_then(|steps| steps.get(key));
                let mut credits = Map::new();
                credits.insert("unit".to_owned(), json!("anlas"));
                credits.insert("remaining".to_owned(), plus(left("fixedTrainingStepsLeft"), left("purchasedTrainingSteps"), 1.0));
                Ok(Value::Object(credits))
            }
            "openrouter" => {
                let error_for = |status: u16| t!("errors.creditsFailed", status = status);
                let json = self.fetch_json(format!("{base}/credits"), bearer, Some(&error_for)).await?;
                let data = json.get("data");
                let total = present(data.and_then(|data| data.get("total_credits")));
                let used = present(data.and_then(|data| data.get("total_usage")));
                let or_zero = |value: Option<&Value>| value.cloned().unwrap_or_else(|| json!(0));
                let mut credits = Map::new();
                credits.insert("total".to_owned(), or_zero(total));
                credits.insert("used".to_owned(), or_zero(used));
                credits.insert("remaining".to_owned(), plus(total, used, -1.0));
                Ok(Value::Object(credits))
            }
            _ => Ok(Value::Null),
        }
    }

    /// Send a tiny request to verify the API key / connection.
    pub async fn test_connection(&self, config: &Value) -> Result<ConnectionTest, LlmError> {
        let started = std::time::Instant::now();
        let latency_ms = || u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        if str_of(config.get("provider")) == "novelai" {
            // A real generation would spend Anlas; the account endpoint proves the key
            let credits = self.get_credits(config).await?;
            if credits.is_null() {
                let label = provider("novelai").map_or("NovelAI", |row| row.label.as_str());
                return Err(LlmError::new(t!("errors.keyRejected", label = label, status = 401))
                    .with_status(401)
                    .with_retryable(Some(false)));
            }
            return Ok(ConnectionTest {
                ok: true,
                latency_ms: latency_ms(),
                sample: format!("{} Anlas", display(credits.get("remaining"))),
            });
        }
        let messages = [json!({ "role": "user", "content": "Say \"ok\" and nothing else." })];
        let mut test_config = config.as_object().cloned().unwrap_or_default();
        let mut params = config.get("params").and_then(Value::as_object).cloned().unwrap_or_default();
        // Room for a reasoning model to think before its two-letter answer: with
        // a tighter cap the whole budget goes to thinking and the sample is empty
        params.insert("max_tokens".to_owned(), json!(512));
        params.insert("stream_response".to_owned(), json!(false));
        params.insert("stop_sequences".to_owned(), json!([]));
        params.insert("seed".to_owned(), json!(-1));
        test_config.insert("params".to_owned(), Value::Object(params));
        let test_config = Value::Object(test_config);
        let (callbacks, never_stopped) = (ReplyCallbacks::default(), CancellationToken::new());
        let sending = self.send_message(&messages, &test_config, &callbacks, &never_stopped);
        let text = tokio::time::timeout(Duration::from_secs(30), sending).await.unwrap_or_else(|_| Err(LlmError::timed_out()))?;
        // The first 80 characters (the JavaScript took 80 UTF-16 units)
        Ok(ConnectionTest { ok: true, latency_ms: latency_ms(), sample: truncate_chars(&text, 80).to_owned() })
    }
}
