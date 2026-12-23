//! The secrets of one sign-in: random tokens from the operating system, and the PKCE pair made
//! of one.
//!
//! PKCE (RFC 7636, "Proof Key for Code Exchange") is what lets an app without a client secret
//! sign in. The app keeps a random verifier to itself and shows the provider only its SHA-256
//! hash, the challenge, when it opens the authorization page. The code that comes back is
//! exchanged for a key together with the verifier, and the provider checks that the two fit. So
//! a code that someone else gets hold of (it travels through the browser, in a URL) is worth
//! nothing to them.
//!
//! [`random_token`] also makes the sign-in's state value: see the crate's documentation for
//! what that one is checked against.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use openchat_core::{Error, Result};
use sha2::{Digest, Sha256};

/// A PKCE pair: the secret verifier and the S256 challenge derived from it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PkcePair {
    /// The secret: 32 random bytes as base64url, 43 characters. It goes into the code exchange
    /// and nowhere else: never into a URL, never to the browser or the page.
    pub(crate) verifier: String,
    /// The SHA-256 hash of the verifier's text, as base64url without padding. It is public: the
    /// authorization address carries it.
    pub(crate) challenge: String,
}

/// `bytes` random bytes from the operating system, as base64url without padding.
pub(crate) fn random_token(bytes: usize) -> Result<String> {
    let mut raw = vec![0u8; bytes];
    getrandom::fill(&mut raw).map_err(|err| Error::new(format!("No random numbers from the system: {err}")))?;
    Ok(URL_SAFE_NO_PAD.encode(raw))
}

/// A fresh PKCE pair. Fails only where the system has no random numbers to give.
pub(crate) fn pkce_pair() -> Result<PkcePair> {
    let verifier = random_token(32)?;
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    Ok(PkcePair { verifier, challenge })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_challenge_is_the_base64url_sha_256_of_a_verifier_that_is_new_every_time() {
        let pair = pkce_pair().unwrap();
        assert_eq!(pair.verifier.len(), 43);
        assert!(pair.verifier.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-'), "{}", pair.verifier);
        assert_eq!(pair.challenge, URL_SAFE_NO_PAD.encode(Sha256::digest(pair.verifier.as_bytes())));
        assert_ne!(pkce_pair().unwrap().verifier, pair.verifier);
    }
}
