//! The tables of `src/shared/*.js`, read out at build time (see build.rs):
//! one home for them, the JavaScript modules the page imports.

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::LazyLock;

/// `APP_NAME`, `GITHUB_REPO`, `ASSISTANT_NAME`.
pub mod names {
    include!(concat!(env!("OUT_DIR"), "/names.rs"));
}

/// One row of `PROVIDERS` (src/shared/providers.js), where its fields are explained.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Provider {
    pub label: String,
    #[serde(rename = "baseURL")]
    pub base_url: String,
    #[serde(default)]
    pub requires_key: bool,
    #[serde(default)]
    pub default_model: String,
    #[serde(rename = "keyURL", default)]
    pub key_url: String,
    #[serde(rename = "authURL", default)]
    pub auth_url: Option<String>,
    #[serde(default)]
    pub image_gen: bool,
    #[serde(default)]
    pub image_only: bool,
    #[serde(default)]
    pub pdf_input: bool,
}

/// One row of `CLI_AGENTS` (src/shared/cliAgents.js).
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CliAgent {
    pub label: String,
    pub command: String,
    #[serde(default)]
    pub requires_key: bool,
    #[serde(default)]
    pub default_model: String,
    #[serde(default)]
    pub models: Vec<String>,
    pub context: u64,
    #[serde(rename = "homeURL")]
    pub home_url: String,
    pub sign_in: String,
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq)]
pub struct Size {
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq)]
pub struct Range {
    pub min: f64,
    pub max: f64,
}

/// `NOVELAI_DEFAULTS`: the image settings a new install starts with.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct NovelAiDefaults {
    pub size: String,
    pub steps: u32,
    pub scale: f64,
    pub sampler: String,
    pub uc_preset: bool,
    pub negative_prompt: String,
}

/// The `NOVELAI_*` tables.
#[derive(Debug, Clone, Deserialize)]
pub struct NovelAi {
    pub sizes: IndexMap<String, Size>,
    /// id → display name
    pub samplers: IndexMap<String, String>,
    pub steps: Range,
    pub scale: Range,
    pub defaults: NovelAiDefaults,
}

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

/// Every provider reached over an API, in the table's order.
pub fn providers() -> &'static IndexMap<String, Provider> {
    &TABLES.providers
}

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

pub fn novelai() -> &'static NovelAi {
    &TABLES.novelai
}

/// The command-line agents, in the table's order.
pub fn cli_agents() -> &'static IndexMap<String, CliAgent> {
    &TABLES.cli_agents
}

pub fn cli_agent(id: &str) -> Option<&'static CliAgent> {
    TABLES.cli_agents.get(id)
}

pub fn is_cli_agent(id: &str) -> bool {
    TABLES.cli_agents.contains_key(id)
}

/// What the document library takes in: plain-text formats, by extension
/// (lower case, no dot). A PDF or an office file needs a parser this app
/// does not have.
pub const DOCUMENT_EXTENSIONS: &[&str] = &[
    "txt", "md", "markdown", "rst", "tex", "csv", "tsv", "log", "json", "xml", "yaml", "yml", "toml", "ini", "html", "htm", "css", "js",
    "mjs", "cjs", "jsx", "ts", "tsx", "py", "rb", "go", "rs", "java", "kt", "swift", "c", "h", "cpp", "hpp", "cs", "php", "sh", "sql",
    "lua", "r",
];

pub fn document_extensions() -> &'static [&'static str] {
    DOCUMENT_EXTENSIONS
}

/// Extension → MIME type for the image formats the app stores and sends, in
/// the order a type is looked up by (png before the two spellings of jpeg).
pub const IMAGE_MIME: &[(&str, &str)] =
    &[("png", "image/png"), ("jpg", "image/jpeg"), ("jpeg", "image/jpeg"), ("webp", "image/webp"), ("gif", "image/gif")];

/// The MIME type of an image extension (lower case, no dot) the app stores and sends.
pub fn image_mime(extension: &str) -> Option<&'static str> {
    IMAGE_MIME.iter().find(|(known, _)| *known == extension).map(|(_, mime)| *mime)
}

/// code → { key → string }, for i18n.rs.
pub(crate) fn locales() -> &'static IndexMap<String, HashMap<String, String>> {
    &TABLES.locales
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tables_are_the_javascript_ones() {
        assert_eq!(names::APP_NAME, "OpenChat");
        assert_eq!(names::ASSISTANT_NAME, "Assistant");
        assert_eq!(provider("openrouter").unwrap().base_url, "https://openrouter.ai/api/v1");
        assert!(provider("openrouter").unwrap().auth_url.is_some());
        assert!(provider("novelai").unwrap().image_only);
        assert!(!chat_provider_ids().contains(&"novelai"));
        assert!(image_provider_ids().contains(&"novelai"));
        assert_eq!(cli_agent("claude-code").unwrap().command, "claude");
        assert!(is_cli_agent("codex-cli") && !is_cli_agent("openai"));
        assert!(novelai().sizes.contains_key(&novelai().defaults.size));
        assert!(novelai().samplers.contains_key(&novelai().defaults.sampler));
        assert_eq!(image_mime("jpg"), Some("image/jpeg"));
        assert!(document_extensions().contains(&"md"));
        let mut unique = DOCUMENT_EXTENSIONS.to_vec();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), DOCUMENT_EXTENSIONS.len());
    }
}
