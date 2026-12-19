//! LLM provider integrations: the Rust twin of `src/main/llm.js`. All
//! requests are made on this side (no CORS constraints) and stream chunks
//! back to the page via callbacks.
//!
//! Providers: OpenRouter (primary), NanoGPT, OpenAI, Anthropic Claude, and
//! Google Gemini. All but Claude/Gemini share the OpenAI-compatible
//! chat/completions wire format. NovelAI is image-only: one POST per picture,
//! answered with a zip of PNGs instead of a token stream.
//!
//! Every request goes through the `Fetch` an `Llm` is built with. The app
//! hands in the one that follows the system proxy settings (behind a
//! corporate proxy any other would fail on every request); tests hand in a
//! closure.

mod catalog;
mod error;
mod extract;
mod js;
mod novelai;
mod pricing;
mod request;
mod rules;
mod send;
mod sse;

pub use catalog::{ConnectionTest, FALLBACK_MODELS, ModelInfo, fallback_model_ids, is_key_rejection};
pub use error::{LlmError, LlmErrorKind};
pub use openchat_core::shared::{provider, providers};
pub use pricing::{
    LivePricingIndex, Pricing, STATIC_MODEL_PRICING, build_live_pricing_index, lookup_live_context, lookup_live_pricing,
    lookup_model_pricing,
};
pub use rules::{
    accepts_prefill, claude_rejects_prefill, claude_rejects_sampling, claude_supports_effort, is_openai_chat_model,
    openrouter_claude_rejects_sampling,
};
pub use sse::{MAX_SSE_IMAGE_LINE_CHARS, MAX_SSE_LINE_CHARS, SseEvents, SseOptions, sse_events};

use openchat_core::http::SharedFetch;

/// The providers, as one value the app keeps for as long as it runs (in an
/// `Arc`): the transport, and the live price catalog that `list_models`
/// fetches now and then. Nothing here is shared between two `Llm`s.
pub struct Llm {
    fetch: SharedFetch,
    live: pricing::LiveCatalog,
}

impl Llm {
    /// `fetch` makes every request of this `Llm`.
    pub fn new(fetch: SharedFetch) -> Self {
        Self { fetch, live: pricing::LiveCatalog::default() }
    }
}

// One `Llm` is shared by every request the app has under way
const _: () = {
    const fn shared_between_threads<T: Send + Sync>() {}
    shared_between_threads::<Llm>();
};
