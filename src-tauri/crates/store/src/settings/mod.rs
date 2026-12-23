//! Settings: `user/settings.json`. Defaults, loading (merging what the file has
//! over the defaults, and repairing what an older version left), saving, the
//! API keys (encrypted with a key the operating system keeps, where there is
//! one), and the two command-line agent switches, which only the app itself
//! may change, never the page.
//!
//! The settings are the page's document: a JSON object here, written back
//! with every field it came with. The fields the app knows, with what each is for, are listed
//! in the submodule `defaults`.
//!
//! # What the page does not decide
//!
//! The page is untrusted, and it sends the whole settings object on every save. Two things in
//! it are therefore not taken from the page:
//! - `cliAgents`, the switches that let the app start a program on the user's computer. The
//!   value is the one the file holds; it changes only in [`Store::set_cli_agents`], which the
//!   app calls after the user confirmed in a native dialog. [`Store::save_settings`] writes it
//!   back whatever the page sent.
//! - An encrypted key blob that could not be decrypted. A save keeps it as it is, so the keys
//!   in it are not lost to a save made while the key store was locked.
//!
//! # The API keys
//!
//! Three fields carry them, and each lives in a different place:
//!
//! | field                  | in the file                  | in the object the page has          |
//! |------------------------|------------------------------|-------------------------------------|
//! | `apiKeys`              | only without a key store     | always: `{ provider id: key }`      |
//! | `apiKeysEncrypted`     | with a key store, if any key | only while it cannot be decrypted   |
//! | `apiKeysDecryptFailed` | never                        | `true` while it cannot be decrypted |
//!
//! - With a key store (`Store::new` was given a `SecretBox`), a save encrypts `apiKeys` as one
//!   blob of text, writes it as `apiKeysEncrypted` and leaves `apiKeys` out of the file. A load
//!   decrypts the blob back into `apiKeys` and drops `apiKeysEncrypted` from what it returns.
//! - When a load finds a blob it cannot open (no key store, the key store refuses, the blob is
//!   damaged), it returns the blob as it is under `apiKeysEncrypted` and sets
//!   `apiKeysDecryptFailed`. The page shows that, and sends both fields back with its next
//!   save. That save writes the blob back untouched and does not store keys typed meanwhile:
//!   encrypting them would replace every key the blob still holds. The flag itself is never
//!   written.
//! - [`Store::discard_stored_keys`] is the way out when the blob will never open again: it
//!   drops the blob, after which keys are stored again.
//! - Without a key store, `apiKeys` is written in plain text, and a blob left by a run that
//!   had one is kept next to it for a later run that has one again.
//!
//! # A file that cannot be read
//!
//! A `settings.json` that is not JSON, or is JSON but no object, is never silently replaced by
//! the defaults: it is copied aside as `settings.json.corrupt-<time in ms>` (once for each
//! distinct content), and the key blob is fished out of the damaged text by pattern, so the
//! user's keys survive a damaged file.

mod defaults;

pub(crate) use defaults::default_generation_params;
pub use defaults::default_settings;

use crate::Store;
use crate::js_compat;
use crate::json_format::{Object, stringify, stringify_pretty};
use defaults::DEFAULT_API;
use openchat_core::Result;
use openchat_core::data_folder::write_file_atomic;
use openchat_core::js_compat::{parse_json, truthy};
use openchat_core::shared::{is_cli_agent, novelai, provider};
use openchat_core::sync::lock;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::fs;
use std::path::PathBuf;
use std::sync::LazyLock;
use std::time::{SystemTime, UNIX_EPOCH};

/// The settings field that holds the API keys in plain text: `{ provider id: key }`.
const API_KEYS: &str = "apiKeys";
/// The settings field that holds the API keys as one encrypted blob of text.
const API_KEYS_ENCRYPTED: &str = "apiKeysEncrypted";
/// The settings field that tells the page the blob could not be decrypted. Never written to
/// the file.
const API_KEYS_DECRYPT_FAILED: &str = "apiKeysDecryptFailed";
/// The settings field that holds the command-line agent switches.
const CLI_AGENTS: &str = "cliAgents";
/// The settings field that names the provider the app chats with.
const ACTIVE_API: &str = "activeAPI";

/// The command-line agent switches: whether the agents may be started, and
/// whether they may read the data folder. Both are off until the user turns them on. In JSON:
/// `{ "enabled": …, "dataAccess": … }`, the value of the settings' `cliAgents`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CliAgentsState {
    /// Whether the app may start a command-line agent (Claude Code, Codex CLI) for a reply.
    pub enabled: bool,
    /// Whether an agent that is started may read the documents, conversations and uploads of
    /// the data folder. Never true while `enabled` is false.
    pub data_access: bool,
}

impl CliAgentsState {
    /// The switches as they are stored: data access means nothing while the agents are off, so
    /// it is off with them.
    fn normalized(self) -> Self {
        Self { enabled: self.enabled, data_access: self.enabled && self.data_access }
    }

    /// What a settings file has for the switches: on only where it says exactly `true`. A
    /// value of any other shape (a text, a number, a missing field) is off: nothing a damaged
    /// or hand-edited file holds can read as consent.
    fn from_value(value: Option<&Value>) -> Self {
        let is_true = |key: &str| value.and_then(|v| v.as_object()).and_then(|map| map.get(key)) == Some(&Value::Bool(true));
        Self { enabled: is_true("enabled"), data_access: is_true("dataAccess") }.normalized()
    }

    /// The switches as the settings' `cliAgents` holds them.
    fn to_value(self) -> Value {
        json!({ "enabled": self.enabled, "dataAccess": self.data_access })
    }
}

/// What the store remembers about the settings file between calls. It sits in a mutex of the
/// [`Store`], and every public method here holds that lock for the whole of its work: the file
/// is read and written by one call at a time. The private methods named `…_locked` are the same
/// work for a caller that already holds it.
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

/// Finds `"apiKeysEncrypted": "<blob>"` in the text of a settings file that is not valid JSON
/// as a whole. The first group is the blob as it is written, escapes included, up to the
/// closing quote. A pattern, because the file around it cannot be parsed.
static KEY_BLOB: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(&format!(r#""{API_KEYS_ENCRYPTED}"\s*:\s*"((?:[^"\\]|\\.)*)""#)).expect("a valid pattern"));

impl Store {
    /// `user/settings.json`.
    fn settings_path(&self) -> PathBuf {
        self.data.user_dir().join("settings.json")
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
        let blob = match parse_json(&format!("\"{escaped}\"")) {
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
    ///
    /// `settings` is what was read from the file, over the defaults. Afterwards it is what the
    /// page is handed: either `apiKeys` holds the blob's keys (over any the file had in plain
    /// text) and the blob is gone, or the blob is still there and the flag is set. A flag that
    /// came with the file is never believed: it is taken off first.
    fn apply_stored_keys(&self, settings: &mut Object) {
        settings.shift_remove(API_KEYS_DECRYPT_FAILED);
        if !truthy(settings.get(API_KEYS_ENCRYPTED)) {
            return;
        }
        let mut decrypted = None;
        if let Some(secrets) = &self.secrets {
            let opened = match settings.get(API_KEYS_ENCRYPTED).and_then(Value::as_str) {
                Some(blob) => secrets.decrypt(blob).and_then(|plain| parse_json(&plain).map_err(|err| err.to_string())),
                None => Err("the stored blob is not text".to_owned()),
            };
            match opened {
                Ok(value) => decrypted = Some(value),
                Err(err) => eprintln!("[storage] could not decrypt stored API keys: {err}"),
            }
        }
        match decrypted {
            Some(keys @ (Value::Object(_) | Value::Array(_))) => {
                let mut all = js_compat::fields_of(settings.get(API_KEYS));
                js_compat::merge(&mut all, js_compat::fields_of(Some(&keys)));
                settings.insert(API_KEYS.to_owned(), Value::Object(all));
                settings.shift_remove(API_KEYS_ENCRYPTED);
            }
            // Blob kept as it is; save_settings must not re-encrypt over it
            _ => {
                settings.insert(API_KEYS_DECRYPT_FAILED.to_owned(), Value::Bool(true));
            }
        }
    }

    /// The command-line agent switches as the settings file has them. This is what the app
    /// asks before it starts an agent; the page's copy of the settings is never asked.
    pub fn cli_agents_state(&self) -> CliAgentsState {
        self.cli_agents_locked(&mut lock(&self.settings))
    }

    /// The switches, for a caller that holds the settings lock. They are remembered once the
    /// file has been read. Until then this reads it, and it does so with a whole
    /// `load_locked`, the decryption of the API keys included: the first call of a session
    /// (which may be a `save_settings`) can therefore ask the system's key store.
    fn cli_agents_locked(&self, state: &mut SettingsState) -> CliAgentsState {
        if state.cli_agents.is_none() {
            self.load_locked(state);
        }
        state.cli_agents.unwrap_or_default()
    }

    /// Change the command-line agent switches. For the app only, after the
    /// user confirmed in a native dialog; never reachable with a value the
    /// page chose unasked. Returns the switches as they are now stored, which is `next` with
    /// data access off wherever the agents are off.
    ///
    /// Only the two fields this is about change in the file (`cliAgents`, and `activeAPI` when
    /// the agents go off while one is chosen): the file is read as it is and written back, not
    /// loaded and saved, so no default is written into it and the key blob is not touched.
    pub fn set_cli_agents(&self, next: CliAgentsState) -> Result<CliAgentsState> {
        let value = next.normalized();
        let mut state = lock(&self.settings);
        let file = self.settings_path();
        let mut raw = Object::new();
        if file.exists() {
            // The file is read here much as `load_locked` reads it, and the two are kept
            // apart on purpose. Here a file that is JSON but no object is passed over without
            // a copy being set aside (the object written below replaces it); there it is
            // quarantined like one that is not JSON. And here a read error fails the call,
            // where a load answers with the defaults.
            let text = String::from_utf8_lossy(&fs::read(&file)?).into_owned();
            match parse_json(&text) {
                Ok(Value::Object(parsed)) => raw = parsed,
                Ok(_) => {}
                Err(err) => {
                    if let Some(salvaged) = self.quarantine_corrupt_settings(&mut state, &text, &err.to_string()) {
                        raw.insert(API_KEYS_ENCRYPTED.to_owned(), Value::String(salvaged));
                    }
                }
            }
        }
        raw.insert(CLI_AGENTS.to_owned(), value.to_value());
        // With the agents off, a conversation must not be left pointing at one
        if !value.enabled && raw.get(ACTIVE_API).and_then(Value::as_str).is_some_and(is_cli_agent) {
            raw.insert(ACTIVE_API.to_owned(), json!(DEFAULT_API));
        }
        write_file_atomic(&file, stringify_pretty(&raw).as_bytes())?;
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

    /// [`Store::load_settings`], for a caller that holds the settings lock. Besides returning
    /// the settings it records in `state` the switches the file has (`state.cli_agents`; off
    /// when there is no file or it cannot be read), which is what `save_settings` writes back
    /// and `cli_agents_state` answers with from then on.
    fn load_locked(&self, state: &mut SettingsState) -> Object {
        let mut base = default_settings();
        state.cli_agents = Some(CliAgentsState::default());
        let Ok(bytes) = fs::read(self.settings_path()) else {
            return base; // no settings file yet
        };
        let text = String::from_utf8_lossy(&bytes);
        let raw = match parse_json(&text) {
            Ok(Value::Object(raw)) => raw,
            other => {
                let reason = other.err().map_or_else(|| "not an object".to_owned(), |err| err.to_string());
                if let Some(blob) = self.quarantine_corrupt_settings(state, &text, &reason) {
                    // The salvaged blob is usually intact: decrypt it so the keys keep
                    // working. If that fails it stays marked undecrypted, and
                    // save_settings refuses to overwrite it.
                    base.insert(API_KEYS_ENCRYPTED.to_owned(), Value::String(blob));
                    self.apply_stored_keys(&mut base);
                }
                return base;
            }
        };

        // The file's groups of options over the defaults' own, so that an option
        // added since the file was written has its default
        let over_defaults = |key: &str| {
            let mut group = js_compat::fields_of(base.get(key));
            js_compat::merge(&mut group, js_compat::fields_of(raw.get(key)));
            group
        };
        let generation_params = over_defaults("generationParams");
        let chat_style = over_defaults("chatStyle");
        let chat_compression = over_defaults("chatCompression");
        let memory = over_defaults("memory");
        let mut image_gen = over_defaults("imageGen");
        let mut nai = js_compat::fields_of(base.get("imageGen").and_then(|group| group.get("novelai")));
        js_compat::merge(
            &mut nai,
            js_compat::fields_of(raw.get("imageGen").and_then(|group| group.as_object()).and_then(|group| group.get("novelai"))),
        );
        // A size or sampler NovelAI dropped would 400 every generation
        if !nai.get("size").and_then(Value::as_str).is_some_and(|size| novelai().sizes.contains_key(size)) {
            nai.insert("size".to_owned(), Value::String(novelai().defaults.size.clone()));
        }
        if !nai.get("sampler").and_then(Value::as_str).is_some_and(|sampler| novelai().samplers.contains_key(sampler)) {
            nai.insert("sampler".to_owned(), Value::String(novelai().defaults.sampler.clone()));
        }
        image_gen.insert("novelai".to_owned(), Value::Object(nai));
        if truthy(image_gen.get("provider")) && image_gen.get("provider").and_then(Value::as_str).and_then(provider).is_none() {
            image_gen.insert("provider".to_owned(), Value::String(String::new()));
        }
        let agents = CliAgentsState::from_value(raw.get(CLI_AGENTS));

        let mut settings = base;
        js_compat::merge(&mut settings, raw);
        for (key, group) in [
            ("generationParams", generation_params),
            ("chatStyle", chat_style),
            ("chatCompression", chat_compression),
            ("memory", memory),
            ("imageGen", image_gen),
        ] {
            settings.insert(key.to_owned(), Value::Object(group));
        }
        settings.insert(CLI_AGENTS.to_owned(), agents.to_value());
        state.cli_agents = Some(agents);

        // Settings saved by older versions may name a provider that no longer
        // exists: fall back to the default rather than break the page.
        // Image-only providers (NovelAI) can't chat, so they never qualify.
        // A command-line agent is a valid choice only while the agents are on.
        let active = settings.get(ACTIVE_API).and_then(Value::as_str);
        let agent_chosen = agents.enabled && active.is_some_and(is_cli_agent);
        let can_chat = active.and_then(provider).is_some_and(|chosen| !chosen.image_only);
        if !agent_chosen && !can_chat {
            settings.insert(ACTIVE_API.to_owned(), json!(DEFAULT_API));
        }
        self.apply_stored_keys(&mut settings);
        settings
    }

    /// Write the settings. Two things are not the caller's to decide: the
    /// command-line agent switches (written as the file already has them),
    /// and an encrypted key blob that could not be decrypted (kept as it is,
    /// so the keys in it are not lost to a save made while the key store was
    /// locked).
    ///
    /// Every other field is written as it was given, in the order it was given, known to this
    /// code or not; the switches and the keys come last. The write is atomic. `Ok(true)` is the
    /// only success value; the page's command resolves to it.
    pub fn save_settings(&self, settings: &Object) -> Result<bool> {
        self.save_locked(&mut lock(&self.settings), settings)
    }

    /// [`Store::save_settings`], for a caller that holds the settings lock.
    fn save_locked(&self, state: &mut SettingsState, settings: &Object) -> Result<bool> {
        let mut out = settings.clone();
        let api_keys = out.shift_remove(API_KEYS);
        let encrypted_blob = out.shift_remove(API_KEYS_ENCRYPTED);
        let decrypt_failed = out.shift_remove(API_KEYS_DECRYPT_FAILED);
        // Not the caller's to change (see SettingsState)
        out.shift_remove(CLI_AGENTS);
        out.insert(CLI_AGENTS.to_owned(), self.cli_agents_locked(state).to_value());

        let key_names = js_compat::field_names(api_keys.as_ref());
        let has_blob = truthy(encrypted_blob.as_ref());
        if let Some(secrets) = &self.secrets {
            if has_blob && (truthy(decrypt_failed.as_ref()) || key_names.is_empty()) {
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
                out.extend(encrypted_blob.map(|blob| (API_KEYS_ENCRYPTED.to_owned(), blob)));
            } else if !key_names.is_empty() {
                let blob = secrets.encrypt(&stringify(&api_keys))?;
                out.insert(API_KEYS_ENCRYPTED.to_owned(), Value::String(blob));
            }
            // No keys, no blob: an encrypted empty map would only be one more thing
            // that can fail to decrypt later and flag keys that never existed
        } else {
            out.extend(api_keys.map(|keys| (API_KEYS.to_owned(), keys)));
            if has_blob {
                // Plaintext mode with a leftover blob: keep it so a later run
                // that has a key store can still recover those keys.
                out.extend(encrypted_blob.map(|blob| (API_KEYS_ENCRYPTED.to_owned(), blob)));
            }
        }
        write_file_atomic(&self.settings_path(), stringify_pretty(&out).as_bytes())?;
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
        if truthy(settings.get(API_KEYS_DECRYPT_FAILED)) {
            settings.shift_remove(API_KEYS_ENCRYPTED);
            settings.shift_remove(API_KEYS_DECRYPT_FAILED);
            self.save_locked(&mut state, &settings)?;
        }
        Ok(self.load_locked(&mut state))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_key_blob_is_found_in_a_file_that_is_not_json() {
        let found = |text: &str| KEY_BLOB.captures(text).map(|found| found[1].to_owned());
        assert_eq!(found("{\"apiKeysEncrypted\": \"BLOB\", broken"), Some("BLOB".to_owned()));
        assert_eq!(found("{\n  \"apiKeysEncrypted\":\"a\\\"b\",\n  \"cut"), Some("a\\\"b".to_owned()));
        assert_eq!(found("{\"apiKeys\": {}, broken"), None);
    }
}
