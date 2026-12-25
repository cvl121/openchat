//! Encryption of the stored API keys with a key the operating system keeps: the macOS
//! Keychain, the Windows Credential Manager, the Secret Service on Linux. The settings store
//! (`openchat-store`) only sees `SecretBox`, text in and a blob out; [`KeychainBox`] is the one
//! the app hands it (`lib.rs`).
//!
//! # The blob this app writes
//!
//! `oc1:` + base64(nonce ‖ AES-256-GCM ciphertext). The 256-bit key is made at random the
//! first time one is needed and kept in the system's key store, as base64, in an entry whose
//! service is the app's name and whose account is [`ACCOUNT`]. The blob sits in
//! `user/settings.json`; without the key store's entry it cannot be read, so a copied
//! settings file gives no keys away, and neither does a data folder moved to another machine
//! (the user enters the keys again there).
//!
//! # The blob of versions before 0.10
//!
//! Data folders in the field hold API keys that versions before 0.10 stored in another
//! format, that of Chromium's os_crypt. [`os_crypt`] reads it, and only reads it: a blob
//! without the `oc1:` prefix is handed there, and the next save writes an `oc1:` blob in its
//! place. That module, and the dependencies `Cargo.toml` marks as being for it, can go when
//! such data folders no longer need reading. No date is set for that.
//!
//! # When the key store is touched
//!
//! Only when there is something to decrypt or encrypt, not at startup: the first touch can
//! make the system ask the user for permission, and that should happen when keys are in play.
//! The exception is Linux, where [`KeychainBox::available`] has to try the key store at
//! startup to learn whether there is one.
//!
//! A build for the end-to-end tests uses none of this (`lib.rs`): it must not ask the
//! keychain of the person running the tests for anything, and stores keys as they are.

mod os_crypt;

use aes_gcm::aead::{Aead, AeadCore, KeyInit, OsRng};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use openchat_core::APP_NAME;
use openchat_core::data_folder::write_file_atomic;
use openchat_core::secrets::SecretBox;
use std::path::Path;
use std::sync::OnceLock;

/// What a blob of this app's format starts with: "OpenChat, format 1".
const PREFIX: &str = "oc1:";

/// The account of the key store's entry that holds the encryption key. The entry's service is
/// the app's name.
const ACCOUNT: &str = "API key encryption";

/// The length of an AES-GCM nonce in bytes. A blob's first bytes are its nonce.
const NONCE_LEN: usize = 12;

// ------------------------------------------------------------ this app's blobs

/// `plain` under `key`, as an `oc1:` blob. A fresh nonce is drawn each time, so the same text
/// never gives the same blob twice.
pub fn seal(key: &[u8; 32], plain: &str) -> Result<String, String> {
    let cipher = Aes256Gcm::new(key.into());
    let nonce = Aes256Gcm::generate_nonce(&mut OsRng);
    let sealed = cipher.encrypt(&nonce, plain.as_bytes()).map_err(|_| "could not encrypt".to_owned())?;
    let mut bytes = nonce.to_vec();
    bytes.extend_from_slice(&sealed);
    Ok(format!("{PREFIX}{}", BASE64.encode(bytes)))
}

/// What an `oc1:` blob holds. Fails on another key, or a blob that was changed.
pub fn open(key: &[u8; 32], blob: &str) -> Result<String, String> {
    let encoded = blob.strip_prefix(PREFIX).ok_or("not a key blob of this app")?;
    let bytes = BASE64.decode(encoded).map_err(|err| format!("damaged key blob: {err}"))?;
    if bytes.len() < NONCE_LEN {
        return Err("damaged key blob".to_owned());
    }
    let (nonce, sealed) = bytes.split_at(NONCE_LEN);
    let plain = Aes256Gcm::new(key.into())
        .decrypt(Nonce::from_slice(nonce), sealed)
        .map_err(|_| "the stored keys were encrypted with another key".to_owned())?;
    String::from_utf8(plain).map_err(|_| "damaged key blob".to_owned())
}

// ------------------------------------------------------- the system's key store

/// One call into the system's key store, on a thread of its own: on Linux the
/// Secret Service client drives its own async runtime and must not be started
/// from inside the app's.
fn on_key_store<T: Send + 'static>(work: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, String> {
    std::thread::spawn(work).join().map_err(|_| "the system's key store failed".to_owned())?
}

/// The encryption key from the key store's entry for `service`, made and stored there first
/// if the entry does not exist. Fails when the key store refuses (locked, denied, absent), or
/// holds something under that entry that is not a key.
fn read_or_make_key(service: String) -> Result<[u8; 32], String> {
    on_key_store(move || {
        let entry = keyring::Entry::new(&service, ACCOUNT).map_err(|err| err.to_string())?;
        match entry.get_password() {
            Ok(encoded) => {
                let bytes = BASE64.decode(encoded.trim()).map_err(|_| "the stored encryption key is damaged".to_owned())?;
                bytes.try_into().map_err(|_| "the stored encryption key is damaged".to_owned())
            }
            Err(keyring::Error::NoEntry) => {
                let key: [u8; 32] = Aes256Gcm::generate_key(OsRng).into();
                entry.set_password(&BASE64.encode(key)).map_err(|err| err.to_string())?;
                Ok(key)
            }
            Err(err) => Err(err.to_string()),
        }
    })
}

/// Whether a key-store error on Linux means there is no D-Bus Secret Service daemon on this
/// desktop at all (as opposed to an existing keyring that is merely locked or denied).
fn no_secret_service(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    [
        "serviceunknown",
        "namehasnoowner",
        "dbus_session_bus_address",
        "autolaunch",
        "spawn.execfailed",
        "not provided by any .service",
        "no such file or directory",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

/// Probe whether a Secret Service daemon is available on Linux without creating or writing a
/// key entry at startup. A locked or denied keyring still counts as available so that the app
/// never silently downgrades to storing newly entered API keys in plain text.
fn linux_key_store_available(service: String) -> bool {
    on_key_store(move || {
        let entry = keyring::Entry::new(&service, ACCOUNT).map_err(|err| err.to_string())?;
        match entry.get_password() {
            Ok(_) | Err(keyring::Error::NoEntry) | Err(keyring::Error::Ambiguous(_)) => Ok(true),
            Err(err) => Ok(!no_secret_service(&err.to_string())),
        }
    })
    .unwrap_or(false)
}

/// On a Linux desktop with no Secret Service, migrate a pre-0.10 keyless `os_crypt` (`v10`)
/// blob in `user/settings.json` into plain `apiKeys` so upgrading users keep their keys. Any
/// blob that does not open with the keyless `v10` key (such as an `oc1:` or `v11` keyring
/// blob) is left untouched so `Store` marks `apiKeysDecryptFailed` and protects it.
pub fn migrate_unkeyed_linux(data_dir: &Path) {
    let file = data_dir.join("user").join("settings.json");
    let Ok(text) = std::fs::read_to_string(&file) else { return };
    let Ok(serde_json::Value::Object(mut raw)) = serde_json::from_str::<serde_json::Value>(&text) else { return };
    let Some(blob) = raw.get("apiKeysEncrypted").and_then(|v| v.as_str()).filter(|b| !b.is_empty() && !b.starts_with(PREFIX)) else {
        return;
    };
    let Ok(plain) = os_crypt::open_unkeyed_linux(blob) else { return };
    let Ok(serde_json::Value::Object(recovered)) = serde_json::from_str::<serde_json::Value>(&plain) else { return };
    let mut merged = raw.get("apiKeys").and_then(|v| v.as_object()).cloned().unwrap_or_default();
    for (k, v) in recovered {
        merged.insert(k, v);
    }
    raw.insert("apiKeys".to_owned(), serde_json::Value::Object(merged));
    raw.shift_remove("apiKeysEncrypted");
    if let Ok(pretty) = serde_json::to_string_pretty(&raw) {
        let _ = write_file_atomic(&file, format!("{pretty}\n").as_bytes());
    }
}

/// The `SecretBox` the app hands the settings store: it encrypts with the key the system's key
/// store keeps, and decrypts both formats described at the top of this file.
pub struct KeychainBox {
    /// The key store's entry for this app's key: named after the app.
    service: String,
    /// The key, once it has been read from the key store (or made).
    key: OnceLock<[u8; 32]>,
    /// The data folder: on Windows the key of the os_crypt format is in a file of it.
    data_dir: std::path::PathBuf,
}

impl KeychainBox {
    /// A box for the app whose data folder is `data_dir`. Nothing is read yet.
    pub fn new(data_dir: impl Into<std::path::PathBuf>) -> Self {
        Self { service: APP_NAME.to_owned(), key: OnceLock::new(), data_dir: data_dir.into() }
    }

    /// Whether there is a key store to keep the key in. Always, on macOS and
    /// Windows. On Linux only where a Secret Service daemon is present: a
    /// desktop without one stores the keys as they are (the caller then hands
    /// the store no box). Probed read-only so first launch writes nothing.
    pub fn available(&self) -> bool {
        if cfg!(target_os = "linux") { linux_key_store_available(self.service.clone()) } else { true }
    }

    /// The encryption key, read from the key store (or made) on first use.
    fn key(&self) -> Result<&[u8; 32], String> {
        if let Some(key) = self.key.get() {
            return Ok(key);
        }
        // A failure is not remembered: a keychain that was locked may be open
        // the next time
        let key = read_or_make_key(self.service.clone())?;
        Ok(self.key.get_or_init(|| key))
    }
}

impl SecretBox for KeychainBox {
    fn encrypt(&self, plain: &str) -> Result<String, String> {
        seal(self.key()?, plain)
    }

    fn decrypt(&self, blob: &str) -> Result<String, String> {
        if blob.starts_with(PREFIX) { open(self.key()?, blob) } else { os_crypt::open(blob, &self.data_dir) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLAIN: &str = r#"{"openai":"sk-test-123","claude":"sk-ant-日本"}"#;
    // A blob of the other format (os_crypt.rs): it has no `oc1:` prefix
    const OS_CRYPT_BLOB: &str = "djEwyCd7s/J6mdmOLpqIAqGrRxtK3be3DwlF68mxFHNGiJskSfZWelqLLK5usiTRFg00aRo7EtRBEe0LfdVd1jGI2w==";

    #[test]
    fn a_blob_opens_with_its_key_and_no_other() {
        let key = [3u8; 32];
        let blob = seal(&key, PLAIN).unwrap();
        assert!(blob.starts_with("oc1:"));
        assert_eq!(open(&key, &blob).unwrap(), PLAIN);
        // A fresh nonce each time: the same text never gives the same blob
        assert_ne!(seal(&key, PLAIN).unwrap(), blob);
        assert!(open(&[4u8; 32], &blob).is_err());
        // Changed on disk: refused, not half-read
        let mut tampered = blob.clone().into_bytes();
        let last = tampered.len() - 2;
        tampered[last] = if tampered[last] == b'A' { b'B' } else { b'A' };
        assert!(open(&key, &String::from_utf8(tampered).unwrap()).is_err());
        assert!(open(&key, "oc1:").is_err());
        assert!(open(&key, "oc1:!!!").is_err());
        assert!(open(&key, OS_CRYPT_BLOB).is_err());
    }

    #[test]
    fn linux_secret_service_absence_is_distinguished_from_a_locked_keyring() {
        assert!(no_secret_service("org.freedesktop.DBus.Error.ServiceUnknown: org.freedesktop.secrets"));
        assert!(no_secret_service("DBUS_SESSION_BUS_ADDRESS not set"));
        assert!(!no_secret_service("Cannot unlock collection: user dismissed prompt"));
        assert!(!no_secret_service("Object is locked"));
    }

    #[test]
    fn keyless_linux_migration_recovers_pre_0_10_v10_blobs_and_leaves_keyring_blobs_alone() {
        let dir = tempfile::tempdir().unwrap();
        let user = dir.path().join("user");
        std::fs::create_dir_all(&user).unwrap();
        let linux_v10 = "djEwdD56R4rqpA34O1v0i5Q1ByuzN2VR6CzG4kzlFHBFxuEOrKWYqxiqZVSiCsBlj4B8sL0E20eo0OhdoBBusfhMXA==";
        let file = user.join("settings.json");
        std::fs::write(&file, serde_json::json!({ "apiKeysEncrypted": linux_v10, "theme": "dark" }).to_string()).unwrap();
        migrate_unkeyed_linux(dir.path());
        let after: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(after["apiKeys"]["openai"], "sk-test-123");
        assert!(after.get("apiKeysEncrypted").is_none());

        // An `oc1:` blob from a run with a keyring is never touched
        let oc1 = seal(&[9u8; 32], PLAIN).unwrap();
        std::fs::write(&file, serde_json::json!({ "apiKeysEncrypted": oc1 }).to_string()).unwrap();
        migrate_unkeyed_linux(dir.path());
        let untouched: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(untouched["apiKeysEncrypted"], oc1);
        assert!(untouched.get("apiKeys").is_none());
    }

    /// Against the real key store of the machine it runs on, under a name of
    /// its own; it removes what it made. Not part of a normal run (a key
    /// store may ask the person at the keyboard): `cargo test -p openchat -- --ignored`.
    #[test]
    #[ignore = "uses the system's key store"]
    fn the_key_is_kept_by_the_systems_key_store() {
        let service = format!("{APP_NAME} test {}", uuid::Uuid::new_v4());
        let stored = |service: &str| KeychainBox { service: service.to_owned(), key: OnceLock::new(), data_dir: std::env::temp_dir() };
        let blob = stored(&service).encrypt(PLAIN).unwrap();
        // Another box (the next launch) finds the same key
        assert_eq!(stored(&service).decrypt(&blob).unwrap(), PLAIN);
        let removed = keyring::Entry::new(&service, ACCOUNT).and_then(|entry| entry.delete_credential());
        assert!(removed.is_ok(), "{removed:?}");
        // The key is gone: a new one is made, and the old blob no longer opens
        let again = stored(&service);
        assert!(again.decrypt(&blob).is_err());
        let _ = keyring::Entry::new(&service, ACCOUNT).and_then(|entry| entry.delete_credential());
    }
}
