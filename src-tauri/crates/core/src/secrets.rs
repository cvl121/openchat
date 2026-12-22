//! Encryption of the stored API keys with a key the operating system keeps. This crate only
//! names what is needed: the app hands an implementation in (`src-tauri/src/secrets/`, which
//! uses the system's key store), and the settings store (`openchat-store`) knows nothing else
//! about it. A test hands in one of its own.

/// Turns a string into an opaque text blob and back. Where the settings store is given no box at
/// all, the keys are stored as they are.
pub trait SecretBox: Send + Sync {
    /// The blob for `plain`, as text that can sit in a JSON file. The error is a description
    /// for the log.
    fn encrypt(&self, plain: &str) -> Result<String, String>;
    /// The string a blob was made from. Fails (with a description for the log) when the blob is
    /// not one of this box's, or the key it was made with is gone or refused.
    fn decrypt(&self, blob: &str) -> Result<String, String>;
}
