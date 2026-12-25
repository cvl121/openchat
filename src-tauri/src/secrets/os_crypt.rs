//! Reading API keys that versions before 0.10 stored. Those versions encrypted the keys with
//! Chromium's os_crypt, and data folders in the field still hold such blobs. Nothing here
//! writes: once a blob has been read, the next save stores the keys in this app's own format
//! (`mod.rs`). This file exists for those data folders only and can go when they no longer
//! need reading; `Cargo.toml` says which dependencies go with it.
//!
//! The format: base64 of `v10` + ciphertext. Cipher and key differ by platform:
//!
//! - macOS: AES-128-CBC. The key is derived from a password the Keychain holds, in an entry
//!   named after the app (`OpenChat Safe Storage` / `OpenChat Key`).
//! - Linux: AES-128-CBC with a key derived from a fixed password, where no keyring was in
//!   use. Blobs keyed from the desktop's keyring start with `v11` and are not read (see
//!   [`open_linux`]).
//! - Windows: AES-256-GCM. The key is in the file `Local State` of the data folder, wrapped
//!   by the Windows data-protection API for the user's account.
//!
//! A blob that cannot be read fails like any blob that no longer decrypts: the settings
//! store reports it, and the user is asked for the keys again.

#[cfg(target_os = "macos")]
use super::on_key_store;
use super::{BASE64, NONCE_LEN};
use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::Engine;
#[cfg(target_os = "macos")]
use openchat_core::APP_NAME;
use std::path::Path;

/// What a blob of this format holds, read the way the platform the app runs on stores it.
/// `data_dir` is the data folder, where the key is on Windows. Fails when the text is not
/// base64, is not a `v10` blob, or the key is gone or refused.
#[cfg_attr(not(windows), allow(unused_variables))]
pub fn open(blob: &str, data_dir: &Path) -> Result<String, String> {
    let bytes = BASE64.decode(blob.trim()).map_err(|_| "not a key blob".to_owned())?;
    #[cfg(target_os = "macos")]
    {
        // The Keychain entry is named after the app
        let service = format!("{APP_NAME} Safe Storage");
        let account = format!("{APP_NAME} Key");
        let password = on_key_store(move || {
            keyring::Entry::new(&service, &account).and_then(|entry| entry.get_password()).map_err(|err| err.to_string())
        })?;
        open_mac(password.as_bytes(), &bytes)
    }
    #[cfg(windows)]
    {
        open_windows(&windows_key(data_dir)?, &bytes)
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        open_linux(&bytes)
    }
}

/// os_crypt on macOS and Linux: AES-128-CBC, the key derived from a
/// password with PBKDF2-HMAC-SHA1 (salt "saltysalt"), the IV sixteen spaces.
/// macOS: 1003 rounds, the password from the Keychain. Linux: 1 round.
#[cfg_attr(windows, allow(dead_code))]
fn open_cbc(password: &[u8], rounds: u32, data: &[u8]) -> Result<String, String> {
    use cbc::cipher::block_padding::Pkcs7;
    use cbc::cipher::{BlockDecryptMut, KeyIvInit};
    let mut key = [0u8; 16];
    pbkdf2::pbkdf2_hmac::<sha1::Sha1>(password, b"saltysalt", rounds, &mut key);
    let plain = cbc::Decryptor::<aes::Aes128>::new(&key.into(), &[b' '; 16].into())
        .decrypt_padded_vec_mut::<Pkcs7>(data)
        .map_err(|_| "the keys stored by an earlier version could not be decrypted".to_owned())?;
    String::from_utf8(plain).map_err(|_| "the keys stored by an earlier version could not be decrypted".to_owned())
}

/// A blob from macOS: `v10` + ciphertext, under the password the Keychain holds.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn open_mac(password: &[u8], bytes: &[u8]) -> Result<String, String> {
    let data = bytes.strip_prefix(b"v10").ok_or("not a key blob of an earlier version")?;
    open_cbc(password, 1003, data)
}

/// Decrypt a pre-0.10 keyless Linux `v10` blob directly (used when upgrading a Linux install
/// that has no Secret Service daemon).
pub fn open_unkeyed_linux(blob: &str) -> Result<String, String> {
    let bytes = BASE64.decode(blob.trim()).map_err(|_| "not a key blob".to_owned())?;
    open_linux(&bytes)
}

/// A blob from Linux where no keyring was in use: `v10`, with os_crypt's fixed password.
/// (`v11`, keyed from the desktop's keyring by a name only Chromium's own lookup finds, is not
/// read: the user is asked for the keys again, through the same path as any blob that no
/// longer decrypts.)
#[cfg_attr(any(target_os = "macos", windows), allow(dead_code))]
fn open_linux(bytes: &[u8]) -> Result<String, String> {
    let data = bytes.strip_prefix(b"v10").ok_or("keys stored through the desktop keyring by an earlier version cannot be read")?;
    open_cbc(b"peanuts", 1, data)
}

/// A blob from Windows: `v10` + nonce + AES-256-GCM ciphertext, under the key in
/// `Local State` ([`windows_key`]).
#[cfg_attr(not(windows), allow(dead_code))]
fn open_windows(key: &[u8; 32], bytes: &[u8]) -> Result<String, String> {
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

/// The key of the Windows blobs: in the file `Local State` of the data folder, as base64 of
/// "DPAPI" + the key as the Windows data-protection API wrapped it for this user.
#[cfg(windows)]
fn windows_key(data_dir: &Path) -> Result<[u8; 32], String> {
    use windows::Win32::Foundation::{HLOCAL, LocalFree};
    use windows::Win32::Security::Cryptography::{CRYPT_INTEGER_BLOB, CryptUnprotectData};

    let text = std::fs::read_to_string(data_dir.join("Local State")).map_err(|err| format!("Local State: {err}"))?;
    let state: serde_json::Value = serde_json::from_str(&text).map_err(|err| format!("Local State: {err}"))?;
    let encoded = state["os_crypt"]["encrypted_key"].as_str().ok_or("Local State holds no key")?;
    let wrapped = BASE64.decode(encoded).map_err(|err| format!("Local State: {err}"))?;
    let wrapped = wrapped.strip_prefix(b"DPAPI").ok_or("Local State holds no key of this kind")?;
    let cb = u32::try_from(wrapped.len()).map_err(|_| "Local State holds a key of another size".to_owned())?;
    let input = CRYPT_INTEGER_BLOB { cbData: cb, pbData: wrapped.as_ptr().cast_mut() };
    let mut output = CRYPT_INTEGER_BLOB::default();
    // SAFETY: `input` points at `wrapped`, which outlives the call; `output`
    // is filled by the call with memory that is copied (when non-null) and
    // then freed here.
    let key = unsafe {
        CryptUnprotectData(&input, None, None, None, None, 0, &mut output).map_err(|err| err.to_string())?;
        let key = if output.pbData.is_null() || output.cbData == 0 {
            Vec::new()
        } else {
            std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec()
        };
        if !output.pbData.is_null() {
            let _ = LocalFree(Some(HLOCAL(output.pbData.cast())));
        }
        key
    };
    key.try_into().map_err(|_| "Local State holds a key of another size".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    // Blobs made the way os_crypt derives its keys and encrypts, one for each platform
    const PLAIN: &str = r#"{"openai":"sk-test-123","claude":"sk-ant-日本"}"#;
    const MAC_PASSWORD: &[u8] = b"c2VjcmV0LXBhc3N3b3JkLTEyMw==";
    const MAC_BLOB: &str = "djEwyCd7s/J6mdmOLpqIAqGrRxtK3be3DwlF68mxFHNGiJskSfZWelqLLK5usiTRFg00aRo7EtRBEe0LfdVd1jGI2w==";
    const LINUX_BLOB: &str = "djEwdD56R4rqpA34O1v0i5Q1ByuzN2VR6CzG4kzlFHBFxuEOrKWYqxiqZVSiCsBlj4B8sL0E20eo0OhdoBBusfhMXA==";
    const WINDOWS_BLOB: &str =
        "djEwCQkJCQkJCQkJCQkJXKfr5NueoAiCWOlLjcfXuqfETsIG3dXsTc0qx6AQZFjpx5SozzNEZFJVMrOiqE/2ASKaERurH3iwRhHwRrAYORY=";

    #[test]
    fn a_macos_blob_opens_with_the_keychains_password_and_no_other() {
        let bytes = BASE64.decode(MAC_BLOB).unwrap();
        assert_eq!(open_mac(MAC_PASSWORD, &bytes).unwrap(), PLAIN);
        assert!(open_mac(b"another password", &bytes).is_err());
        assert!(open_mac(MAC_PASSWORD, b"v11whatever").is_err());
        assert!(open_mac(MAC_PASSWORD, b"v10").is_err());
    }

    #[test]
    fn a_linux_blob_opens_where_no_keyring_was_in_use() {
        assert_eq!(open_linux(&BASE64.decode(LINUX_BLOB).unwrap()).unwrap(), PLAIN);
        assert!(open_linux(b"v11keyring-keyed").is_err());
    }

    #[test]
    fn a_windows_blob_opens_with_its_key_and_no_other() {
        let bytes = BASE64.decode(WINDOWS_BLOB).unwrap();
        assert_eq!(open_windows(&[7u8; 32], &bytes).unwrap(), PLAIN);
        assert!(open_windows(&[8u8; 32], &bytes).is_err());
        assert!(open_windows(&[7u8; 32], b"v10short").is_err());
    }
}
