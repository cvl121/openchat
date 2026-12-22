//! What this crate takes for granted about the provider table (`src/shared/providers.js`, read
//! through `openchat_core::shared`): the facts a request, a model list or a default depends on.
//! The table's own tests are `tests/providers.test.js`.

use openchat_core::shared::{chat_provider_ids, image_provider_ids, provider, providers};

#[test]
fn every_provider_is_reached_over_https_and_needs_a_key() {
    for (id, row) in providers() {
        assert!(row.base_url.starts_with("https://"), "{id}");
        assert!(row.requires_key, "{id}");
    }
}

#[test]
fn default_models_point_at_gemini_3_1_pro() {
    assert_eq!(provider("openrouter").unwrap().default_model, "google/gemini-3.1-pro-preview");
    assert_eq!(provider("nanogpt").unwrap().default_model, "google/gemini-3.1-pro-preview");
    assert_eq!(provider("gemini").unwrap().default_model, "gemini-3.1-pro-preview");
}

#[test]
fn novelai_is_image_only_and_hidden_from_chat_providers_image_providers_include_it() {
    assert!(provider("novelai").unwrap().image_only);
    assert!(!chat_provider_ids().contains(&"novelai"));
    assert!(chat_provider_ids().contains(&"openrouter"));
    assert_eq!(image_provider_ids(), ["openrouter", "gemini", "novelai"]);
}
