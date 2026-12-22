//! What the tests share: a store over a new data folder, a stand-in for the system's key
//! store, a trash that can be held up, and small helpers for building and reading files.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use openchat_core::DataFolder;
use openchat_core::secrets::SecretBox;
use openchat_store::Store;
use serde_json::{Map, Value, json};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};
use tempfile::TempDir;

/// A new, empty data folder and the store over it (keys in plain text). The folder is deleted
/// when the `TempDir` is dropped, so a test keeps it for as long as it uses the store.
pub fn fresh() -> (TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path(), None);
    (dir, store)
}

/// What starting the app on a data folder does.
pub fn open(dir: &Path, secrets: Option<Arc<dyn SecretBox>>) -> Store {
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

/// A key store that works.
pub fn keychain() -> Option<Arc<dyn SecretBox>> {
    Some(Arc::new(Keychain { locked: false }))
}

/// Key store locked or access denied: encrypting works, decrypting fails.
pub fn locked_keychain() -> Option<Arc<dyn SecretBox>> {
    Some(Arc::new(Keychain { locked: true }))
}

/// A data folder whose trash holds every file until told to let it go. The receiver gets a
/// message when a file has entered the trash; a message on the sender lets that file go.
pub fn with_a_slow_trash(dir: &Path) -> (DataFolder, mpsc::Receiver<()>, mpsc::Sender<()>) {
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

/// The object a `json!` literal is.
pub fn object(value: Value) -> Map<String, Value> {
    value.as_object().expect("an object").clone()
}

/// A message of the user's with this text.
pub fn user(mes: &str) -> Value {
    json!({ "name": "User", "is_user": true, "mes": mes })
}

/// The text of each message.
pub fn texts(messages: &[Value]) -> Vec<&str> {
    messages.iter().map(|message| message["mes"].as_str().unwrap()).collect()
}

/// `user/settings.json` in the data folder at `dir`.
pub fn settings_file(dir: &Path) -> PathBuf {
    dir.join("user").join("settings.json")
}

/// The names in a folder, sorted.
pub fn names_in(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> =
        fs::read_dir(dir).unwrap().map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    names
}

/// Write a file of JSON lines, as a conversation file is one.
pub fn write_lines(file: &Path, lines: &[Value]) {
    let text: String = lines.iter().map(|line| format!("{line}\n")).collect();
    fs::write(file, text).unwrap();
}

/// A PNG of one pixel, as a data URL.
pub const PIXEL: &str =
    "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";
