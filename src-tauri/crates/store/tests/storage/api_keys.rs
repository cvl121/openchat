//! The API keys in the settings file: encrypted where there is a key store, never lost to a
//! key store that is locked or to a file that is damaged.

use crate::support::{keychain, locked_keychain, names_in, open, settings_file};
use serde_json::{Value, json};
use std::fs;

#[test]
fn with_a_key_store_the_keys_are_encrypted_in_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path(), keychain());
    let mut settings = store.load_settings();
    settings["apiKeys"]["openai"] = json!("sk-secret");
    store.save_settings(&settings).unwrap();
    let text = fs::read_to_string(settings_file(dir.path())).unwrap();
    let on_disk: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(on_disk.get("apiKeys"), None);
    assert!(!text.contains("sk-secret"));
    let reloaded = store.load_settings();
    assert_eq!(reloaded["apiKeys"]["openai"], "sk-secret");
}

#[test]
fn a_save_after_a_failed_decryption_keeps_the_stored_blob() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path(), keychain());
    let mut settings = store.load_settings();
    settings["apiKeys"] = json!({ "openai": "sk-keepme" });
    store.save_settings(&settings).unwrap();
    // Key store locked or denied: decryption fails
    let store = open(dir.path(), locked_keychain());
    let locked = store.load_settings();
    assert_eq!(locked["apiKeys"], json!({}));
    assert!(locked["apiKeysEncrypted"].as_str().is_some_and(|blob| !blob.is_empty())); // blob survived the load
    store.save_settings(&locked).unwrap(); // must not re-encrypt the empty map over the blob
    let store = open(dir.path(), keychain());
    assert_eq!(store.load_settings()["apiKeys"]["openai"], "sk-keepme");
}

#[test]
fn a_key_typed_while_the_key_store_is_locked_never_replaces_the_blob() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path(), keychain());
    let mut settings = store.load_settings();
    settings["apiKeys"] = json!({ "openai": "sk-keepme", "claude": "sk-me-too" });
    store.save_settings(&settings).unwrap();
    let store = open(dir.path(), locked_keychain());
    let mut locked = store.load_settings();
    assert_eq!(locked["apiKeysDecryptFailed"], true);
    locked["apiKeys"] = json!({ "gemini": "typed-while-locked" });
    store.save_settings(&locked).unwrap(); // must not encrypt {gemini} over {openai, claude}
    let store = open(dir.path(), keychain());
    let back = store.load_settings();
    assert_eq!(back["apiKeys"]["openai"], "sk-keepme");
    assert_eq!(back["apiKeys"]["claude"], "sk-me-too");
    assert_eq!(back.get("apiKeysDecryptFailed"), None);
}

#[test]
fn a_corrupt_settings_file_is_copied_aside_and_its_key_blob_survives() {
    let dir = tempfile::tempdir().unwrap();
    let file = settings_file(dir.path());
    let store = open(dir.path(), keychain());
    let mut settings = store.load_settings();
    settings["apiKeys"] = json!({ "openai": "sk-survivor" });
    settings["uiMode"] = json!("advanced");
    store.save_settings(&settings).unwrap();
    let good = fs::read_to_string(&file).unwrap();
    let blob = serde_json::from_str::<Value>(&good).unwrap()["apiKeysEncrypted"].clone();
    // Truncate the file mid-way: valid blob, invalid JSON
    let corrupt = format!("{},\n  \"trailing\": ", &good[..good.rfind('}').unwrap()]);
    fs::write(&file, &corrupt).unwrap();
    let list_backups =
        || names_in(&dir.path().join("user")).into_iter().filter(|name| name.starts_with("settings.json.corrupt-")).collect::<Vec<_>>();

    // Key store unavailable: the salvaged blob is kept as it is and marked
    let store = open(dir.path(), locked_keychain());
    let mut locked = store.load_settings();
    assert_eq!(locked["uiMode"], "regular"); // defaults for everything else
    assert_eq!(locked["apiKeysEncrypted"], blob);
    assert_eq!(locked["apiKeysDecryptFailed"], true);
    assert_eq!(locked["apiKeys"], json!({}));
    assert_eq!(list_backups().len(), 1);
    assert_eq!(fs::read_to_string(dir.path().join("user").join(&list_backups()[0])).unwrap(), corrupt);
    // Re-reading the same corrupt file does not pile up more backups
    store.load_settings();
    assert_eq!(list_backups().len(), 1);
    // Saving (even with a new key typed in) keeps the undecrypted blob intact
    locked["apiKeys"] = json!({ "gemini": "new-key" });
    store.save_settings(&locked).unwrap();
    let store = open(dir.path(), keychain());
    assert_eq!(store.load_settings()["apiKeys"]["openai"], "sk-survivor");

    // Key store available: the keys come straight back out of the corrupt file,
    // unflagged: there is nothing for the user to discard
    fs::write(&file, &corrupt).unwrap();
    let recovered = store.load_settings();
    assert_eq!(recovered["apiKeys"]["openai"], "sk-survivor");
    assert_eq!(recovered.get("apiKeysDecryptFailed"), None);
    assert_eq!(recovered.get("apiKeysEncrypted"), None);
    store.save_settings(&recovered).unwrap();
    assert_eq!(store.load_settings()["apiKeys"]["openai"], "sk-survivor");
}

#[test]
fn discarding_drops_only_a_blob_that_cannot_be_decrypted() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path(), keychain());
    let mut settings = store.load_settings();
    settings["apiKeys"] = json!({ "openai": "sk-old" });
    settings["uiMode"] = json!("advanced");
    store.save_settings(&settings).unwrap();

    // A blob that still decrypts is not touched
    assert_eq!(store.discard_stored_keys().unwrap()["apiKeys"]["openai"], "sk-old");

    let store = open(dir.path(), locked_keychain());
    assert_eq!(store.load_settings()["apiKeysDecryptFailed"], true);
    let after = store.discard_stored_keys().unwrap();
    assert_eq!(after.get("apiKeysDecryptFailed"), None);
    assert_eq!(after.get("apiKeysEncrypted"), None);
    assert_eq!(after["apiKeys"], json!({}));
    assert_eq!(after["uiMode"], "advanced"); // every other setting survives

    // Keys typed afterwards are stored again
    let store = open(dir.path(), keychain());
    let mut next = store.load_settings();
    next["apiKeys"] = json!({ "gemini": "typed-after-discard" });
    store.save_settings(&next).unwrap();
    assert_eq!(store.load_settings()["apiKeys"], json!({ "gemini": "typed-after-discard" }));

    // Plaintext mode with a leftover blob: same escape hatch
    let store = open(dir.path(), None);
    assert_eq!(store.load_settings()["apiKeysDecryptFailed"], true);
    assert_eq!(store.discard_stored_keys().unwrap().get("apiKeysDecryptFailed"), None);
}
