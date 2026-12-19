//! Encryption of the stored API keys with a key the operating system keeps.
//! The app hands an implementation in; the settings store only knows this.

/// Turns a string into an opaque text blob and back. `None` where the store
/// is given no box at all means the keys are stored as they are.
pub trait SecretBox: Send + Sync {
    /// The blob for `plain`, as text that can sit in a JSON file.
    fn encrypt(&self, plain: &str) -> Result<String, String>;
    /// The string a blob was made from. Fails when the blob is not one of
    /// this box's, or the key it was made with is gone or refused.
    fn decrypt(&self, blob: &str) -> Result<String, String>;
}
