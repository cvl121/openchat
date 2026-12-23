//! Settings: the defaults, a file loaded over them, what a load repairs, and what a save
//! writes. The API keys and the command-line agent switches have files of their own.

use crate::support::{fresh, names_in, settings_file};
use openchat_store::default_settings;
use serde_json::json;
use std::fs;

#[test]
fn without_a_file_the_defaults_are_loaded_and_a_save_is_read_back() {
    let (_dir, store) = fresh();
    let mut settings = store.load_settings();
    assert_eq!(settings["activeAPI"], "openrouter");
    assert_eq!(settings["uiMode"], "regular");
    settings["apiKeys"]["openrouter"] = json!("sk-test");
    settings["uiMode"] = json!("advanced");
    assert!(store.save_settings(&settings).unwrap());
    let reloaded = store.load_settings();
    assert_eq!(reloaded["apiKeys"]["openrouter"], "sk-test");
    assert_eq!(reloaded["uiMode"], "advanced");
    // New default fields merge into older settings files
    assert!(reloaded["generationParams"]["temperature"].is_number());
}

#[test]
fn pinned_conversations_the_pricing_cache_and_cost_estimates_have_defaults() {
    let (_dir, store) = fresh();
    let settings = store.load_settings();
    assert_eq!(settings["pinnedConversations"], json!([]));
    assert_eq!(settings["modelPricingCache"], json!({}));
    assert_eq!(settings["showCostEstimates"], true);
}

#[test]
fn unread_conversations_start_empty_and_are_read_back() {
    let (_dir, store) = fresh();
    let mut settings = store.load_settings();
    assert_eq!(settings["unreadConversations"], json!({}));
    settings["unreadConversations"]["Assistant/Assistant - 2026-08-11@10h30m00s.jsonl"] = json!(true);
    store.save_settings(&settings).unwrap();
    let reloaded = store.load_settings();
    assert_eq!(reloaded["unreadConversations"], json!({ "Assistant/Assistant - 2026-08-11@10h30m00s.jsonl": true }));
}

#[test]
fn the_defaults_hold_no_persona_character_or_app_mode_keys() {
    // This app has one assistant and one mode: no setting may bring a second of either back
    let defaults = default_settings();
    for key in [
        "appMode",
        "activePersonaId",
        "characterPersonas",
        "pinnedCharacters",
        "systemPromptOverride",
        "reminderPrompt",
        "lastCharacterFilename",
    ] {
        assert!(!defaults.contains_key(key), "{key}");
    }
    assert_eq!(defaults["requestImageOutput"], false);
}

#[test]
fn a_loaded_object_shares_nothing_with_the_next_one_or_with_the_defaults() {
    let (_dir, store) = fresh();
    let mut first = store.load_settings();
    first["apiKeys"]["openrouter"] = json!("polluted");
    first["pinnedConversations"].as_array_mut().unwrap().push(json!("x.jsonl"));
    let second = store.load_settings();
    assert_eq!(second["apiKeys"].get("openrouter"), None);
    assert_eq!(second["pinnedConversations"], json!([]));
    assert_eq!(default_settings()["pinnedConversations"], json!([]));
}

#[test]
fn recall_is_off_until_turned_on_and_an_option_missing_from_the_file_gets_its_default() {
    let (_dir, store) = fresh();
    assert_eq!(store.load_settings()["memory"], json!({ "enabled": false, "conversations": true, "documents": true }));
    let mut settings = store.load_settings();
    settings["memory"] = json!({ "enabled": true }); // written before an option existed
    store.save_settings(&settings).unwrap();
    assert_eq!(store.load_settings()["memory"], json!({ "enabled": true, "conversations": true, "documents": true }));
}

#[test]
fn an_image_only_provider_cannot_be_the_chat_provider_but_stays_the_image_one() {
    let (dir, store) = fresh();
    fs::write(
        settings_file(dir.path()),
        json!({ "activeAPI": "novelai", "imageGen": { "enabled": true, "provider": "novelai", "model": "" } }).to_string(),
    )
    .unwrap();
    let settings = store.load_settings();
    assert_eq!(settings["activeAPI"], "openrouter");
    assert_eq!(settings["imageGen"]["provider"], "novelai");
}

#[test]
fn novelai_options_get_their_defaults_and_a_size_or_sampler_that_no_longer_exists_is_reset() {
    let (dir, store) = fresh();
    fs::write(
        settings_file(dir.path()),
        json!({ "imageGen": { "enabled": true, "provider": "novelai", "model": "", "novelai": { "size": "nope", "steps": 40, "sampler": "bogus" } } }).to_string(),
    )
    .unwrap();
    let settings = store.load_settings();
    let nai = &settings["imageGen"]["novelai"];
    assert_eq!(nai["size"], "portrait");
    assert_eq!(nai["sampler"], "k_euler_ancestral");
    assert_eq!(nai["steps"], 40); // user's valid value kept
    assert_eq!(nai["scale"], 5); // missing field filled from defaults
    assert_eq!(nai["ucPreset"], true);
    fs::remove_file(settings_file(dir.path())).unwrap();
    // Without a settings file the whole default block is there
    assert_eq!(store.load_settings()["imageGen"]["novelai"], default_settings()["imageGen"]["novelai"]);
}

#[test]
fn values_of_another_shape_do_not_break_loading() {
    let (dir, store) = fresh();
    let file = settings_file(dir.path());
    fs::write(
        &file,
        r#"{"activeAPI":["openai"],"generationParams":"x","chatStyle":null,"memory":7,"imageGen":{"provider":5,"novelai":{"size":3}},"cliAgents":{"enabled":"yes"},"apiKeys":null}"#,
    )
    .unwrap();
    let settings = store.load_settings();
    assert_eq!(settings["activeAPI"], "openrouter");
    assert_eq!(settings["generationParams"]["temperature"], 0.7);
    assert_eq!(settings["chatStyle"], json!({ "fontSize": 14 }));
    assert_eq!(settings["memory"], json!({ "enabled": false, "conversations": true, "documents": true }));
    assert_eq!(settings["imageGen"]["provider"], "");
    assert_eq!(settings["imageGen"]["novelai"]["size"], "portrait");
    assert_eq!(settings["cliAgents"], json!({ "enabled": false, "dataAccess": false }));
    // A file that is JSON but no object is as corrupt as one that is not JSON
    fs::write(&file, "[1,2]").unwrap();
    assert_eq!(store.load_settings(), default_settings());
    let backups = names_in(&dir.path().join("user")).into_iter().filter(|name| name.starts_with("settings.json.corrupt-")).count();
    assert_eq!(backups, 1);
}

#[test]
fn a_saved_file_is_indented_by_two_spaces_and_keeps_fields_the_app_does_not_know() {
    let (dir, store) = fresh();
    let mut settings = store.load_settings();
    settings.insert("somethingNew".to_owned(), json!({ "kept": [1, 2] }));
    settings.insert("apiKeys".to_owned(), json!({ "openai": "sk" }));
    store.save_settings(&settings).unwrap();
    let text = fs::read_to_string(settings_file(dir.path())).unwrap();
    // Two spaces, no newline at the end: JSON.stringify(value, null, 2)
    assert!(text.starts_with("{\n  \"language\": \"system\",\n  \"lastSeenVersion\": \"\","), "{text}");
    assert!(text.contains("\n  \"uiScale\": 1,\n"));
    assert!(text.contains("\n    \"temperature\": 0.7,\n    \"top_p\": 1,\n"));
    // What the caller does not decide comes last: the switches, then the keys
    assert!(text.ends_with(
        "\n  \"somethingNew\": {\n    \"kept\": [\n      1,\n      2\n    ]\n  },\n  \"cliAgents\": {\n    \"enabled\": false,\n    \"dataAccess\": false\n  },\n  \"apiKeys\": {\n    \"openai\": \"sk\"\n  }\n}"
    ), "{text}");
    assert_eq!(store.load_settings()["somethingNew"], json!({ "kept": [1, 2] }));
}
