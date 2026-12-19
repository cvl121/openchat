//! The stored API keys are encrypted with a key the operating system keeps
//! (the macOS Keychain, the Windows Credential Manager, the Secret Service on
//! Linux). The settings store only sees `SecretBox`: text in, a blob out.
//!
//! Two kinds of blob are read:
//! - `oc1:` + base64(nonce ‖ AES-256-GCM ciphertext): what this app writes.
//!   The 256-bit key is in the system's key store under SERVICE / ACCOUNT.
//! - what the Electron versions of the app wrote (Electron's safeStorage,
//!   which is Chromium's os_crypt): base64 of `v10` + ciphertext, with the key
//!   derived per platform as Chromium does. Read only, so that keys stored
//!   by an older version keep working; the next save writes an `oc1:` blob.
//!
//! The system's key store is first touched when there is something to decrypt
//! or encrypt, not at startup.

use aes_gcm::aead::{Aead, AeadCore, KeyInit, OsRng};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use openchat_core::APP_NAME;
use openchat_core::secrets::SecretBox;
use std::sync::OnceLock;

const PREFIX: &str = "oc1:";
const ACCOUNT: &str = "API key encryption";
const NONCE_LEN: usize = 12;

// ------------------------------------------------------------ this app's blobs

/// `plain` under `key`, as an `oc1:` blob.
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

// ------------------------------------------------ what Electron's safeStorage wrote

/// Chromium's os_crypt on macOS and Linux: AES-128-CBC, the key derived from a
/// password with PBKDF2-HMAC-SHA1 (salt "saltysalt"), the IV sixteen spaces.
/// macOS: 1003 rounds, the password from the Keychain. Linux: 1 round.
fn open_chromium_cbc(password: &[u8], rounds: u32, data: &[u8]) -> Result<String, String> {
    use cbc::cipher::block_padding::Pkcs7;
    use cbc::cipher::{BlockDecryptMut, KeyIvInit};
    let mut key = [0u8; 16];
    pbkdf2::pbkdf2_hmac::<sha1::Sha1>(password, b"saltysalt", rounds, &mut key);
    let plain = cbc::Decryptor::<aes::Aes128>::new(&key.into(), &[b' '; 16].into())
        .decrypt_padded_vec_mut::<Pkcs7>(data)
        .map_err(|_| "the keys stored by an earlier version could not be decrypted".to_owned())?;
    String::from_utf8(plain).map_err(|_| "the keys stored by an earlier version could not be decrypted".to_owned())
}

/// A safeStorage blob from macOS: `v10` + ciphertext.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn open_electron_mac(password: &[u8], bytes: &[u8]) -> Result<String, String> {
    let data = bytes.strip_prefix(b"v10").ok_or("not a key blob of an earlier version")?;
    open_chromium_cbc(password, 1003, data)
}

/// A safeStorage blob from Linux where no keyring was in use: `v10`, with
/// Chromium's fixed password. (`v11`, keyed from the desktop's keyring by a
/// name only Chromium's own lookup finds, is not read: the user is asked for
/// the keys again, through the same path as any blob that no longer decrypts.)
#[cfg_attr(any(target_os = "macos", windows), allow(dead_code))]
pub fn open_electron_linux(bytes: &[u8]) -> Result<String, String> {
    let data = bytes.strip_prefix(b"v10").ok_or("keys stored through the desktop keyring by an earlier version cannot be read")?;
    open_chromium_cbc(b"peanuts", 1, data)
}

/// A safeStorage blob from Windows: `v10` + nonce + AES-256-GCM ciphertext,
/// under the key Chromium keeps (itself DPAPI-protected) in "Local State".
#[cfg_attr(not(windows), allow(dead_code))]
pub fn open_electron_windows(key: &[u8; 32], bytes: &[u8]) -> Result<String, String> {
    let data = bytes.strip_prefix(b"v10").ok_or("not a key blob of an earlier version")?;
    if data.len() < NONCE_LEN {
        return Err("damaged key blob".to_owned());
    }
    let (nonce, sealed) = data.split_at(NONCE_LEN);
    let plain = Aes256Gcm::new(key.into())
        .decrypt(Nonce::from_slice(nonce), sealed)
        .map_err(|_| "the keys stored by an earlier version could not be decrypted".to_owned())?;
    String::from_utf8(plain).map_err(|_| "damaged key blob".to_owned())
}

/// The key the Electron versions used on Windows: in `Local State` of the
/// data folder (which was Electron's userData), base64 of "DPAPI" + the key
/// as the Windows data-protection API wrapped it for this user.
#[cfg(windows)]
fn electron_windows_key(data_dir: &std::path::Path) -> Result<[u8; 32], String> {
    use windows::Win32::Foundation::{HLOCAL, LocalFree};
    use windows::Win32::Security::Cryptography::{CRYPT_INTEGER_BLOB, CryptUnprotectData};

    let text = std::fs::read_to_string(data_dir.join("Local State")).map_err(|err| format!("Local State: {err}"))?;
    let state: serde_json::Value = serde_json::from_str(&text).map_err(|err| format!("Local State: {err}"))?;
    let encoded = state["os_crypt"]["encrypted_key"].as_str().ok_or("Local State holds no key")?;
    let wrapped = BASE64.decode(encoded).map_err(|err| format!("Local State: {err}"))?;
    let wrapped = wrapped.strip_prefix(b"DPAPI").ok_or("Local State holds no key of this kind")?;
    let input = CRYPT_INTEGER_BLOB { cbData: wrapped.len() as u32, pbData: wrapped.as_ptr() as *mut u8 };
    let mut output = CRYPT_INTEGER_BLOB::default();
    // SAFETY: `input` points at `wrapped`, which outlives the call; `output`
    // is filled by the call with memory that is copied and then freed here.
    let key = unsafe {
        CryptUnprotectData(&input, None, None, None, None, 0, &mut output).map_err(|err| err.to_string())?;
        let key = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
        let _ = LocalFree(Some(HLOCAL(output.pbData.cast())));
        key
    };
    key.try_into().map_err(|_| "Local State holds a key of another size".to_owned())
}

// ------------------------------------------------------- the system's key store

/// One call into the system's key store, on a thread of its own: on Linux the
/// Secret Service client drives its own async runtime and must not be started
/// from inside the app's.
fn on_key_store<T: Send + 'static>(work: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, String> {
    std::thread::spawn(work).join().map_err(|_| "the system's key store failed".to_owned())?
}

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

/// The `SecretBox` the app hands the settings store.
pub struct KeychainBox {
    /// The key store's entry for this app's key: named after the app.
    service: String,
    key: OnceLock<[u8; 32]>,
    /// The data folder: where the Electron versions kept their key on Windows.
    #[cfg_attr(not(windows), allow(dead_code))]
    data_dir: std::path::PathBuf,
}

impl KeychainBox {
    pub fn new(data_dir: impl Into<std::path::PathBuf>) -> Self {
        Self { service: APP_NAME.to_owned(), key: OnceLock::new(), data_dir: data_dir.into() }
    }

    /// Whether there is a key store to keep the key in. Always, on macOS and
    /// Windows. On Linux only where a Secret Service answers (a desktop
    /// without one stores the keys as they are, as the Electron versions did).
    pub fn available(&self) -> bool {
        if cfg!(target_os = "linux") { self.key().is_ok() } else { true }
    }

    fn key(&self) -> Result<&[u8; 32], String> {
        if let Some(key) = self.key.get() {
            return Ok(key);
        }
        // A failure is not remembered: a keychain that was locked may be open
        // the next time
        let key = read_or_make_key(self.service.clone())?;
        Ok(self.key.get_or_init(|| key))
    }

    fn open_legacy(&self, blob: &str) -> Result<String, String> {
        let bytes = BASE64.decode(blob.trim()).map_err(|_| "not a key blob".to_owned())?;
        #[cfg(target_os = "macos")]
        {
            // Electron named its Keychain entry after the app
            let service = format!("{APP_NAME} Safe Storage");
            let account = format!("{APP_NAME} Key");
            let password = on_key_store(move || {
                keyring::Entry::new(&service, &account).and_then(|entry| entry.get_password()).map_err(|err| err.to_string())
            })?;
            open_electron_mac(password.as_bytes(), &bytes)
        }
        #[cfg(windows)]
        {
            open_electron_windows(&electron_windows_key(&self.data_dir)?, &bytes)
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        {
            open_electron_linux(&bytes)
        }
    }
}

impl SecretBox for KeychainBox {
    fn encrypt(&self, plain: &str) -> Result<String, String> {
        seal(self.key()?, plain)
    }

    fn decrypt(&self, blob: &str) -> Result<String, String> {
        if blob.starts_with(PREFIX) { open(self.key()?, blob) } else { self.open_legacy(blob) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Made with Node's crypto, the way Chromium's os_crypt derives and encrypts
    const PLAIN: &str = r#"{"openai":"sk-test-123","claude":"sk-ant-日本"}"#;
    const MAC_PASSWORD: &[u8] = b"c2VjcmV0LXBhc3N3b3JkLTEyMw==";
    const MAC_BLOB: &str = "djEwyCd7s/J6mdmOLpqIAqGrRxtK3be3DwlF68mxFHNGiJskSfZWelqLLK5usiTRFg00aRo7EtRBEe0LfdVd1jGI2w==";
    const LINUX_BLOB: &str = "djEwdD56R4rqpA34O1v0i5Q1ByuzN2VR6CzG4kzlFHBFxuEOrKWYqxiqZVSiCsBlj4B8sL0E20eo0OhdoBBusfhMXA==";
    const WINDOWS_BLOB: &str =
        "djEwCQkJCQkJCQkJCQkJXKfr5NueoAiCWOlLjcfXuqfETsIG3dXsTc0qx6AQZFjpx5SozzNEZFJVMrOiqE/2ASKaERurH3iwRhHwRrAYORY=";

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
        assert!(open(&key, MAC_BLOB).is_err());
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

    #[test]
    fn reads_what_electron_stored_on_macos() {
        let bytes = BASE64.decode(MAC_BLOB).unwrap();
        assert_eq!(open_electron_mac(MAC_PASSWORD, &bytes).unwrap(), PLAIN);
        assert!(open_electron_mac(b"another password", &bytes).is_err());
        assert!(open_electron_mac(MAC_PASSWORD, b"v11whatever").is_err());
        assert!(open_electron_mac(MAC_PASSWORD, b"v10").is_err());
    }

    #[test]
    fn reads_what_electron_stored_on_linux_without_a_keyring() {
        assert_eq!(open_electron_linux(&BASE64.decode(LINUX_BLOB).unwrap()).unwrap(), PLAIN);
        assert!(open_electron_linux(b"v11keyring-keyed").is_err());
    }

    #[test]
    fn reads_what_electron_stored_on_windows() {
        let bytes = BASE64.decode(WINDOWS_BLOB).unwrap();
        assert_eq!(open_electron_windows(&[7u8; 32], &bytes).unwrap(), PLAIN);
        assert!(open_electron_windows(&[8u8; 32], &bytes).is_err());
        assert!(open_electron_windows(&[7u8; 32], b"v10short").is_err());
    }
}
