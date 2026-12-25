//! The model lists that ship with the app (`src/fallback_models.rs`), and their agreement with
//! the provider table of `src/shared/providers.js`.

use crate::support::{config, every_provider};
use openchat_core::shared::{provider, providers};
use openchat_llm::{FALLBACK_MODELS, fallback_model_ids};
use serde_json::json;

#[test]
fn every_provider_has_a_fallback_list_that_holds_its_default_model_and_no_list_is_left_over() {
    // Key sets must match exactly: a fallback list for a removed provider is stale
    let mut known: Vec<&str> = providers().keys().map(String::as_str).collect();
    let mut covered: Vec<&str> = FALLBACK_MODELS.iter().map(|(id, _)| *id).collect();
    known.sort_unstable();
    covered.sort_unstable();
    assert_eq!(known, covered);
    for (id, row) in providers() {
        if row.default_model.is_empty() {
            assert!(fallback_model_ids(id).is_empty(), "{id} has no default model so should carry no static fallback list");
        } else {
            assert!(!fallback_model_ids(id).is_empty(), "no fallback models for {id}");
            assert!(fallback_model_ids(id).contains(&row.default_model.as_str()), "default model of {id} missing from fallbacks");
        }
    }
}

#[test]
fn the_claude_fallback_list_holds_only_ids_that_are_still_served() {
    assert!(!fallback_model_ids("claude").iter().any(|id| id.starts_with("claude-3-5-")));
    assert!(fallback_model_ids("claude").contains(&"claude-opus-5-5"));
}

#[test]
fn a_provider_the_table_does_not_know_has_no_fallback_models() {
    assert!(fallback_model_ids("no-such-provider").is_empty());
}

#[tokio::test]
async fn novelai_list_models_is_the_static_catalog_every_entry_an_image_model() {
    let server = every_provider();
    let models = server.llm.list_models(&config(json!({ "provider": "novelai" }))).await.unwrap();
    assert_eq!(models.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), fallback_model_ids("novelai"));
    assert!(models.iter().all(|m| m.image_output));
    assert!(models.iter().any(|m| m.id == provider("novelai").unwrap().default_model));
    assert_eq!(models.iter().find(|m| m.id == "nai-diffusion-4-5-full").unwrap().name, "NAI Diffusion V4.5 Full");
    // Nothing was fetched for it
    assert_eq!(server.requests(), 0);
}
