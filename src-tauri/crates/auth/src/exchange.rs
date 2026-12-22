//! The code exchange: the one request of a sign-in, which turns the authorization code the
//! browser brought back into an API key.
//!
//! The request goes to OpenRouter's API (`POST {base_url}/auth/keys`, the base address from the
//! provider table) through the [`Fetch`](openchat_core::http::Fetch) the app hands in, so it
//! follows the system proxy like every other request of the Rust side, and a test can answer it.
//! Its body carries the code and the PKCE verifier. This is the only place the verifier goes.
//!
//! The callback server calls [`exchange_code`] once per sign-in, for the first code that carries
//! the sign-in's state value.

use openchat_core::error::TIMEOUT_MESSAGE;
use openchat_core::http::{FetchError, Request, SharedFetch};
use openchat_core::js_compat::js_trim;
use openchat_core::shared::provider;
use openchat_core::text::truncate_chars;
use openchat_core::{Error, Result, t};
use serde_json::{Value, json};
use std::time::Duration;

/// How long OpenRouter has to answer the exchange, body included. The user is back from the
/// browser by then and is looking at the app: without this limit, a request that hangs would
/// keep them waiting until the sign-in's own time limit ends it.
const EXCHANGE_TIMEOUT: Duration = Duration::from_secs(30);

/// The most characters of OpenRouter's reason for a refusal that the error message quotes. The
/// reason is whatever the answer's body says, of any length.
const MAX_REASON_CHARS: usize = 200;

/// A field of OpenRouter's error body as text, or `None` where the field says nothing.
///
/// The field is meant to be a string, but the body is JSON from the network and may hold
/// anything. A value counts as saying something where [`openchat_core::js_compat::truthy`]
/// holds for it: `null`, `false`, `0`, the empty string and a missing field do not. A string is
/// taken as it is, a number and `true` as JSON writes them, an array as its items joined with
/// commas (an item that says nothing is empty), and an object, which has no useful text, as
/// `[object Object]`.
fn truthy_text(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::String(text) if !text.is_empty() => Some(text.clone()),
        Value::Number(n) if n.as_f64().is_some_and(|f| f != 0.0) => Some(n.to_string()),
        Value::Bool(true) => Some("true".to_owned()),
        Value::Object(_) => Some("[object Object]".to_owned()),
        // An array reads as its items, joined
        Value::Array(items) => Some(items.iter().map(|item| truthy_text(Some(item)).unwrap_or_default()).collect::<Vec<_>>().join(",")),
        _ => None,
    }
}

/// Exchange `code` for an API key, proving with `verifier` that this process started the
/// sign-in. Resolves to the key, without white space around it.
///
/// Fails:
/// - with [`TIMEOUT_MESSAGE`] when the answer takes longer than [`EXCHANGE_TIMEOUT`];
/// - with the text of the [`FetchError`] when the request cannot be made at all;
/// - with `errors.signInExchange` when OpenRouter refuses (any status outside 200 to 299). The
///   message's detail is OpenRouter's reason: `error.message` of the answer's body, else its
///   `message`, cut to [`MAX_REASON_CHARS`] whole characters. Where the body gives none, or is
///   not JSON, the detail is `HTTP <status>`;
/// - with `errors.signInExchange` and the detail `no key in the response` when OpenRouter
///   accepts but the body holds no key (no string under `key`, or a blank one).
///
/// The details are not translated: the crate's documentation has the rule.
pub(crate) async fn exchange_code(code: &str, verifier: &str, fetch: &SharedFetch) -> Result<String> {
    let base = provider("openrouter").map(|p| p.base_url.as_str()).unwrap_or_default();
    let request = Request::post(format!("{base}/auth/keys"))
        .json(&json!({ "code": code, "code_verifier": verifier, "code_challenge_method": "S256" }));
    let answer = async {
        let response = fetch.fetch(request).await?;
        let status = response.status;
        // A non-JSON body is reported by status below
        let json: Option<Value> = response.into_json().await.ok();
        Ok::<_, FetchError>((status, json))
    };
    let (status, json) = tokio::time::timeout(EXCHANGE_TIMEOUT, answer).await.map_err(|_| Error::new(TIMEOUT_MESSAGE))??;
    let json = json.as_ref();
    if !(200..300).contains(&status) {
        let detail = truthy_text(json.and_then(|j| j.get("error")).and_then(|e| e.get("message")))
            .or_else(|| truthy_text(json.and_then(|j| j.get("message"))))
            .unwrap_or_else(|| format!("HTTP {status}"));
        // Cut between characters, never inside one
        return Err(Error::new(t!("errors.signInExchange", detail = truncate_chars(&detail, MAX_REASON_CHARS))));
    }
    let key = json.and_then(|j| j.get("key")).and_then(Value::as_str).map(js_trim).unwrap_or_default();
    if key.is_empty() {
        return Err(Error::new(t!("errors.signInExchange", detail = "no key in the response")));
    }
    Ok(key.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reason_is_text_only_where_the_field_says_something() {
        assert_eq!(truthy_text(Some(&json!("no"))), Some("no".into()));
        assert_eq!(truthy_text(Some(&json!(403))), Some("403".into()));
        for nothing in [json!(""), json!(null), json!(0), json!(false)] {
            assert_eq!(truthy_text(Some(&nothing)), None, "{nothing}");
        }
        assert_eq!(truthy_text(None), None);
    }

    #[test]
    fn the_white_space_taken_off_a_key_includes_a_byte_order_mark() {
        assert_eq!(js_trim(" \u{feff}key\r\n"), "key");
    }
}
