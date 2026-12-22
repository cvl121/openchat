//! The address the browser is sent to: OpenRouter's authorization page, with what this sign-in
//! asks of it.
//!
//! The address is built here, from the provider table (`src/shared/providers.js`, read into
//! [`openchat_core::shared`] when that crate is built), and from values this crate made itself.
//! Nothing in it comes from the page: the page is untrusted, and whoever chooses this address
//! chooses where the user types their password and where the code is sent back to.

use crate::callback_server::CALLBACK_PATH;
use openchat_core::shared::provider;
use openchat_core::{APP_NAME, Error, Result};
use url::Url;

/// The authorization page's address for one sign-in. It carries:
///
/// - `callback_url`: where OpenRouter sends the browser back to, which is this sign-in's
///   loopback server on `port`, by the name `localhost`. That name is one of the three the
///   server answers to.
/// - `code_challenge` and `code_challenge_method`: the public half of the PKCE pair, and that
///   it is a SHA-256 hash (`S256`).
/// - `state`: the value the callback has to bring back (see `callback_server`).
/// - `key_label`: the name the new key gets in the user's OpenRouter account, the app's name.
///
/// Fails only where the table's address is not a URL, which is a fault in the table and so is
/// reported in English.
pub(crate) fn authorization_url(port: u16, challenge: &str, state: &str) -> Result<Url> {
    let auth_url = provider("openrouter").and_then(|p| p.auth_url.as_deref()).unwrap_or_default();
    let mut auth_url = Url::parse(auth_url).map_err(|err| Error::new(format!("OpenRouter's sign-in page: {err}")))?;
    set_params(
        &mut auth_url,
        &[
            ("callback_url", &format!("http://localhost:{port}{CALLBACK_PATH}")),
            ("code_challenge", challenge),
            ("code_challenge_method", "S256"),
            ("state", state),
            ("key_label", APP_NAME),
        ],
    );
    Ok(auth_url)
}

/// Set each of `params` in the query of `url`: a parameter of that name that the address
/// already has is replaced (so the table's address cannot fix one of them), any other is kept,
/// and the ones set here come last, in the order given.
fn set_params(url: &mut Url, params: &[(&str, &str)]) {
    let kept: Vec<(String, String)> = url
        .query_pairs()
        .filter(|(name, _)| !params.iter().any(|(set, _)| set == name))
        .map(|(name, value)| (name.into_owned(), value.into_owned()))
        .collect();
    url.query_pairs_mut().clear().extend_pairs(kept).extend_pairs(params);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setting_a_parameter_replaces_it() {
        let mut url = Url::parse("https://example.test/auth?keep=1&state=old").unwrap();
        set_params(&mut url, &[("state", "new"), ("callback_url", "http://localhost:1/callback")]);
        assert_eq!(url.as_str(), "https://example.test/auth?keep=1&state=new&callback_url=http%3A%2F%2Flocalhost%3A1%2Fcallback");
    }
}
