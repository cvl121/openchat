//! The model lists that ship with the app: what a provider offers when its own list cannot be
//! fetched, and the whole list of a provider that has no list to fetch (NovelAI).
//!
//! `catalog.rs` answers with one of these lists when a provider's list fails for any reason
//! but a rejected key. The ids are a selection, not a mirror of the provider's list; update
//! them when a provider retires a model.

use crate::Llm;
use crate::catalog::ModelInfo;
use openchat_core::shared::provider;

/// The models offered where a provider's list cannot be fetched, per provider id. Every
/// provider of `src/shared/providers.js` has an entry, with its default model in it (a test
/// holds the two tables together).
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
    // A local or self-hosted server serves only the models installed on it:
    // there is no static cloud catalog to fall back to when it is unreachable.
    ("local", &[]),
    // NovelAI has no model-list endpoint; this IS its model list (ids verified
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

/// The fallback model ids of one provider (none for a provider the table does not know).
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

/// The name a model is shown by, where the table has one for it.
fn display_name(provider: &str, id: &str) -> Option<&'static str> {
    let (_, names) = MODEL_DISPLAY_NAMES.iter().find(|(known, _)| *known == provider)?;
    names.iter().find(|(known, _)| *known == id).map(|(_, name)| *name)
}

impl Llm {
    /// The fallback list of a provider as `list_models` answers it: each id with its display
    /// name, and with the context window and the price the reference tables have for it.
    pub(crate) fn fallback_models(&self, provider_id: &str) -> Vec<ModelInfo> {
        // An image-only provider's every model is an image model
        let image_output = provider(provider_id).is_some_and(|row| row.image_only);
        fallback_model_ids(provider_id)
            .iter()
            .map(|id| ModelInfo {
                id: (*id).to_owned(),
                name: display_name(provider_id, id).unwrap_or(id).to_owned(),
                context: self.reference_context(provider_id, id),
                image_output,
                pricing: self.reference_prices.pricing(provider_id, id),
            })
            .collect()
    }
}
