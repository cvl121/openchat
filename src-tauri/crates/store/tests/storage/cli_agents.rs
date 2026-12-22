//! The command-line agent switches (`settings.cliAgents`). They let the app start a program on
//! the user's computer, so the page must not be able to turn them on: they change only through
//! `Store::set_cli_agents`, which the app calls after a native confirmation, and a save from
//! the page writes them back as the file has them.

use crate::support::{fresh, open, settings_file};
use openchat_store::CliAgentsState;
use serde_json::{Value, json};
use std::fs;

#[test]
fn the_switches_are_off_at_first_and_a_save_from_the_page_cannot_turn_them_on() {
    let (_dir, store) = fresh();
    assert_eq!(store.load_settings()["cliAgents"], json!({ "enabled": false, "dataAccess": false }));
    let mut from_page = store.load_settings();
    from_page.insert("cliAgents".into(), json!({ "enabled": true, "dataAccess": true }));
    from_page.insert("activeAPI".into(), json!("claude-code"));
    store.save_settings(&from_page).unwrap();
    let after = store.load_settings();
    assert_eq!(after["cliAgents"], json!({ "enabled": false, "dataAccess": false }));
    // ...and with the agents off, an agent is not a provider the app starts on
    assert_eq!(after["activeAPI"], json!("openrouter"));
    assert_eq!(store.cli_agents_state(), CliAgentsState { enabled: false, data_access: false });
}

#[test]
fn switches_set_by_the_app_outlive_a_save_from_the_page_and_going_off_takes_the_provider_back() {
    let (_dir, store) = fresh();
    let on = CliAgentsState { enabled: true, data_access: true };
    assert_eq!(store.set_cli_agents(on).unwrap(), on);
    // A page save keeps what the user confirmed, whatever it sends
    let mut from_page = store.load_settings();
    from_page.insert("cliAgents".into(), json!({ "enabled": false, "dataAccess": false }));
    from_page.insert("activeAPI".into(), json!("claude-code"));
    store.save_settings(&from_page).unwrap();
    assert_eq!(store.load_settings()["cliAgents"], json!({ "enabled": true, "dataAccess": true }));
    assert_eq!(store.load_settings()["activeAPI"], json!("claude-code"));
    // Off: data access goes with it, and the provider falls back
    let off = store.set_cli_agents(CliAgentsState { enabled: false, data_access: true }).unwrap();
    assert_eq!(off, CliAgentsState { enabled: false, data_access: false });
    assert_eq!(store.load_settings()["activeAPI"], json!("openrouter"));
}

#[test]
fn the_page_cannot_switch_the_agents_on_and_an_agent_is_chosen_only_while_they_are() {
    let (dir, store) = fresh();
    let mut settings = store.load_settings();
    settings.insert("cliAgents".to_owned(), json!({ "enabled": true, "dataAccess": true }));
    settings.insert("activeAPI".to_owned(), json!("claude-code"));
    store.save_settings(&settings).unwrap();
    assert_eq!(store.cli_agents_state(), CliAgentsState::default());
    let loaded = store.load_settings();
    assert_eq!(loaded["cliAgents"], json!({ "enabled": false, "dataAccess": false }));
    assert_eq!(loaded["activeAPI"], "openrouter");

    // Data access means nothing without the agents themselves
    assert_eq!(store.set_cli_agents(CliAgentsState { enabled: false, data_access: true }).unwrap(), CliAgentsState::default());
    let on = CliAgentsState { enabled: true, data_access: true };
    assert_eq!(store.set_cli_agents(on).unwrap(), on);
    assert_eq!(store.cli_agents_state(), on);
    let mut settings = store.load_settings();
    settings.insert("activeAPI".to_owned(), json!("claude-code"));
    settings.insert("cliAgents".to_owned(), json!({ "enabled": false }));
    store.save_settings(&settings).unwrap();
    assert_eq!(store.load_settings()["cliAgents"], json!({ "enabled": true, "dataAccess": true }));
    assert_eq!(store.load_settings()["activeAPI"], "claude-code");

    // Switched off: the conversation is not left pointing at an agent
    store.set_cli_agents(CliAgentsState::default()).unwrap();
    assert_eq!(store.load_settings()["activeAPI"], "openrouter");
    // A store that has not read the file yet reads it for the switches
    store.set_cli_agents(on).unwrap();
    let again = open(dir.path(), None);
    assert_eq!(again.cli_agents_state(), on);
}

#[test]
fn switching_the_agents_keeps_the_key_blob_of_a_corrupt_settings_file() {
    let (dir, store) = fresh();
    let file = settings_file(dir.path());
    fs::write(&file, "{\"apiKeysEncrypted\": \"SALVAGED_BLOB\", broken").unwrap();
    store.set_cli_agents(CliAgentsState { enabled: true, data_access: false }).unwrap();
    let written: Value = serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
    assert_eq!(written["apiKeysEncrypted"], "SALVAGED_BLOB");
    assert_eq!(written["cliAgents"], json!({ "enabled": true, "dataAccess": false }));
    assert_eq!(store.cli_agents_state(), CliAgentsState { enabled: true, data_access: false });
    assert_eq!(serde_json::to_value(store.cli_agents_state()).unwrap(), json!({ "enabled": true, "dataAccess": false }));
}
