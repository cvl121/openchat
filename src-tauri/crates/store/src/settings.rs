//! Settings: user/settings.json. Defaults, loading (merging what the file has
//! over the defaults, and repairing what an older version left), saving, the
//! API keys (encrypted with a key the operating system keeps, where there is
//! one), and the two command-line agent switches, which only the app itself
//! may change, never the page.
//!
//! The settings are the page's document: a JSON object here, written back
//! with every field it came with.

use crate::js::{self, Object};
use crate::{Store, lock};
use openchat_core::Result;
use openchat_core::data_folder::write_file_atomic;
use openchat_core::shared::{is_cli_agent, novelai, provider};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::fs;
use std::path::PathBuf;
use std::sync::LazyLock;
use std::time::{SystemTime, UNIX_EPOCH};

/// The generation parameters a new install (and the "Default" preset) has.
pub fn default_generation_params() -> Object {
    js::object(json!({
        // Reasoning models spend part of this thinking before the reply starts; a
        // smaller default cut ordinary answers off mid-sentence. Still within the
        // output limit of every model in the fallback lists.
        "max_tokens": 4096,
        "context_size": 16384,
        // Match the selected model's advertised max context when the provider
        // reports one; context_size is the fallback for models that don't.
        "context_size_auto": true,
        "temperature": 0.7,
        "top_p": 1,
        "top_k": 0,
        "frequency_penalty": 0,
        "presence_penalty": 0,
        "repetition_penalty": 1,
        "stop_sequences": [],
        "stream_response": true,
        // Reasoning-model thinking: 'auto' (model default) | 'none' | 'low' | 'medium' | 'high'
        "reasoning_effort": "auto",
        "min_p": 0,
        "top_a": 0,
        "typical_p": 1,
        "tfs": 1,
        "mirostat_mode": 0,
        "mirostat_tau": 5,
        "mirostat_eta": 0.1,
        "seed": -1,
    }))
}

/// The provider a new install talks to, and the one fallen back on when the
/// settings name one that cannot chat.
const DEFAULT_API: &str = "openrouter";

/// The image settings a new install starts with, as the settings file holds them.
fn novelai_defaults() -> Value {
    let mut defaults = serde_json::to_value(&novelai().defaults).unwrap_or_else(|_| json!({}));
    // The table has the scale as a float; in a settings file it is `5`
    js::whole_numbers(&mut defaults);
    defaults
}

/// The settings of a new install. A fresh value every time: nothing a caller
/// does to it reaches the next one.
pub fn default_settings() -> Object {
    js::object(json!({
        "language": "system", // UI language: system | en | es | zh-CN | ja
        "lastSeenVersion": "", // last app version launched; drives the What's New dialog
        "chatSystemPrompt": "", // the assistant's system prompt ('' = built-in default)
        "requestImageOutput": false, // ask the chat model itself for image responses (advanced)
        // Dedicated image generation (the image button): provider '' = same as chat.
        // Per-provider options live alongside, keyed by provider id.
        "imageGen": { "enabled": false, "provider": "", "model": "", "novelai": novelai_defaults() },
        // Summarize older messages so long chats stop resending the full history
        "chatCompression": { "enabled": true, "afterMessages": 60, "prompt": "" },
        // Recall (openchat-memory): passages from earlier conversations and from
        // the document library that bear on the question are added to the prompt.
        // Off until the user turns it on: it sends text from other conversations
        // to whichever provider answers.
        "memory": { "enabled": false, "conversations": true, "documents": true },
        "appFontSize": 13, // base UI font size (px)
        "appFontFamily": "system", // system | serif | rounded | mono
        "activeAPI": DEFAULT_API,
        "userName": "User",
        "theme": "system", // system | light | dark
        "uiMode": "regular", // regular | advanced
        "uiScale": 1,
        "apiKeys": {},
        "models": {}, // per-provider selected model
        "baseURLs": {}, // per-provider base URL overrides (advanced)
        "generationParams": default_generation_params(),
        "activePresetName": "Default",
        // Chat text size (px). Settings saved before the role-play split may also
        // carry quote/action/narrative colours here; they are no longer used.
        "chatStyle": { "fontSize": 14 },
        "sendOnEnter": true,
        "textButtons": false, // short text labels instead of icon buttons
        "unreadConversations": {}, // "Assistant/<file>.jsonl" -> true (reply finished while backgrounded)
        "modelContextCache": {}, // "provider|modelId" -> advertised max context (0 = provider doesn't report one)
        "modelPricingCache": {}, // "provider|modelId" -> {inPerM, outPerM} USD per million tokens
        "pinnedConversations": [], // conversation files pinned to the top of the sidebar
        "showCostEstimates": true, // estimate per-reply cost from token counts and known model pricing
        "showThinking": true, // display reasoning-model thinking blocks above replies
        "updateCheck": true, // daily version check against GitHub Releases
        "skippedUpdateVersion": "", // release the user chose to ignore
        "developerMode": false,
        // Command-line agents (Claude Code, Codex CLI). Only the app itself
        // changes this, after asking the user in a native dialog: see set_cli_agents.
        "cliAgents": { "enabled": false, "dataAccess": false },
        "onboardingComplete": false,
        "sidebarWidth": 280,
        "chatInputHeight": 38, // user-resizable input bar base height (px; the page clamps to >= 38)
    }))
}

/// The command-line agent switches: whether the agents may be started, and
/// whether they may read the data folder.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CliAgentsState {
    pub enabled: bool,
    pub data_access: bool,
}

impl CliAgentsState {
    /// Data access means nothing while the agents are off.
    fn clean(self) -> Self {
        Self { enabled: self.enabled, data_access: self.enabled && self.data_access }
    }

    /// What a settings file has for the switches: on only where it says exactly `true`.
    fn from_value(value: Option<&Value>) -> Self {
        let is_true = |key: &str| value.and_then(|v| v.as_object()).and_then(|map| map.get(key)) == Some(&Value::Bool(true));
        Self { enabled: is_true("enabled"), data_access: is_true("dataAccess") }.clean()
    }

    fn to_value(self) -> Value {
        json!({ "enabled": self.enabled, "dataAccess": self.data_access })
    }
}

/// What the store remembers about the settings file between calls.
#[derive(Default)]
pub(crate) struct SettingsState {
    /// The command-line agent switches. Starting a program on the user's
    /// computer is not something a page may switch on for itself: the value
    /// is what the settings file holds, it changes only through
    /// `set_cli_agents` (the app, after a native confirmation), and
    /// `save_settings` writes it back whatever the page sent. `None` until
    /// the file has been read.
    cli_agents: Option<CliAgentsState>,
    /// The corrupt contents already copied aside this session.
    quarantined: Option<String>,
}

static KEY_BLOB: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#""apiKeysEncrypted"\s*:\s*"((?:[^"\\]|\\.)*)""#).expect("a valid pattern"));

impl Store {
    fn settings_path(&self) -> PathBuf {
        self.data.root().join("user").join("settings.json")
    }

    /// Salvage what we can from a settings.json that failed to parse: the file
    /// is copied aside (never silently replaced by defaults on the next save)
    /// and the encrypted API-key blob is pulled out by pattern so the user's
    /// keys survive even when the surrounding JSON is damaged. Returns the
    /// blob, or `None`.
    fn quarantine_corrupt_settings(&self, state: &mut SettingsState, text: &str, reason: &str) -> Option<String> {
        let file = self.settings_path();
        // Settings are re-read several times per session (startup, update checks);
        // one backup per distinct corrupt file is enough
        if state.quarantined.as_deref() != Some(text) {
            let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_millis());
            let mut backup = file.clone().into_os_string();
            backup.push(format!(".corrupt-{now}"));
            let backup = PathBuf::from(backup);
            let _ = fs::copy(&file, &backup);
            state.quarantined = Some(text.to_owned());
            eprintln!("[storage] settings.json is corrupt ({reason}); copied to {}", backup.display());
        }
        let escaped = KEY_BLOB.captures(text)?.get(1)?.as_str();
        let blob = match js::parse(&format!("\"{escaped}\"")) {
            Ok(Value::String(blob)) => blob,
            _ => escaped.to_owned(),
        };
        (!blob.is_empty()).then_some(blob)
    }

    /// Decrypt the stored key blob into settings.apiKeys. API keys are
    /// encrypted at rest with the operating system's key store; when
    /// decryption is unavailable or fails the opaque blob is kept as it is
    /// and apiKeysDecryptFailed is set, so a later save can't wipe the keys
    /// it still holds.
    fn apply_stored_keys(&self, settings: &mut Object) {
        settings.shift_remove("apiKeysDecryptFailed");
        if !js::truthy(settings.get("apiKeysEncrypted")) {
            return;
        }
        let mut decrypted = None;
        if let Some(secrets) = &self.secrets {
            let opened = match settings.get("apiKeysEncrypted").and_then(Value::as_str) {
                Some(blob) => secrets.decrypt(blob).and_then(|plain| js::parse(&plain).map_err(|err| err.to_string())),
                None => Err("the stored blob is not text".to_owned()),
            };
            match opened {
                Ok(value) => decrypted = Some(value),
                Err(err) => eprintln!("[storage] could not decrypt stored API keys: {err}"),
            }
        }
        match decrypted {
            Some(keys @ (Value::Object(_) | Value::Array(_))) => {
                let mut all = js::spread(settings.get("apiKeys"));
                js::merge(&mut all, js::spread(Some(&keys)));
                settings.insert("apiKeys".to_owned(), Value::Object(all));
                settings.shift_remove("apiKeysEncrypted");
            }
            // Blob kept as it is; save_settings must not re-encrypt over it
            _ => {
                settings.insert("apiKeysDecryptFailed".to_owned(), Value::Bool(true));
            }
        }
    }

    /// The command-line agent switches as the settings file has them.
    pub fn cli_agents_state(&self) -> CliAgentsState {
        self.cli_agents_locked(&mut lock(&self.settings))
    }

    fn cli_agents_locked(&self, state: &mut SettingsState) -> CliAgentsState {
        if state.cli_agents.is_none() {
            self.load_locked(state);
        }
        state.cli_agents.unwrap_or_default()
    }

    /// Change the command-line agent switches. For the app only, after the
    /// user confirmed in a native dialog; never reachable with a value the
    /// page chose unasked.
    pub fn set_cli_agents(&self, next: CliAgentsState) -> Result<CliAgentsState> {
        let value = next.clean();
        let mut state = lock(&self.settings);
        let file = self.settings_path();
        let mut raw = Object::new();
        if file.exists() {
            let text = String::from_utf8_lossy(&fs::read(&file)?).into_owned();
            match js::parse(&text) {
                Ok(Value::Object(parsed)) => raw = parsed,
                Ok(_) => {}
                Err(err) => {
                    if let Some(salvaged) = self.quarantine_corrupt_settings(&mut state, &text, &err.to_string()) {
                        raw.insert("apiKeysEncrypted".to_owned(), Value::String(salvaged));
                    }
                }
            }
        }
        raw.insert("cliAgents".to_owned(), value.to_value());
        // With the agents off, a conversation must not be left pointing at one
        if !value.enabled && raw.get("activeAPI").and_then(Value::as_str).is_some_and(is_cli_agent) {
            raw.insert("activeAPI".to_owned(), json!(DEFAULT_API));
        }
        write_file_atomic(&file, js::stringify_pretty(&raw).as_bytes())?;
        state.cli_agents = Some(value);
        Ok(value)
    }

    /// The settings: the file's values over the defaults, with what an older
    /// version left behind repaired (a provider that no longer exists, a size
    /// the image provider dropped) and the API keys decrypted. Never fails: a
    /// missing file gives the defaults, a damaged one is copied aside and
    /// gives the defaults plus whatever keys could be salvaged.
    pub fn load_settings(&self) -> Object {
        self.load_locked(&mut lock(&self.settings))
    }

    fn load_locked(&self, state: &mut SettingsState) -> Object {
        let mut base = default_settings();
        state.cli_agents = Some(CliAgentsState::default());
        let Ok(bytes) = fs::read(self.settings_path()) else {
            return base; // no settings file yet
        };
        let text = String::from_utf8_lossy(&bytes);
        let raw = match js::parse(&text) {
            Ok(Value::Object(raw)) => raw,
            other => {
                let reason = other.err().map_or_else(|| "not an object".to_owned(), |err| err.to_string());
                if let Some(blob) = self.quarantine_corrupt_settings(state, &text, &reason) {
                    // The salvaged blob is usually intact: decrypt it so the keys keep
                    // working. If that fails it stays marked undecrypted, and
                    // save_settings refuses to overwrite it.
                    base.insert("apiKeysEncrypted".to_owned(), Value::String(blob));
                    self.apply_stored_keys(&mut base);
                }
                return base;
            }
        };

        // The file's groups of options over the defaults' own, so that an option
        // added since the file was written has its default
        let over_defaults = |key: &str| {
            let mut group = js::spread(base.get(key));
            js::merge(&mut group, js::spread(raw.get(key)));
            group
        };
        let generation_params = over_defaults("generationParams");
        let chat_style = over_defaults("chatStyle");
        let chat_compression = over_defaults("chatCompression");
        let memory = over_defaults("memory");
        let mut image_gen = over_defaults("imageGen");
        let mut nai = js::spread(base.get("imageGen").and_then(|group| group.get("novelai")));
        js::merge(&mut nai, js::spread(raw.get("imageGen").and_then(|group| group.as_object()).and_then(|group| group.get("novelai"))));
        // A size or sampler NovelAI dropped would 400 every generation
        if !nai.get("size").and_then(Value::as_str).is_some_and(|size| novelai().sizes.contains_key(size)) {
            nai.insert("size".to_owned(), Value::String(novelai().defaults.size.clone()));
        }
        if !nai.get("sampler").and_then(Value::as_str).is_some_and(|sampler| novelai().samplers.contains_key(sampler)) {
            nai.insert("sampler".to_owned(), Value::String(novelai().defaults.sampler.clone()));
        }
        image_gen.insert("novelai".to_owned(), Value::Object(nai));
        if js::truthy(image_gen.get("provider")) && image_gen.get("provider").and_then(Value::as_str).and_then(provider).is_none() {
            image_gen.insert("provider".to_owned(), Value::String(String::new()));
        }
        let agents = CliAgentsState::from_value(raw.get("cliAgents"));

        let mut settings = base;
        js::merge(&mut settings, raw);
        for (key, group) in [
            ("generationParams", generation_params),
            ("chatStyle", chat_style),
            ("chatCompression", chat_compression),
            ("memory", memory),
            ("imageGen", image_gen),
        ] {
            settings.insert(key.to_owned(), Value::Object(group));
        }
        settings.insert("cliAgents".to_owned(), agents.to_value());
        state.cli_agents = Some(agents);

        // Settings saved by older versions may name a provider that no longer
        // exists: fall back to the default rather than break the page.
        // Image-only providers (NovelAI) can't chat, so they never qualify.
        // A command-line agent is a valid choice only while the agents are on.
        let active = settings.get("activeAPI").and_then(Value::as_str);
        let agent_chosen = agents.enabled && active.is_some_and(is_cli_agent);
        let can_chat = active.and_then(provider).is_some_and(|chosen| !chosen.image_only);
        if !agent_chosen && !can_chat {
            settings.insert("activeAPI".to_owned(), json!(DEFAULT_API));
        }
        self.apply_stored_keys(&mut settings);
        settings
    }

    /// Write the settings. Two things are not the caller's to decide: the
    /// command-line agent switches (written as the file already has them),
    /// and an encrypted key blob that could not be decrypted (kept as it is,
    /// so the keys in it are not lost to a save made while the key store was
    /// locked). Always `Ok(true)`, as the page expects.
    pub fn save_settings(&self, settings: &Object) -> Result<bool> {
        self.save_locked(&mut lock(&self.settings), settings)
    }

    fn save_locked(&self, state: &mut SettingsState, settings: &Object) -> Result<bool> {
        let mut out = settings.clone();
        let api_keys = out.shift_remove("apiKeys");
        let encrypted_blob = out.shift_remove("apiKeysEncrypted");
        let decrypt_failed = out.shift_remove("apiKeysDecryptFailed");
        // Not the caller's to change (see SettingsState)
        out.shift_remove("cliAgents");
        out.insert("cliAgents".to_owned(), self.cli_agents_locked(state).to_value());

        let key_names = js::keys(api_keys.as_ref());
        let has_blob = js::truthy(encrypted_blob.as_ref());
        if let Some(secrets) = &self.secrets {
            if has_blob && (js::truthy(decrypt_failed.as_ref()) || key_names.is_empty()) {
                // load_settings could not decrypt the blob (key store locked or
                // denied, or the file was corrupt). Re-encrypting whatever keys are
                // in memory would replace every key the blob still holds: keep it as
                // it is, and log any keys entered this session so the user knows
                // they were not stored.
                if !key_names.is_empty() {
                    eprintln!(
                        "[storage] refusing to overwrite the undecryptable API-key blob; keys for {} were not saved",
                        key_names.join(", ")
                    );
                }
                out.extend(encrypted_blob.map(|blob| ("apiKeysEncrypted".to_owned(), blob)));
            } else if !key_names.is_empty() {
                let blob = secrets.encrypt(&js::stringify(&api_keys))?;
                out.insert("apiKeysEncrypted".to_owned(), Value::String(blob));
            }
            // No keys, no blob: an encrypted empty map would only be one more thing
            // that can fail to decrypt later and flag keys that never existed
        } else {
            out.extend(api_keys.map(|keys| ("apiKeys".to_owned(), keys)));
            if has_blob {
                // Plaintext mode with a leftover blob: keep it so a later run
                // that has a key store can still recover those keys.
                out.extend(encrypted_blob.map(|blob| ("apiKeysEncrypted".to_owned(), blob)));
            }
        }
        write_file_atomic(&self.settings_path(), js::stringify_pretty(&out).as_bytes())?;
        Ok(true)
    }

    /// Give up on a key blob that can no longer be decrypted (key store entry
    /// reset, data folder moved to another machine or user). Until it is gone
    /// `save_settings` keeps it and drops every newly typed key, so this is
    /// the only way back to working key storage. A blob that still decrypts
    /// is left alone. Returns the settings as `load_settings` now reports them.
    pub fn discard_stored_keys(&self) -> Result<Object> {
        let mut state = lock(&self.settings);
        let mut settings = self.load_locked(&mut state);
        if js::truthy(settings.get("apiKeysDecryptFailed")) {
            settings.shift_remove("apiKeysEncrypted");
            settings.shift_remove("apiKeysDecryptFailed");
            self.save_locked(&mut state, &settings)?;
        }
        Ok(self.load_locked(&mut state))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use openchat_core::DataFolder;

    fn store() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(DataFolder::new(dir.path()), None).unwrap();
        (dir, store)
    }

    #[test]
    fn the_defaults_are_written_as_the_old_app_wrote_them() {
        // Whole numbers have no ".0", and the keys come in the old order
        let params = js::stringify(&default_generation_params());
        assert_eq!(
            params,
            r#"{"max_tokens":4096,"context_size":16384,"context_size_auto":true,"temperature":0.7,"top_p":1,"top_k":0,"frequency_penalty":0,"presence_penalty":0,"repetition_penalty":1,"stop_sequences":[],"stream_response":true,"reasoning_effort":"auto","min_p":0,"top_a":0,"typical_p":1,"tfs":1,"mirostat_mode":0,"mirostat_tau":5,"mirostat_eta":0.1,"seed":-1}"#
        );
        let settings = default_settings();
        assert_eq!(
            js::stringify(&settings["imageGen"]),
            r#"{"enabled":false,"provider":"","model":"","novelai":{"size":"portrait","steps":28,"scale":5,"sampler":"k_euler_ancestral","ucPreset":true,"negativePrompt":""}}"#
        );
        assert_eq!(settings.keys().next().map(String::as_str), Some("language"));
        assert_eq!(settings.keys().next_back().map(String::as_str), Some("chatInputHeight"));
        assert_eq!(settings.len(), 35);
        assert!(provider(settings["activeAPI"].as_str().unwrap()).is_some());
    }

    #[test]
    fn a_saved_file_has_the_old_layout_and_keeps_fields_it_does_not_know() {
        let (dir, store) = store();
        let mut settings = store.load_settings();
        settings.insert("somethingNew".to_owned(), json!({ "kept": [1, 2] }));
        settings.insert("apiKeys".to_owned(), json!({ "openai": "sk" }));
        store.save_settings(&settings).unwrap();
        let text = fs::read_to_string(dir.path().join("user").join("settings.json")).unwrap();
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

    #[test]
    fn the_page_cannot_switch_the_agents_on_and_an_agent_is_chosen_only_while_they_are() {
        let (_dir, store) = store();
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
        let again = Store::new(store.data_folder().clone(), None).unwrap();
        assert_eq!(again.cli_agents_state(), on);
    }

    #[test]
    fn values_of_another_shape_do_not_break_loading() {
        let (dir, store) = store();
        let file = dir.path().join("user").join("settings.json");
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
        let backups = crate::file_names(&dir.path().join("user"))
            .unwrap()
            .into_iter()
            .filter(|name| name.starts_with("settings.json.corrupt-"))
            .count();
        assert_eq!(backups, 1);
    }
}
