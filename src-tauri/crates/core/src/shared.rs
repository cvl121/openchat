//! The tables of `src/shared/*.js`, which the page imports and this side reads too: the
//! providers, the NovelAI image options, the command-line agents, the locales, and a few names.
//! They are not written out here. `build.rs` runs `shared-tables.mjs` with Node when the crate
//! is built, and this module parses what it printed, so each table has one home and the two
//! sides cannot drift apart.
//!
//! Only what comes from those files belongs in this module. A table that the Rust side alone
//! needs has a module of its own ([`crate::document_types`], [`crate::image_types`]).
//!
//! To add a table: export it in `shared-tables.mjs` (its header lists the steps), then give
//! `Tables` a field for it, with a type that matches its rows, and an accessor below.

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::LazyLock;

/// The plain names both sides use, as constants that `build.rs` writes (`names.rs` in
/// `OUT_DIR`): `APP_NAME`, `GITHUB_REPO`, `ASSISTANT_NAME`. Their values are in
/// `src/shared/appInfo.js` and `src/shared/assistant.js`. The crate's root re-exports them.
pub mod names {
    include!(concat!(env!("OUT_DIR"), "/names.rs"));
}

/// One row of `PROVIDERS` (`src/shared/providers.js`): a provider reached over its API.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Provider {
    /// The provider's name, as the user sees it.
    pub label: String,
    /// The endpoint requests go to unless the user has set another.
    #[serde(rename = "baseURL")]
    pub base_url: String,
    /// Whether an API key must be there before anything is sent.
    #[serde(default)]
    pub requires_key: bool,
    /// The model that is selected until the user picks another.
    #[serde(default)]
    pub default_model: String,
    /// The page where the user gets an API key.
    #[serde(rename = "keyURL", default)]
    pub key_url: String,
    /// The provider's browser sign-in page, where it can hand this app a key without the user
    /// pasting one (`openchat-auth`). `None`: the provider offers no such sign-in.
    #[serde(rename = "authURL", default)]
    pub auth_url: Option<String>,
    /// Whether it can be chosen as the provider that generates images.
    #[serde(default)]
    pub image_gen: bool,
    /// Whether it generates images and cannot chat: left out of the chat-provider lists.
    #[serde(default)]
    pub image_only: bool,
    /// Whether an attached PDF is sent to the model as a file. Elsewhere the model learns only
    /// the file's name.
    #[serde(default)]
    pub pdf_input: bool,
}

/// One row of `CLI_AGENTS` (`src/shared/cliAgents.js`): a command-line program the user
/// installed and signed in to, which the app can ask for a reply (`openchat-agents`).
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CliAgent {
    /// The program's name, as the user sees it.
    pub label: String,
    /// The program's file name, as it is looked for on `PATH`. It comes from this table alone,
    /// never from the page.
    pub command: String,
    /// Whether an API key is needed: false for every agent, because the user signs in with the
    /// program itself. The field is there because the page reads this table and the provider
    /// table through the same code.
    #[serde(default)]
    pub requires_key: bool,
    /// The model asked for when the user chose none (empty: whatever the program is set to).
    #[serde(default)]
    pub default_model: String,
    /// The model names the program accepts, for the model list.
    #[serde(default)]
    pub models: Vec<String>,
    /// How many tokens every model the program offers can take: decides how much of a
    /// conversation is sent.
    pub context: u64,
    /// The page where the user gets the program.
    #[serde(rename = "homeURL")]
    pub home_url: String,
    /// What the user types in a terminal to sign in.
    pub sign_in: String,
}

/// An image size in pixels: one entry of `NOVELAI_SIZES`.
#[derive(Debug, Clone, Copy, Deserialize, PartialEq)]
pub struct ImageSize {
    /// Pixels across.
    pub width: u32,
    /// Pixels down.
    pub height: u32,
}

/// The values a numeric setting may take, both ends included (`NOVELAI_STEPS`, `NOVELAI_SCALE`).
#[derive(Debug, Clone, Copy, Deserialize, PartialEq)]
pub struct NumberRange {
    /// The smallest value allowed.
    pub min: f64,
    /// The largest value allowed.
    pub max: f64,
}

/// `NOVELAI_DEFAULTS`: the image settings a new install starts with.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct NovelAiDefaults {
    /// A key of [`NovelAi::sizes`].
    pub size: String,
    /// How many sampling steps.
    pub steps: u32,
    /// The prompt guidance scale.
    pub scale: f64,
    /// A key of [`NovelAi::samplers`].
    pub sampler: String,
    /// Whether NovelAI's own list of undesired content is put before the user's.
    pub uc_preset: bool,
    /// The user's own undesired content.
    pub negative_prompt: String,
}

/// The `NOVELAI_*` tables of `src/shared/providers.js`: what the image settings offer.
#[derive(Debug, Clone, Deserialize)]
pub struct NovelAi {
    /// The canvas sizes on offer, id → pixels.
    pub sizes: IndexMap<String, ImageSize>,
    /// The samplers on offer, id → display name.
    pub samplers: IndexMap<String, String>,
    /// The step counts a request may ask for.
    pub steps: NumberRange,
    /// The guidance scales a request may ask for.
    pub scale: NumberRange,
    /// The settings a new install starts with.
    pub defaults: NovelAiDefaults,
}

/// What `shared-tables.mjs` prints, apart from `names` (those become constants in `build.rs`).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Tables {
    locales: IndexMap<String, HashMap<String, String>>,
    providers: IndexMap<String, Provider>,
    novelai: NovelAi,
    cli_agents: IndexMap<String, CliAgent>,
}

static TABLES: LazyLock<Tables> = LazyLock::new(|| {
    serde_json::from_str(include_str!(concat!(env!("OUT_DIR"), "/shared.json"))).expect("the shared tables written by build.rs")
});

/// Every provider reached over an API, id → row, in the table's order.
pub fn providers() -> &'static IndexMap<String, Provider> {
    &TABLES.providers
}

/// The provider with this id, if the table has one.
pub fn provider(id: &str) -> Option<&'static Provider> {
    TABLES.providers.get(id)
}

/// Provider ids usable as the chat model (everything that is not image-only).
pub fn chat_provider_ids() -> Vec<&'static str> {
    TABLES.providers.iter().filter(|(_, p)| !p.image_only).map(|(id, _)| id.as_str()).collect()
}

/// Provider ids selectable as the dedicated image-generation provider.
pub fn image_provider_ids() -> Vec<&'static str> {
    TABLES.providers.iter().filter(|(_, p)| p.image_gen).map(|(id, _)| id.as_str()).collect()
}

/// The NovelAI image options.
pub fn novelai() -> &'static NovelAi {
    &TABLES.novelai
}

/// The command-line agents, id → row, in the table's order.
pub fn cli_agents() -> &'static IndexMap<String, CliAgent> {
    &TABLES.cli_agents
}

/// The command-line agent with this id, if the table has one.
pub fn cli_agent(id: &str) -> Option<&'static CliAgent> {
    TABLES.cli_agents.get(id)
}

/// Whether `id` names a command-line agent and not a provider reached over an API. The two
/// tables share no id, so a model's provider id alone says which crate answers for it.
pub fn is_cli_agent(id: &str) -> bool {
    TABLES.cli_agents.contains_key(id)
}

/// The dictionaries, locale code → { key → string }, for [`crate::i18n`].
pub(crate) fn locales() -> &'static IndexMap<String, HashMap<String, String>> {
    &TABLES.locales
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_table_is_read_from_the_shared_modules() {
        assert_eq!(names::APP_NAME, "OpenChat");
        assert_eq!(names::ASSISTANT_NAME, "Assistant");
        assert!(names::GITHUB_REPO.contains('/'));
        assert_eq!(provider("openrouter").unwrap().base_url, "https://openrouter.ai/api/v1");
        assert!(provider("openrouter").unwrap().auth_url.is_some());
        assert!(!provider("local").unwrap().requires_key);
        assert!(chat_provider_ids().contains(&"local"));
        assert!(provider("novelai").unwrap().image_only);
        assert!(!chat_provider_ids().contains(&"novelai"));
        assert!(image_provider_ids().contains(&"novelai"));
        assert_eq!(cli_agent("claude-code").unwrap().command, "claude");
        assert!(is_cli_agent("codex-cli") && !is_cli_agent("openai"));
        assert!(novelai().sizes.contains_key(&novelai().defaults.size));
        assert!(novelai().samplers.contains_key(&novelai().defaults.sampler));
        assert!(locales().contains_key("en"));
    }

    #[test]
    fn no_id_is_both_a_provider_and_a_command_line_agent() {
        assert!(cli_agents().keys().all(|id| provider(id).is_none()));
    }
}
