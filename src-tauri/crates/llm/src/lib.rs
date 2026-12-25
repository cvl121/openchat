//! Requests to the providers of language models over their HTTP APIs: a reply to a
//! conversation, a provider's model list, the balance of an account, a connection test.
//!
//! The providers are the rows of `src/shared/providers.js`: OpenRouter, NanoGPT, OpenAI,
//! Anthropic (Claude), Google Gemini, Local / Self-Hosted, and NovelAI. OpenRouter, NanoGPT,
//! OpenAI and Local / Self-Hosted share the OpenAI-compatible chat/completions format; Claude and
//! Gemini each have their own. NovelAI is image-only: one POST per picture, answered with a zip
//! of PNGs instead of a token stream.
//!
//! The app keeps one [`Llm`] and calls four methods on it (`src-tauri/src/commands/llm.rs`):
//! [`Llm::send_message`], [`Llm::list_models`], [`Llm::get_credits`] and
//! [`Llm::test_connection`]. Each takes the page's `config` as JSON (`config.rs` lists its
//! fields) and fails with an [`LlmError`]. The command-line agents of `openchat-agents` answer
//! the first, the second and the last of these calls too; the app picks one of the two crates
//! by provider id.
//!
//! Every request goes through the `Fetch` an `Llm` is built with. The app hands in the one that
//! follows the system proxy settings (behind a corporate proxy any other would fail on every
//! request); tests hand in a closure. Nothing in this crate opens a connection of its own.
//!
//! # The modules
//!
//! Sending a conversation and reading the reply:
//! - `request/`: the request for one reply (URL, headers, JSON body), one file per format.
//! - `send.rs`: [`Llm::send_message`]: one attempt, and the retries around it.
//! - `watch.rs`: what ends an attempt from outside, the caller's stop and the time limits.
//! - `sse.rs`: the events of a streamed response.
//! - `extract.rs`: what one payload holds (text, reasoning, images, stop reason, usage), per
//!   format.
//! - `wire.rs`: `Wire`, the three formats a reply comes in.
//!
//! What a provider offers:
//! - `catalog.rs`: [`Llm::list_models`]: fetching a provider's model list and reading it.
//! - `fallback_models.rs`: the lists that ship with the app, for when a list cannot be fetched.
//! - `pricing.rs`: [`Pricing`], and the table of list prices that ships with the app.
//! - `reference_prices.rs`: OpenRouter's public list as the source of current prices and
//!   context windows for the providers whose own lists name none.
//! - `credits.rs`: [`Llm::get_credits`]: the balance of an account.
//! - `connection_test.rs`: [`Llm::test_connection`].
//!
//! What the others stand on:
//! - `config.rs`: `Config`, the page's `config` and the one reading of each of its fields.
//! - `rules.rs`: what a model takes and refuses, read off its id.
//! - `js_compat.rs`: reading the page's loosely typed JSON (numbers, values as text).
//! - `fetch_json.rs`: a GET that answers with JSON, under a time limit.
//! - `error.rs`: [`LlmError`], and which of its messages are translated.
//!
//! # The path of one reply
//!
//! 1. `send.rs` reads from `config` whether the reply is streamed, and has `request/` build the
//!    request: `request::build_request` picks the URL and headers by provider id and the body
//!    from the file of the provider's format, asking `rules.rs` what the model accepts.
//! 2. `send.rs` makes the request through the `Fetch`. A response that is a failure becomes an
//!    `LlmError` with the provider's status and message, and may be sent again.
//! 3. A streamed response goes through `sse.rs`, which hands out one payload per event; a
//!    complete one is a single payload. NovelAI's archive is unpacked by `openchat_core::zip`.
//! 4. `extract.rs` reads each payload by its `Wire`, and `send.rs` passes what it finds to the
//!    caller's `ReplyCallbacks` as it arrives. The whole text is the result.
//!
//! A model list takes the other path: `catalog.rs` fetches the provider's list (through
//! `fetch_json.rs`) while `reference_prices.rs` brings the reference list up to date, maps the
//! entries, and fills in prices from `reference_prices.rs` and `pricing.rs`; a list that cannot
//! be fetched is answered from `fallback_models.rs`.
//!
//! # Adding a provider
//!
//! Provider ids are string literals in the `match`es below, and nothing fails to compile when
//! one is missed. Go through the whole list:
//!
//! 1. `src/shared/providers.js`: the provider's row (label, endpoint, default model, what it
//!    can do). The Rust side reads the table when `openchat-core` is built; the page reads the
//!    same one.
//! 2. `fallback_models.rs`, `FALLBACK_MODELS`: the models offered when the list cannot be
//!    fetched, the default model among them (a test fails without this entry), and
//!    `MODEL_DISPLAY_NAMES` when its ids are all there is to show.
//! 3. `request/mod.rs`, `build_request`: the URL, the headers and which body. A provider that
//!    speaks none of the existing formats gets a file of its own in `request/`.
//! 4. `wire.rs`, `Wire::of`: nothing to do for an OpenAI-compatible provider. Any other id has
//!    to be named there, or its replies are read as OpenAI's; a new format is a new variant,
//!    and then every function of `extract.rs` needs an arm for it (this the compiler checks).
//! 5. `request/openai.rs`, for an OpenAI-compatible provider: what it takes beyond the common
//!    fields is decided there by provider id.
//! 6. `catalog.rs`: `fetch_catalog` (where its model list is and how the key is sent) and
//!    `map_catalog` (its entries as `ModelInfo`). Without these it has only the fallback list.
//!    `is_key_rejection` when it reports a rejected key with a status other than 401 or 403.
//! 7. Prices, when its list names none: `pricing.rs`, `STATIC_MODEL_PRICING`, and
//!    `reference_prices.rs`, `OPENROUTER_VENDOR_TO_PROVIDER`, when OpenRouter resells its
//!    models.
//! 8. `credits.rs`, when it has an endpoint for the account's balance, and
//!    `connection_test.rs`, when a test message would cost the user something.
//! 9. `rules.rs`, for what some of its models refuse (`accepts_prefill` first: can the model
//!    continue a partial reply in place?).
//! 10. The tests: the stand-in of `tests/llm/support.rs` answers by URL, and the test files
//!     are named after the modules above.
//!
//! # Tests
//!
//! `tests/llm/` drives the crate through its public API against a stand-in for the providers
//! (a `Fetch` that is a closure), one file per module here. The `#[cfg(test)]` modules inside
//! the source files test private helpers only.

mod catalog;
mod config;
mod connection_test;
mod credits;
mod error;
mod extract;
mod fallback_models;
mod fetch_json;
mod js_compat;
mod pricing;
mod reference_prices;
mod request;
mod rules;
mod send;
mod sse;
mod watch;
mod wire;

// What the app uses: `Llm` (below) and its four methods, and the types in their signatures.
pub use catalog::ModelInfo;
pub use connection_test::ConnectionTest;
pub use error::{LlmError, LlmErrorKind};
pub use pricing::Pricing;

// Public for the integration tests in `tests/llm/` only. The app calls none of these; they are
// the pure rules and tables behind the four methods, exported so that a test can check a rule
// directly instead of through a request. Do not build on them from outside the crate without
// moving them to the block above.
pub use catalog::is_key_rejection;
pub use fallback_models::{FALLBACK_MODELS, fallback_model_ids};
pub use pricing::{STATIC_MODEL_PRICING, lookup_model_pricing};
pub use reference_prices::{ReferencePriceList, build_reference_price_list, lookup_reference_context, lookup_reference_price};
pub use rules::{
    accepts_prefill, claude_rejects_prefill, claude_rejects_sampling, claude_supports_effort, is_openai_chat_model,
    openrouter_claude_rejects_sampling,
};
pub use sse::{SseEvents, SseOptions, sse_events};

use openchat_core::http::SharedFetch;
use regex::Regex;

/// The providers, as one value the app keeps for as long as it runs (in an `Arc`): the
/// transport, and the reference price list that `list_models` fetches now and then. Nothing
/// here is shared between two `Llm`s.
pub struct Llm {
    fetch: SharedFetch,
    reference_prices: reference_prices::ReferencePrices,
}

impl Llm {
    /// `fetch` makes every request of this `Llm`.
    pub fn new(fetch: SharedFetch) -> Self {
        Self { fetch, reference_prices: reference_prices::ReferencePrices::default() }
    }
}

// One `Llm` is shared by every request the app has under way
const _: () = {
    const fn shared_between_threads<T: Send + Sync>() {}
    shared_between_threads::<Llm>();
};

/// A pattern written in this crate, compiled. Every pattern is a literal, so one that does not
/// compile is a mistake in the source, found the first time it is used.
fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).expect("a pattern that compiles")
}
