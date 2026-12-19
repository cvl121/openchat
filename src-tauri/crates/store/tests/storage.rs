//! The store, through its public face: every test of tests/storage.test.js,
//! with the same assertions. Each test has a data folder of its own (the
//! JavaScript tests shared one, and a module full of state with it).

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use openchat_core::DataFolder;
use openchat_core::data_folder::safe_child;
use openchat_core::secrets::SecretBox;
use openchat_store::{CliAgentsState, ImportCounts, Store, default_settings, map_st_preset, sanitize_filename};
use serde_json::{Map, Value, json};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant, SystemTime};
use tempfile::TempDir;

/// A new, empty data folder and the store over it (keys in plain text).
fn fresh() -> (TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path(), None);
    (dir, store)
}

/// What starting the app on a data folder does.
fn open(dir: &Path, secrets: Option<Arc<dyn SecretBox>>) -> Store {
    Store::new(DataFolder::new(dir), secrets).unwrap()
}

/// Stands in for the operating system's key store. Base64 is no encryption,
/// but the blob is not the text, which is all these tests look at.
struct Keychain {
    locked: bool,
}

impl SecretBox for Keychain {
    fn encrypt(&self, plain: &str) -> Result<String, String> {
        Ok(STANDARD.encode(plain))
    }
    fn decrypt(&self, blob: &str) -> Result<String, String> {
        if self.locked {
            return Err("denied".to_owned());
        }
        String::from_utf8(STANDARD.decode(blob).map_err(|err| err.to_string())?).map_err(|err| err.to_string())
    }
}

fn keychain() -> Option<Arc<dyn SecretBox>> {
    Some(Arc::new(Keychain { locked: false }))
}

/// Key store locked or access denied: encrypting works, decrypting fails.
fn locked_keychain() -> Option<Arc<dyn SecretBox>> {
    Some(Arc::new(Keychain { locked: true }))
}

fn object(value: Value) -> Map<String, Value> {
    value.as_object().expect("an object").clone()
}

fn user(mes: &str) -> Value {
    json!({ "name": "User", "is_user": true, "mes": mes })
}

fn texts(messages: &[Value]) -> Vec<&str> {
    messages.iter().map(|message| message["mes"].as_str().unwrap()).collect()
}

fn settings_file(dir: &Path) -> PathBuf {
    dir.join("user").join("settings.json")
}

fn names_in(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> =
        fs::read_dir(dir).unwrap().map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    names
}

fn write_lines(file: &Path, lines: &[Value]) {
    let text: String = lines.iter().map(|line| format!("{line}\n")).collect();
    fs::write(file, text).unwrap();
}

const PIXEL: &str =
    "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";

#[test]
fn settings_defaults_on_missing_file_round_trip_on_save() {
    let (_dir, store) = fresh();
    let mut fresh = store.load_settings();
    assert_eq!(fresh["activeAPI"], "openrouter");
    assert_eq!(fresh["uiMode"], "regular");
    fresh["apiKeys"]["openrouter"] = json!("sk-test");
    fresh["uiMode"] = json!("advanced");
    assert!(store.save_settings(&fresh).unwrap());
    let reloaded = store.load_settings();
    assert_eq!(reloaded["apiKeys"]["openrouter"], "sk-test");
    assert_eq!(reloaded["uiMode"], "advanced");
    // New default fields merge into older settings files
    assert!(reloaded["generationParams"]["temperature"].is_number());
}

#[test]
fn settings_feature_defaults_are_present() {
    let (_dir, store) = fresh();
    let fresh = store.load_settings();
    assert_eq!(fresh["pinnedConversations"], json!([]));
    assert_eq!(fresh["modelPricingCache"], json!({}));
    assert_eq!(fresh["showCostEstimates"], true);
}

#[test]
fn chats_list_cache_stays_fresh_across_append_and_rewrite() {
    let (_dir, store) = fresh();
    let file = store.create_chat("CacheChar", Some("User")).unwrap().file;
    let find = || store.list_chats("CacheChar").unwrap().into_iter().find(|chat| chat.file == file).unwrap();
    let first = find();
    assert_eq!(first.message_count, 0);
    store.append_message("CacheChar", &file, &user("hello cache")).unwrap();
    let after_append = find();
    assert_eq!(after_append.message_count, 1);
    assert_eq!(after_append.preview, "hello cache");
    let mut meta = after_append.metadata.clone();
    meta.insert("title".to_owned(), json!("Renamed"));
    store.rewrite_chat("CacheChar", &file, &meta, &[user("rewritten")]).unwrap();
    let after_rewrite = find();
    assert_eq!(after_rewrite.metadata["title"], "Renamed");
    assert_eq!(after_rewrite.preview, "rewritten");
    // Unchanged files return the same cached entry
    assert_eq!(find(), after_rewrite);
}

#[test]
fn settings_unread_conversations_default_to_empty_and_round_trip() {
    let (_dir, store) = fresh();
    let mut fresh = store.load_settings();
    assert_eq!(fresh["unreadConversations"], json!({}));
    fresh["unreadConversations"]["Assistant/Assistant - 2026-08-11@10h30m00s.jsonl"] = json!(true);
    store.save_settings(&fresh).unwrap();
    let reloaded = store.load_settings();
    assert_eq!(reloaded["unreadConversations"], json!({ "Assistant/Assistant - 2026-08-11@10h30m00s.jsonl": true }));
}

#[test]
fn settings_an_image_only_provider_cannot_be_the_chat_provider_but_stays_the_image_one() {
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
fn settings_novelai_image_options_get_defaults_and_dropped_sizes_and_samplers_reset() {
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
    // Settings files from before the option existed get the full default block
    assert_eq!(store.load_settings()["imageGen"]["novelai"], default_settings()["imageGen"]["novelai"]);
}

#[test]
fn settings_loaded_objects_never_alias_the_shared_defaults() {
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
fn chats_create_append_rewrite_list_search() {
    let (_dir, store) = fresh();
    let chat = store.create_chat("Hero", Some("User")).unwrap();
    assert_eq!(chat.metadata["character_name"], "Hero");
    store
        .append_message("Hero", &chat.file, &json!({ "name": "User", "is_user": true, "mes": "Hello world", "send_date": "2026-01-01" }))
        .unwrap();
    store
        .append_message(
            "Hero",
            &chat.file,
            &json!({ "name": "Hero", "is_user": false, "mes": "Greetings, traveler!", "send_date": "2026-01-01" }),
        )
        .unwrap();
    let mut loaded = store.load_chat("Hero", &chat.file).unwrap();
    assert_eq!(loaded.messages.len(), 2);

    loaded.messages[1]["mes"] = json!("Edited reply");
    loaded.messages[1]["swipes"] = json!(["Edited reply", "Alt reply"]);
    store.rewrite_chat("Hero", &chat.file, &loaded.metadata, &loaded.messages).unwrap();
    let loaded = store.load_chat("Hero", &chat.file).unwrap();
    assert_eq!(loaded.messages[1]["mes"], "Edited reply");
    assert_eq!(loaded.messages[1]["swipes"], json!(["Edited reply", "Alt reply"]));

    let chats = store.list_chats("Hero").unwrap();
    assert_eq!(chats.len(), 1);
    assert_eq!(chats[0].message_count, 2);

    let hits = store.search_chats("hello", Some("Hero")).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].index, 0);
    assert_eq!(hits[0].file, chat.file);
    assert_eq!(hits[0].title, ""); // the conversation's own title, when it has one
    // Without a folder name nothing is searched: there is no "every folder" scope
    assert_eq!(store.search_chats("hello", None).unwrap(), []);
    assert_eq!(store.search_chats("hello", Some("")).unwrap(), []);
    assert_eq!(store.search_chats("zzz-no-match", Some("Hero")).unwrap().len(), 0);
}

#[test]
fn settings_api_keys_encrypted_at_rest_when_secrets_are_provided() {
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
fn presets_default_always_present_st_field_mapping() {
    let (_dir, store) = fresh();
    let presets = store.list_presets().unwrap();
    assert_eq!(presets[0].name, "Default");
    let mut params = default_settings()["generationParams"].clone();
    params["temperature"] = json!(1.2);
    store.save_preset(&object(json!({ "name": "Creative", "generationParams": params }))).unwrap();
    let presets = store.list_presets().unwrap();
    assert_eq!(presets.iter().find(|preset| preset.name == "Creative").unwrap().generation_params["temperature"], 1.2);
    assert!(store.save_preset(&object(json!({ "name": "Default", "generationParams": {} }))).is_err());

    let mapped = map_st_preset(&json!({ "temp": 0.9, "rep_pen": 1.1, "genamt": 512, "top_k": 40 }));
    assert_eq!(mapped["temperature"], 0.9);
    assert_eq!(mapped["repetition_penalty"], 1.1);
    assert_eq!(mapped["max_tokens"], 512);
    assert_eq!(mapped["top_k"], 40);
    // No explicit context in the preset → auto context stays on
    assert_eq!(mapped["context_size_auto"], true);

    // An explicit ST context size means that context, not auto
    let with_context = map_st_preset(&json!({ "max_context": 32768 }));
    assert_eq!(with_context["context_size"], 32768);
    assert_eq!(with_context["context_size_auto"], false);
}

#[test]
fn uploads_import_copies_a_file_and_classifies_its_kind() {
    let (dir, store) = fresh();
    let src = dir.path().join("notes.md");
    fs::write(&src, "# hello").unwrap();
    let info = store.import_upload(&src).unwrap();
    assert_eq!(info.kind, "text");
    assert_eq!(info.mime, "text/markdown");
    assert_eq!(info.name, "notes.md");
    assert_eq!(info.size, 7);
    assert!(dir.path().join("uploads").join(&info.file).exists());
    // Reading a text upload returns its contents
    assert_eq!(serde_json::to_value(store.read_upload_data(&info.file).unwrap()).unwrap(), json!({ "kind": "text", "text": "# hello" }));
    // The page is handed the same fields as before
    assert_eq!(
        serde_json::to_value(&info).unwrap(),
        json!({ "file": info.file, "name": "notes.md", "mime": "text/markdown", "kind": "text", "size": 7 })
    );
}

#[test]
fn uploads_data_url_round_trips_as_an_image() {
    let (_dir, store) = fresh();
    let info = store.save_upload_data("generated", PIXEL).unwrap();
    assert_eq!(info.kind, "image");
    assert_eq!(info.mime, "image/png");
    assert!(info.file.ends_with(".png"));
    let back = store.read_upload_data(&info.file).unwrap();
    assert_eq!(back.kind, "image");
    assert_eq!(back.data_url.as_deref(), Some(PIXEL));
}

#[test]
fn uploads_rejects_non_data_url_payloads() {
    let (_dir, store) = fresh();
    assert!(store.save_upload_data("x.png", "not-a-data-url").unwrap_err().message().contains("data URL"));
}

#[test]
fn settings_failed_decryption_never_wipes_the_stored_key_blob() {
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
fn chats_exported_filenames_are_sanitized_against_traversal() {
    let (dir, store) = fresh();
    store.create_chat("Hero", Some("User")).unwrap();
    store.save_settings(&store.load_settings()).unwrap();
    let stolen = dir.path().join("stolen.json");
    assert!(store.export_chat_jsonl("Hero", "../../user/settings.json", &stolen).is_err());
    assert!(!stolen.exists());
}

#[test]
fn chats_sillytavern_jsonl_import_round_trips_messages_and_swipes() {
    let (dir, store) = fresh();
    let src = dir.path().join("st-chat.jsonl");
    write_lines(
        &src,
        &[
            json!({ "user_name": "Traveler", "character_name": "Old Name", "create_date": "2025-05-01", "chat_metadata": { "note": "x" } }),
            json!({ "name": "Traveler", "is_user": true, "mes": "Hello there", "send_date": "2025-05-01" }),
            json!({ "name": "Old Name", "is_user": false, "mes": "Well met", "send_date": "2025-05-01", "swipes": ["Well met", "Greetings"], "swipe_id": 1 }),
        ],
    );
    let imported = store.import_chat_jsonl("Hero", &src).unwrap();
    assert_eq!(imported.bad_lines, 0);
    let chat = store.load_chat("Hero", &imported.file).unwrap();
    assert_eq!(chat.metadata["character_name"], "Hero"); // rebound to the importing character
    assert_eq!(chat.metadata["user_name"], "Traveler");
    assert_eq!(chat.metadata["chat_metadata"], json!({ "note": "x" }));
    assert_eq!(chat.messages.len(), 2);
    assert_eq!(chat.messages[0]["mes"], "Hello there");
    assert_eq!(chat.messages[1]["swipes"], json!(["Well met", "Greetings"]));
    assert_eq!(chat.messages[1]["swipe_id"], 1);

    // Headerless files (every line a message) are tolerated
    write_lines(&src, &[json!({ "name": "X", "is_user": true, "mes": "solo line" })]);
    let file2 = store.import_chat_jsonl("Hero", &src).unwrap().file;
    assert_eq!(store.load_chat("Hero", &file2).unwrap().messages[0]["mes"], "solo line");

    // A malformed line is skipped and reported; the rest of the chat survives
    fs::write(
        &src,
        format!(
            "{}\n{}\ntruncated {{\"name\": \"T\", \"is_us\n{}\n",
            json!({ "user_name": "T", "character_name": "C", "chat_metadata": {} }),
            json!({ "name": "T", "is_user": true, "mes": "kept 1" }),
            json!({ "name": "C", "is_user": false, "mes": "kept 2" }),
        ),
    )
    .unwrap();
    let tolerant = store.import_chat_jsonl("Hero", &src).unwrap();
    assert_eq!(tolerant.bad_lines, 1);
    assert_eq!(texts(&store.load_chat("Hero", &tolerant.file).unwrap().messages), ["kept 1", "kept 2"]);
    assert_eq!(serde_json::to_value(&tolerant).unwrap(), json!({ "file": tolerant.file, "badLines": 1 }));

    // Entirely malformed files are still rejected
    fs::write(&src, "not json at all\n").unwrap();
    assert!(store.import_chat_jsonl("Hero", &src).unwrap_err().message().contains("JSONL"));
}

#[test]
fn settings_no_role_play_or_mode_keys_among_the_defaults() {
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
fn uploads_export_upload_copies_the_file_to_a_chosen_destination() {
    let (dir, store) = fresh();
    let info = store.save_upload_data("to-export.png", PIXEL).unwrap();
    let dest = dir.path().join("exported-copy.png");
    assert!(store.export_upload(&info.file, &dest).unwrap());
    assert!(dest.exists());
    assert_eq!(fs::read(&dest).unwrap()[..4], [0x89, 0x50, 0x4e, 0x47]);
}

#[test]
fn filenames_dot_names_and_traversal_never_escape_their_folder() {
    let (dir, store) = fresh();
    assert_eq!(sanitize_filename("."), "Unnamed");
    assert_eq!(sanitize_filename(".."), "Unnamed");
    assert_eq!(sanitize_filename(""), "Unnamed");
    assert_eq!(sanitize_filename("  "), "Unnamed");
    // Slashes are neutralized, so "../x" becomes a plain sibling-free name
    assert_eq!(sanitize_filename("../x"), ".._x");

    // The path guard is the second layer: anything that still resolves outside
    // its parent (or onto the parent itself) fails.
    let root = store.data_folder().root().to_owned();
    let parent = root.join("chats");
    assert!(safe_child(&parent, "..").is_err());
    assert!(safe_child(&parent, ".").is_err());
    assert!(safe_child(&parent, "").is_err());
    assert!(safe_child(&parent, "../user/settings.json").is_err());
    assert!(safe_child(&parent, "Hero/../../user/settings.json").is_err());
    assert!(safe_child(&parent, settings_file(&root).to_str().unwrap()).is_err()); // absolute
    assert_eq!(safe_child(&parent, "Hero").unwrap(), parent.join("Hero"));
    assert_eq!(safe_child(&parent, ".._x").unwrap(), parent.join(".._x"));

    // End to end: hostile names reach the delete/export paths without touching
    // anything outside their folder.
    let settings = settings_file(dir.path());
    store.save_settings(&store.load_settings()).unwrap();
    let before = fs::read_to_string(&settings).unwrap();
    store.create_chat("Hero", Some("User")).unwrap();
    store.delete_chat("..", "../user/settings.json").unwrap();
    store.delete_chat("Hero", "../../user/settings.json").unwrap();
    store.delete_preset("../user/settings").unwrap();
    let stolen = dir.path().join("stolen.json");
    // The name was made harmless, and names no file: "not found", on every system
    let refused = store.export_upload("../user/settings.json", &stolen).unwrap_err();
    assert!(refused.message().contains("os error 2"), "{refused}");
    assert_eq!(fs::read_to_string(&settings).unwrap(), before);
    assert!(!stolen.exists());
}

#[test]
fn settings_a_corrupt_settings_json_is_quarantined_and_its_key_blob_survives() {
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
fn settings_discard_stored_keys_drops_only_a_blob_that_cannot_be_decrypted() {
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
    let fresh = store.discard_stored_keys().unwrap();
    assert_eq!(fresh.get("apiKeysDecryptFailed"), None);
    assert_eq!(fresh.get("apiKeysEncrypted"), None);
    assert_eq!(fresh["apiKeys"], json!({}));
    assert_eq!(fresh["uiMode"], "advanced"); // every other setting survives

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

#[test]
fn settings_a_new_key_entered_while_the_keychain_is_locked_never_replaces_the_blob() {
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
fn import_data_folder_copies_assistant_chats_and_presets_only_and_skips_files_that_already_exist_locally() {
    let (dir, store) = fresh();
    let tmp = dir.path();
    let src_dir = tempfile::tempdir().unwrap();
    let src = src_dir.path();
    for sub in ["characters", "worlds", "presets", "user", "chats/Imp", "chats/Assistant"] {
        fs::create_dir_all(src.join(sub)).unwrap();
    }
    fs::write(src.join("characters").join("Imp.png"), "not read").unwrap();
    fs::write(src.join("worlds").join("imp-world.json"), json!({ "name": "Imp World", "entries": {} }).to_string()).unwrap();
    fs::write(src.join("user").join("personas.json"), json!([{ "id": "p", "name": "Imp Persona" }]).to_string()).unwrap();
    fs::write(src.join("presets").join("imp-preset.json"), json!({ "name": "Imp Preset", "generationParams": {} }).to_string()).unwrap();
    write_lines(&src.join("chats").join("Imp").join("imp.jsonl"), &[json!({ "character_name": "Imp" })]);
    write_lines(&src.join("chats").join("Assistant").join("talk.jsonl"), &[json!({ "character_name": "Assistant", "title": "theirs" })]);
    let first = store.import_data_folder(src).unwrap();
    assert_eq!(first, ImportCounts { chats: 1, presets: 1, uploads: 0, documents: 0, skipped: 0 });
    assert_eq!(serde_json::to_value(first).unwrap(), json!({ "chats": 1, "presets": 1, "uploads": 0, "documents": 0, "skipped": 0 }));
    // Role-play data in the source is not brought across
    for gone in ["characters", "worlds", "chats/Imp", "user/personas.json"] {
        assert!(!tmp.join(gone).exists(), "{gone}");
    }
    // A newer local edit must survive a second import of the same folder
    let local = tmp.join("chats").join("Assistant").join("talk.jsonl");
    write_lines(&local, &[json!({ "character_name": "Assistant", "title": "mine" })]);
    let second = store.import_data_folder(src).unwrap();
    assert_eq!(second, ImportCounts { chats: 0, presets: 0, uploads: 0, documents: 0, skipped: 2 });
    let text = fs::read_to_string(&local).unwrap();
    assert_eq!(serde_json::from_str::<Value>(text.lines().next().unwrap()).unwrap()["title"], "mine");
    assert!(store.list_presets().unwrap().iter().any(|preset| preset.name == "Imp Preset"));
    store.delete_preset("imp-preset").unwrap();
    assert!(!tmp.join("presets").join("imp-preset.json").exists());
}

#[test]
fn leftover_role_play_data_startup_migration_and_search_never_touch_it() {
    let (dir, store) = fresh();
    let tmp = dir.path();
    // What a data folder from before the split can hold. The chat folder has a
    // name the old startup migration would have renamed.
    let left = [
        tmp.join("characters").join("Old Friend.png"),
        tmp.join("worlds").join("Lore.json"),
        tmp.join("User Avatars").join("me.png"),
        tmp.join("user").join("personas.json"),
        tmp.join("chats").join("Old Friend").join("chat.jsonl"),
        tmp.join("chats").join("_archived").join("Gone").join("chat.jsonl"),
    ];
    for file in &left {
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        write_lines(file, &[json!({ "character_name": "Old Friend" }), json!({ "name": "Old Friend", "mes": "leftover-marker" })]);
    }
    let snapshot = || -> Vec<(String, SystemTime)> {
        left.iter().map(|file| (fs::read_to_string(file).unwrap(), fs::metadata(file).unwrap().modified().unwrap())).collect()
    };
    let before = snapshot();

    store.migrate_legacy_names().unwrap();
    let store = open(tmp, None);
    assert_eq!(snapshot(), before);
    // Not listed, not found: the assistant's folder is the only one searched
    assert_eq!(store.search_chats("leftover-marker", Some("Assistant")).unwrap(), []);
    assert_eq!(store.search_chats("leftover-marker", None).unwrap(), []);
    assert!(!store.list_chats("Assistant").unwrap().iter().any(|chat| chat.file == "chat.jsonl"));
    assert_eq!(snapshot(), before);
}

#[test]
fn startup_creates_only_the_folders_this_app_uses() {
    let (dir, _store) = fresh();
    assert_eq!(names_in(dir.path()), ["chats", "presets", "uploads", "user"]);
}

#[test]
fn startup_migration_preset_names_the_old_sanitizer_allowed_are_renamed_never_overwritten() {
    let (dir, store) = fresh();
    let presets = dir.path().join("presets");
    fs::write(presets.join("legacy..json"), json!({ "name": "legacy.", "generationParams": {} }).to_string()).unwrap();
    if !names_in(&presets).contains(&"legacy..json".to_owned()) {
        return; // this filesystem drops trailing dots itself
    }
    fs::write(presets.join("taken..json"), json!({ "name": "taken.", "generationParams": { "temperature": 0.1 } }).to_string()).unwrap();
    fs::write(presets.join("taken.json"), json!({ "name": "taken", "generationParams": { "temperature": 0.9 } }).to_string()).unwrap();

    store.migrate_legacy_names().unwrap();
    assert!(presets.join("legacy.json").exists());
    assert!(!names_in(&presets).contains(&"legacy..json".to_owned()));
    // Target taken: both files stay exactly as they were
    let temperature = |file: &str| {
        serde_json::from_str::<Value>(&fs::read_to_string(presets.join(file)).unwrap()).unwrap()["generationParams"]["temperature"].clone()
    };
    assert_eq!(temperature("taken..json"), 0.1);
    assert_eq!(temperature("taken.json"), 0.9);

    // Idempotent, and part of every startup
    let before = names_in(&presets);
    store.migrate_legacy_names().unwrap();
    open(dir.path(), None);
    assert_eq!(names_in(&presets), before);
}

#[test]
fn chats_writes_to_a_chat_deleted_this_session_are_dropped_instead_of_recreating_it() {
    let (dir, store) = fresh();
    let msg = user("late write");
    let chat = store.create_chat("Tomb", Some("User")).unwrap();
    let full = dir.path().join("chats").join("Tomb").join(&chat.file);
    store.append_message("Tomb", &chat.file, &msg).unwrap();
    assert!(store.delete_chat("Tomb", &chat.file).unwrap());
    // A compression or generation still in flight finishes by persisting
    let mut summarized = chat.metadata.clone();
    summarized.insert("summary".to_owned(), json!({ "text": "s" }));
    assert!(store.rewrite_chat("Tomb", &chat.file, &summarized, std::slice::from_ref(&msg)).unwrap());
    assert!(store.append_message("Tomb", &chat.file, &msg).unwrap());
    assert!(!full.exists());
    assert_eq!(store.list_chats("Tomb").unwrap().len(), 0);

    // New chats, branches (create + rewrite) and imports are unaffected
    let branch = store.create_chat("Tomb", Some("User")).unwrap();
    let mut titled = branch.metadata.clone();
    titled.insert("title".to_owned(), json!("Branch"));
    store.rewrite_chat("Tomb", &branch.file, &titled, std::slice::from_ref(&msg)).unwrap();
    store.append_message("Tomb", &branch.file, &msg).unwrap();
    let src = dir.path().join("tomb-import.jsonl");
    write_lines(&src, &[json!({ "user_name": "U", "character_name": "Tomb" }), msg.clone()]);
    let imported = store.import_chat_jsonl("Tomb", &src).unwrap();
    store.append_message("Tomb", &imported.file, &msg).unwrap();
    let listed = store.list_chats("Tomb").unwrap();
    assert_eq!(listed.iter().find(|chat| chat.file == branch.file).unwrap().message_count, 2);
    assert_eq!(listed.iter().find(|chat| chat.file == imported.file).unwrap().message_count, 2);
}

#[test]
fn chats_append_never_fuses_onto_a_partial_line_or_writes_a_headerless_file() {
    let (dir, store) = fresh();
    let folder = dir.path().join("chats").join("Crashy");
    fs::create_dir_all(&folder).unwrap();
    // A crash mid-append left the last line unterminated
    fs::write(
        folder.join("torn.jsonl"),
        format!(
            "{}\n{}\n{{\"name\":\"Crashy\",\"mes\":\"cut o",
            json!({ "character_name": "Crashy" }),
            json!({ "name": "User", "mes": "whole" })
        ),
    )
    .unwrap();
    store.append_message("Crashy", "torn.jsonl", &user("after the crash")).unwrap();
    let torn = store.load_chat("Crashy", "torn.jsonl").unwrap();
    assert_eq!(texts(&torn.messages), ["whole", "after the crash"]);
    assert_eq!(torn.bad_lines, 1); // the torn line is reported, not silently gone

    // A file that vanished from under an open chat comes back with a header
    // line, so the first message is not read as the chat's metadata
    store.append_message("Crashy", "vanished.jsonl", &user("first")).unwrap();
    let vanished = store.load_chat("Crashy", "vanished.jsonl").unwrap();
    assert_eq!(vanished.metadata, Map::new());
    assert_eq!(texts(&vanished.messages), ["first"]);
    assert_eq!(vanished.bad_lines, 0);
    assert_eq!(fs::read_to_string(folder.join("vanished.jsonl")).unwrap(), "{}\n{\"name\":\"User\",\"is_user\":true,\"mes\":\"first\"}\n");
}

#[test]
fn chats_a_list_taken_while_an_append_is_in_flight_does_not_double_count_it() {
    let (_dir, store) = fresh();
    let store = Arc::new(store);
    let chat = store.create_chat("Racer", Some("User")).unwrap();
    store.list_chats("Racer").unwrap(); // prime the cache
    for round in 1..=40u64 {
        let appending = {
            let (store, file) = (store.clone(), chat.file.clone());
            thread::spawn(move || store.append_message("Racer", &file, &user("one")).unwrap())
        };
        // The list sees the append whole or not at all, never the file without the cache
        let mid = store.list_chats("Racer").unwrap()[0].message_count;
        assert!(mid == round - 1 || mid == round, "{mid} in round {round}");
        appending.join().unwrap();
        assert_eq!(store.list_chats("Racer").unwrap()[0].message_count, round);
    }
    assert_eq!(store.load_chat("Racer", &chat.file).unwrap().messages.len(), 40);
}

/// A data folder whose trash holds every file until told to let it go.
fn with_a_slow_trash(dir: &Path) -> (DataFolder, mpsc::Receiver<()>, mpsc::Sender<()>) {
    let (entered, has_entered) = mpsc::channel();
    let (release, released) = mpsc::channel::<()>();
    let released = Mutex::new(released);
    let data = DataFolder::new(dir).with_trash(Arc::new(move |path: &Path| {
        entered.send(()).ok();
        released.lock().unwrap().recv().ok();
        fs::remove_file(path)
    }));
    (data, has_entered, release)
}

#[test]
fn chats_flush_chat_writes_waits_for_what_is_under_way_within_its_bound() {
    let dir = tempfile::tempdir().unwrap();
    let (data, in_the_trash, release) = with_a_slow_trash(dir.path());
    let store = Arc::new(Store::new(data, None).unwrap());
    let chat = store.create_chat("Flusher", Some("User")).unwrap();
    let full = dir.path().join("chats").join("Flusher").join(&chat.file);
    let messages: Vec<Value> = (0..200).map(|i| user(&format!("message {i}"))).collect();
    // A call returns when its write is on disk: nothing is left to wait for
    store.rewrite_chat("Flusher", &chat.file, &chat.metadata, &messages).unwrap();
    assert!(!store.has_pending_chat_writes());
    assert_eq!(fs::read_to_string(&full).unwrap().trim().split('\n').count(), 201);
    // Nothing under way: returns at once, and a zero bound never hangs
    assert!(store.flush_chat_writes(Duration::ZERO));

    // An operation another thread is in the middle of (here: a delete whose
    // file is on its way to the trash) is what quitting waits for
    let deleting = {
        let (store, file) = (store.clone(), chat.file.clone());
        thread::spawn(move || store.delete_chat("Flusher", &file))
    };
    in_the_trash.recv().unwrap();
    assert!(store.has_pending_chat_writes());
    let started = Instant::now();
    assert!(!store.flush_chat_writes(Duration::ZERO));
    assert!(!store.flush_chat_writes(Duration::from_millis(50)));
    assert!(started.elapsed() < Duration::from_secs(5)); // never longer than its bound
    assert!(full.exists());
    release.send(()).unwrap();
    assert!(store.flush_chat_writes(Duration::from_secs(5)));
    assert!(!store.has_pending_chat_writes());
    assert!(!full.exists()); // done by the time the flush returns
    assert!(deleting.join().unwrap().unwrap());
}

#[test]
fn chats_a_conversation_on_its_way_to_the_trash_is_not_listed_and_takes_no_writes() {
    let dir = tempfile::tempdir().unwrap();
    let (data, in_the_trash, release) = with_a_slow_trash(dir.path());
    let store = Arc::new(Store::new(data, None).unwrap());
    let chat = store.create_chat("Going", Some("User")).unwrap();
    let other = store.create_chat("Going", Some("User")).unwrap();
    let full = dir.path().join("chats").join("Going").join(&chat.file);
    let before = fs::read_to_string(&full).unwrap();
    let deleting = {
        let (store, file) = (store.clone(), chat.file.clone());
        thread::spawn(move || store.delete_chat("Going", &file))
    };
    in_the_trash.recv().unwrap();
    // Other conversations are not held up by the trash
    store.append_message("Going", &other.file, &user("meanwhile")).unwrap();
    assert!(store.append_message("Going", &chat.file, &user("late")).unwrap());
    assert!(store.rewrite_chat("Going", &chat.file, &chat.metadata, &[user("late")]).unwrap());
    assert_eq!(fs::read_to_string(&full).unwrap(), before);
    let listed = store.list_chats("Going").unwrap();
    assert_eq!(listed.iter().map(|chat| chat.file.as_str()).collect::<Vec<_>>(), [other.file.as_str()]);
    assert_eq!(listed[0].message_count, 1);
    release.send(()).unwrap();
    assert!(deleting.join().unwrap().unwrap());
    assert!(!full.exists());
}

#[test]
fn chats_appends_from_many_threads_each_land_whole() {
    let (_dir, store) = fresh();
    let store = Arc::new(store);
    let chat = store.create_chat("Crowd", Some("User")).unwrap();
    store.list_chats("Crowd").unwrap();
    let writers: Vec<_> = (0..8)
        .map(|writer| {
            let (store, file) = (store.clone(), chat.file.clone());
            thread::spawn(move || {
                for n in 0..25 {
                    store.append_message("Crowd", &file, &user(&format!("{writer}:{n} {}", "x".repeat(2000)))).unwrap();
                }
            })
        })
        .collect();
    for writer in writers {
        writer.join().unwrap();
    }
    let loaded = store.load_chat("Crowd", &chat.file).unwrap();
    assert_eq!((loaded.messages.len(), loaded.bad_lines), (200, 0));
    assert_eq!(store.list_chats("Crowd").unwrap()[0].message_count, 200);
    assert!(!store.has_pending_chat_writes());
}

#[test]
fn uploads_an_oversized_file_is_rejected_before_it_is_read() {
    let (dir, store) = fresh();
    let big = dir.path().join("huge.bin");
    fs::File::create(&big).unwrap().set_len(26 * 1024 * 1024).unwrap(); // sparse: no real 26 MB on disk
    assert!(store.import_upload(&big).unwrap_err().message().to_lowercase().contains("too large"));
    assert_eq!(names_in(&dir.path().join("uploads")), Vec::<String>::new());
}

#[test]
fn uploads_only_provider_readable_image_formats_count_as_images_pdfs_read_back_as_files_to_send() {
    let (_dir, store) = fresh();
    let read = |file: &str| serde_json::to_value(store.read_upload_data(file).unwrap()).unwrap();
    let svg = store.save_upload_data("drawing.svg", &format!("data:image/svg+xml;base64,{}", STANDARD.encode("<svg/>"))).unwrap();
    assert_eq!(svg.kind, "text"); // sent as its markup, never as an image part
    assert_eq!(read(&svg.file), json!({ "kind": "text", "text": "<svg/>" }));
    let bmp = store.save_upload_data("scan.bmp", "data:image/bmp;base64,Qk0=").unwrap();
    assert_eq!(bmp.kind, "file");
    assert_eq!(read(&bmp.file), json!({ "kind": "file" }));
    let pdf = store.save_upload_data("paper.pdf", "data:application/pdf;base64,JVBERi0=").unwrap();
    assert_eq!(pdf.kind, "file");
    assert_eq!(read(&pdf.file), json!({ "kind": "pdf", "dataURL": "data:application/pdf;base64,JVBERi0=" }));
}

#[test]
fn import_data_folder_brings_the_uploads_its_conversations_attach_and_nothing_else_from_uploads() {
    let (dir, store) = fresh();
    let tmp = dir.path();
    let src_dir = tempfile::tempdir().unwrap();
    let src = src_dir.path();
    fs::create_dir_all(src.join("chats").join("Assistant")).unwrap();
    fs::create_dir(src.join("uploads")).unwrap();
    let attach = |file: &str| json!({ "name": "User", "is_user": true, "mes": "look", "extra": { "attachments": [{ "file": file, "name": file, "kind": "image" }] } });
    write_lines(
        &src.join("chats").join("Assistant").join("pics.jsonl"),
        &[json!({}), attach("kept-1.png"), attach("missing-2.png"), attach("../escape.png")],
    );
    fs::write(src.join("uploads").join("kept-1.png"), "image bytes").unwrap();
    fs::write(src.join("uploads").join("unreferenced.png"), "someone else's").unwrap();
    fs::write(src.join("escape.png"), "outside uploads").unwrap();
    let first = store.import_data_folder(src).unwrap();
    assert_eq!(first, ImportCounts { chats: 1, presets: 0, uploads: 1, documents: 0, skipped: 0 });
    assert_eq!(fs::read_to_string(tmp.join("uploads").join("kept-1.png")).unwrap(), "image bytes");
    assert!(!tmp.join("uploads").join("unreferenced.png").exists());
    assert!(!tmp.join("escape.png").exists());
    // A conversation imported earlier without its files gets them on a second import
    fs::remove_file(tmp.join("uploads").join("kept-1.png")).unwrap();
    let second = store.import_data_folder(src).unwrap();
    assert_eq!(second, ImportCounts { chats: 0, presets: 0, uploads: 1, documents: 0, skipped: 1 });
    store.delete_chat("Assistant", "pics.jsonl").unwrap();
}

#[test]
fn chats_a_damaged_or_missing_header_line_does_not_hide_the_conversation() {
    let (dir, store) = fresh();
    let folder = dir.path().join("chats").join("Headers");
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("damaged.jsonl"), "{\"user_name\":\"U\",\"chat_met\n{\"name\":\"A\",\"mes\":\"still here\"}\n").unwrap();
    let damaged = store.load_chat("Headers", "damaged.jsonl").unwrap();
    assert_eq!(damaged.metadata, Map::new());
    assert_eq!(texts(&damaged.messages), ["still here"]);
    assert_eq!(damaged.bad_lines, 1);
    // No header at all: the first line is a message, not metadata
    fs::write(folder.join("headerless.jsonl"), "{\"name\":\"A\",\"mes\":\"first\"}\n{\"name\":\"B\",\"mes\":\"second\"}\n").unwrap();
    let headerless = store.load_chat("Headers", "headerless.jsonl").unwrap();
    assert_eq!(texts(&headerless.messages), ["first", "second"]);
    let listed = store.list_chats("Headers").unwrap();
    let mut files: Vec<&str> = listed.iter().map(|chat| chat.file.as_str()).collect();
    files.sort();
    assert_eq!(files, ["damaged.jsonl", "headerless.jsonl"]);
    assert_eq!(listed.iter().find(|chat| chat.file == "headerless.jsonl").unwrap().message_count, 2);
}

#[test]
fn search_a_line_that_is_not_a_message_does_not_end_the_scan_of_its_conversation() {
    let (dir, store) = fresh();
    let folder = dir.path().join("chats").join("Oddlines");
    fs::create_dir_all(&folder).unwrap();
    fs::write(
        folder.join("odd.jsonl"),
        "{}\nnull\n\"text\"\n{\"name\":\"A\",\"mes\":42}\n{\"name\":\"A\",\"mes\":\"oddline-needle here\"}\n",
    )
    .unwrap();
    let hits = store.search_chats("oddline-needle", Some("Oddlines")).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].index, 1); // as the conversation is loaded: null and "text" are no messages
    assert_eq!(
        serde_json::to_value(&hits[0]).unwrap(),
        json!({ "file": "odd.jsonl", "index": 1, "title": "", "name": "A", "isUser": false, "snippet": "oddline-needle here" })
    );
}

#[test]
fn import_data_folder_brings_the_library_documents_text_files_only_and_never_the_index() {
    let (dir, store) = fresh();
    let tmp = dir.path();
    let src_dir = tempfile::tempdir().unwrap();
    let src = src_dir.path();
    fs::create_dir(src.join("documents")).unwrap();
    fs::create_dir(src.join("index")).unwrap();
    fs::write(src.join("documents").join("handbook.md"), "theirs").unwrap();
    fs::write(src.join("documents").join("Notes.TXT"), "notes").unwrap();
    fs::write(src.join("documents").join("scan.pdf"), "%PDF").unwrap(); // not a library format
    fs::write(src.join("documents").join(".DS_Store"), "x").unwrap();
    fs::create_dir(src.join("documents").join("nested.md")).unwrap(); // a folder, whatever its name
    fs::write(src.join("index").join("memory.db"), "their index").unwrap();
    let first = store.import_data_folder(src).unwrap();
    assert_eq!(first, ImportCounts { chats: 0, presets: 0, uploads: 0, documents: 2, skipped: 0 });
    assert_eq!(names_in(&tmp.join("documents")), ["Notes.TXT", "handbook.md"]);
    assert!(!tmp.join("index").exists());
    // A document already here is kept as it is, and counted as skipped
    fs::write(tmp.join("documents").join("handbook.md"), "mine").unwrap();
    let second = store.import_data_folder(src).unwrap();
    assert_eq!(second, ImportCounts { chats: 0, presets: 0, uploads: 0, documents: 0, skipped: 2 });
    assert_eq!(fs::read_to_string(tmp.join("documents").join("handbook.md")).unwrap(), "mine");
}

#[test]
fn settings_recall_is_off_until_turned_on_and_its_options_survive_an_older_settings_file() {
    let (_dir, store) = fresh();
    assert_eq!(store.load_settings()["memory"], json!({ "enabled": false, "conversations": true, "documents": true }));
    let mut settings = store.load_settings();
    settings["memory"] = json!({ "enabled": true }); // written before an option existed
    store.save_settings(&settings).unwrap();
    assert_eq!(store.load_settings()["memory"], json!({ "enabled": true, "conversations": true, "documents": true }));
}

#[test]
fn a_conversation_deleted_and_then_brought_back_by_a_data_folder_import_takes_writes_again() {
    // The delete leaves a marker so that a reply still streaming cannot bring
    // the file back; the import must take that marker off, or every later
    // message would be dropped without a word
    let (dir, store) = fresh();
    let tmp = dir.path();
    let message = |mes: &str| json!({ "name": "User", "is_user": true, "mes": mes, "send_date": "" });
    let chat = store.create_chat("Assistant", Some("User")).unwrap();
    store.append_message("Assistant", &chat.file, &message("before")).unwrap();
    let src_dir = tempfile::tempdir().unwrap();
    let src = src_dir.path();
    fs::create_dir_all(src.join("chats").join("Assistant")).unwrap();
    fs::copy(tmp.join("chats").join("Assistant").join(&chat.file), src.join("chats").join("Assistant").join(&chat.file)).unwrap();
    store.delete_chat("Assistant", &chat.file).unwrap();
    store.append_message("Assistant", &chat.file, &message("dropped")).unwrap();
    assert!(!tmp.join("chats").join("Assistant").join(&chat.file).exists());

    assert_eq!(store.import_data_folder(src).unwrap().chats, 1);
    store.append_message("Assistant", &chat.file, &message("after")).unwrap();
    assert_eq!(texts(&store.load_chat("Assistant", &chat.file).unwrap().messages), ["before", "after"]);
    assert_eq!(store.list_chats("Assistant").unwrap().iter().find(|listed| listed.file == chat.file).unwrap().message_count, 2);
}

#[test]
fn a_conversation_file_is_one_whatever_the_case_of_its_extension() {
    let (dir, store) = fresh();
    let folder = dir.path().join("chats").join("Cased");
    fs::create_dir_all(&folder).unwrap();
    write_lines(
        &folder.join("Old.JSONL"),
        &[
            json!({ "user_name": "User", "character_name": "Cased", "title": "Upper" }),
            json!({ "name": "User", "is_user": true, "mes": "quokka", "send_date": "" }),
        ],
    );
    assert_eq!(store.list_chats("Cased").unwrap().iter().map(|chat| chat.file.as_str()).collect::<Vec<_>>(), ["Old.JSONL"]);
    let hits = store.search_chats("quokka", Some("Cased")).unwrap();
    assert_eq!(hits.iter().map(|hit| (hit.file.as_str(), hit.title.as_str())).collect::<Vec<_>>(), [("Old.JSONL", "Upper")]);
}

#[test]
fn chats_what_is_no_message_is_left_out_of_a_loaded_conversation_and_a_message_without_a_text_gets_an_empty_one() {
    let (dir, store) = fresh();
    let folder = dir.path().join("chats").join("Damaged");
    fs::create_dir_all(&folder).unwrap();
    fs::write(
        folder.join("odd.jsonl"),
        "{\"title\":\"T\"}\n{\"name\":\"User\",\"is_user\":true,\"mes\":\"hello\"}\nnull\n7\n\"text\"\n[1]\n{\"name\":\"A\",\"mes\":42}\n{\"name\":\"A\",\"is_user\":false}\n",
    )
    .unwrap();
    let chat = store.load_chat("Damaged", "odd.jsonl").unwrap();
    assert_eq!(chat.metadata["title"], "T");
    assert_eq!(texts(&chat.messages), ["hello", "42", ""]);
    assert_eq!(chat.bad_lines, 4);
    assert_eq!(
        serde_json::to_value(&chat).unwrap().as_object().unwrap().keys().collect::<Vec<_>>(),
        ["file", "metadata", "messages", "badLines"]
    );
}

// No such name can exist on Windows
#[cfg(not(windows))]
#[test]
fn chats_a_file_is_found_under_the_name_the_list_has_for_it() {
    let (dir, store) = fresh();
    let name = "Is it 2:1?.jsonl";
    let folder = dir.path().join("chats").join("Named");
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join(name), "{\"title\":\"T\"}\n{\"name\":\"User\",\"is_user\":true,\"mes\":\"first\"}\n").unwrap();
    assert_eq!(store.list_chats("Named").unwrap().iter().map(|chat| chat.file.as_str()).collect::<Vec<_>>(), [name]);
    let chat = store.load_chat("Named", name).unwrap();
    store.append_message("Named", name, &user("second")).unwrap();
    assert_eq!(texts(&store.load_chat("Named", name).unwrap().messages), ["first", "second"]);
    store.rewrite_chat("Named", name, &chat.metadata, &chat.messages).unwrap();
    assert_eq!(names_in(&folder), [name]); // no second file under a cleaned-up name
    store.delete_chat("Named", name).unwrap();
    store.append_message("Named", name, &user("late")).unwrap();
    assert_eq!(names_in(&folder), Vec::<String>::new());
}

#[test]
fn chats_a_conversation_put_back_from_the_trash_in_the_same_session_takes_writes_again() {
    let (dir, store) = fresh();
    let chat = store.create_chat("Restored", Some("User")).unwrap();
    let full = dir.path().join("chats").join("Restored").join(&chat.file);
    let copy = fs::read(&full).unwrap();
    store.delete_chat("Restored", &chat.file).unwrap();
    store.append_message("Restored", &chat.file, &user("late")).unwrap();
    assert!(!full.exists()); // still dropped while the file is gone
    fs::write(&full, copy).unwrap();
    store.append_message("Restored", &chat.file, &user("after")).unwrap();
    assert_eq!(texts(&store.load_chat("Restored", &chat.file).unwrap().messages), ["after"]);
}

#[test]
fn chats_an_exported_conversation_comes_back_with_its_title_instructions_model_and_summary() {
    let (dir, store) = fresh();
    let chat = store.create_chat("Trip", Some("User")).unwrap();
    let own = object(json!({
        "title": "My title",
        "authorsNote": { "text": "Answer in French", "depth": 2 },
        "model": { "provider": "openai", "model": "gpt-4o" },
        "summary": { "text": "S", "upToIndex": 1 },
    }));
    let mut metadata = chat.metadata.clone();
    metadata.extend(own.clone());
    store.rewrite_chat("Trip", &chat.file, &metadata, &[user("hi"), json!({ "name": "A", "is_user": false, "mes": "hello" })]).unwrap();
    let out = dir.path().join("trip.jsonl");
    assert!(store.export_chat_jsonl("Trip", &chat.file, &out).unwrap());
    let reimported = |store: &Store| store.load_chat("Trip", &store.import_chat_jsonl("Trip", &out).unwrap().file).unwrap().metadata;
    let back = reimported(&store);
    for (key, value) in &own {
        assert_eq!(back.get(key), Some(value), "{key}");
    }

    // A line that was left out shifts the messages the summary counts; the rest still holds
    fs::write(&out, fs::read_to_string(&out).unwrap().replacen('\n', "\nbroken\n", 1)).unwrap();
    let partial = reimported(&store);
    assert_eq!(partial.get("summary"), None);
    assert_eq!(partial["title"], "My title");

    // Values of another shape, and a provider that cannot chat, are not taken over
    let odd = object(
        json!({ "title": 7, "authorsNote": "x", "model": { "provider": "constructor", "model": "m" }, "summary": { "text": "S", "upToIndex": 99 } }),
    );
    fs::write(&out, format!("{}\n{{\"name\":\"User\",\"is_user\":true,\"mes\":\"hi\"}}\n", Value::Object(odd.clone()))).unwrap();
    let cleaned = reimported(&store);
    for key in odd.keys() {
        assert!(!cleaned.contains_key(key), "{key}");
    }
}

/// What the test below does in a process that may not write more than half a megabyte to any file.
#[cfg(unix)]
fn writes_with_little_room(dir: &Path) {
    let store = open(dir, None);
    let chat = store.create_chat("Full", Some("User")).unwrap();
    let outcome = |written: openchat_core::Result<bool>| written.map_or_else(|err| err.message().to_owned(), |_| "written".to_owned());
    let big = "x".repeat(2_000_000);
    store.rewrite_chat("Full", &chat.file, &chat.metadata, &[user("kept")]).unwrap();
    let rewrite = outcome(store.rewrite_chat("Full", &chat.file, &chat.metadata, &[user(&big)]));
    let after_rewrite: Vec<usize> = texts(&store.load_chat("Full", &chat.file).unwrap().messages).iter().map(|mes| mes.len()).collect();
    let append = outcome(store.append_message("Full", &chat.file, &user(&big)));
    let mut settings = store.load_settings();
    settings["userName"] = json!("Kept");
    store.save_settings(&settings).unwrap();
    settings["userName"] = json!(big);
    let saved = outcome(store.save_settings(&settings));
    let user_name = store.load_settings()["userName"].clone();
    let leftovers = names_in(&dir.join("chats").join("Full")).len() + names_in(&dir.join("user")).len();
    // On a line of its own: the test harness writes on the same stream
    println!(
        "\nROOM: {}",
        json!({ "rewrite": rewrite, "afterRewrite": after_rewrite, "append": append, "settings": saved, "userName": user_name, "leftovers": leftovers })
    );
}

// Needs a shell with ulimit
#[cfg(unix)]
#[test]
fn a_write_that_runs_out_of_room_fails_and_leaves_the_file_as_it_was() {
    const ROOM: &str = "OPENCHAT_STORE_TEST_ROOM";
    if let Some(dir) = std::env::var_os(ROOM) {
        return writes_with_little_room(Path::new(&dir));
    }
    // A limit on the size of a file stands in for a full disk: there too the
    // system takes what still fits, and only the write after that is an error.
    // This test runs itself again under that limit. The signal that comes with
    // the limit is ignored, as Node ignored it, so that the write fails
    // instead of ending the process.
    let room = tempfile::tempdir().unwrap();
    let run = std::process::Command::new("sh")
        .args(["-c", "trap '' XFSZ; ulimit -f 1024 && exec \"$0\" \"$@\""])
        .arg(std::env::current_exe().unwrap())
        .args(["--exact", "a_write_that_runs_out_of_room_fails_and_leaves_the_file_as_it_was", "--nocapture", "--test-threads=1"])
        .env(ROOM, room.path().join("data"))
        .output()
        .unwrap();
    let (stdout, stderr) = (String::from_utf8_lossy(&run.stdout), String::from_utf8_lossy(&run.stderr));
    assert!(run.status.success(), "{stdout}\n{stderr}");
    let line = stdout.lines().find_map(|line| line.strip_prefix("ROOM: ")).unwrap_or_else(|| panic!("no result in:\n{stdout}\n{stderr}"));
    let out: Value = serde_json::from_str(line).unwrap();
    for write in ["rewrite", "append", "settings"] {
        // EFBIG, "File too large"
        assert!(out[write].as_str().unwrap().contains("os error 27"), "{write}: {}", out[write]);
    }
    assert_eq!(out["afterRewrite"], json!([4]));
    assert_eq!(out["userName"], "Kept");
    assert_eq!(out["leftovers"], 2); // the conversation and the settings, no temporary files
}

#[test]
fn uploads_extension_is_sanitized_so_read_upload_data_always_finds_the_stored_file() {
    let (_dir, store) = fresh();
    let saved = store.save_upload_data("note.txt ", "data:text/plain;base64,aGk=").unwrap();
    assert!(saved.file.ends_with(".txt"));
    let back = store.read_upload_data(&saved.file).unwrap();
    assert_eq!((back.kind, back.text.as_deref(), back.data_url), ("text", Some("hi"), None));
}

#[test]
fn presets_case_insensitive_json_listing_mismatched_filename_deletion_and_default_guard() {
    let (dir, store) = fresh();
    let presets = dir.path().join("presets");
    fs::write(presets.join("UPPER.JSON"), json!({ "name": "Upper Preset", "generationParams": {} }).to_string()).unwrap();
    fs::write(presets.join("mismatch-file.json"), json!({ "name": "Imported Name", "generationParams": {} }).to_string()).unwrap();
    let names = || store.list_presets().unwrap().into_iter().map(|preset| preset.name).collect::<Vec<_>>();
    assert!(names().contains(&json!("Upper Preset")));
    assert!(names().contains(&json!("Imported Name")));
    store.delete_preset("Imported Name").unwrap();
    assert!(!names().contains(&json!("Imported Name")));
    store.delete_preset("Upper Preset").unwrap();
    assert!(!names().contains(&json!("Upper Preset")));
    assert!(store.save_preset(&object(json!({ "name": "Default.", "generationParams": {} }))).is_err());
}

#[test]
fn set_cli_agents_preserves_salvaged_api_keys_encrypted_when_settings_json_on_disk_is_corrupt() {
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

// --- The command-line agent switches (from tests/cliAgents.test.js: the part that is the store's) ---

#[test]
fn switches_are_off_at_first_and_a_save_from_the_page_cannot_turn_them_on() {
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
fn switches_set_by_the_app_outlive_a_page_save_and_going_off_takes_the_provider_back() {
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
