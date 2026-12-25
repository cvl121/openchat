//! The callback server: what answers when OpenRouter sends the browser back to
//! `http://localhost:<port>/callback`.
//!
//! The crate's `sign_in` binds the listeners (loopback only) and hands every connection it
//! accepts to [`serve`], together with the [`Session`] all connections of one sign-in share.
//! This module decides what each request gets. The submodules are its two tools:
//!
//! - `http1`: reading a request's head, writing an answer.
//! - `pages`: the two pages a browser tab can end on.
//!
//! # Which request gets which answer
//!
//! Any program on the machine, and any web page open in a browser on it, can send a request to
//! a loopback port. So every request is treated as possibly hostile, and the checks below run in
//! this order. Two of them end the sign-in: a callback without a code, and the code that
//! carries this sign-in's state. After every other one the server goes on waiting.
//!
//! | the request | the answer |
//! |---|---|
//! | no complete head within `REQUEST_TIMEOUT`, or more than `MAX_REQUEST_BYTES` of it | none: the connection is dropped |
//! | not an HTTP/1 request line, or a target that cannot be read as an address | 400 |
//! | not `GET`, a path other than `/callback`, or a `Host` that is not this server's | 404 (to `HEAD`, its headers alone) |
//! | a code has already been taken, or the sign-in is over | 400 |
//! | no `code` | 200; the sign-in fails with `errors.signInDenied` |
//! | a `state` that is not this sign-in's | 400 |
//! | the code with this sign-in's state | 200; the code is exchanged, and the sign-in ends with the key or with the exchange's error |
//!
//! What each check is for:
//!
//! - **The `Host` header** has to be `localhost`, `127.0.0.1` or `[::1]` with this server's
//!   port. A web page on another site can point a DNS name of its own at 127.0.0.1 and so reach
//!   this port as if it were its own server (DNS rebinding); the browser then sends that name as
//!   `Host`, and the request gets a 404.
//! - **The state value** is 16 random bytes that only the authorization address carries, so only
//!   the browser tab this app opened can bring it back. A request with a code but without that
//!   value is someone else's code: taking it would sign the user in to an account they did not
//!   choose. It is compared in constant time ([`same_string`]).
//! - **One code.** The first code that carries the state is exchanged; from then on every
//!   request to the callback gets a 400, whatever it carries, and cannot disturb the exchange
//!   under way.
//! - **A callback without a code** is how OpenRouter reports that the user declined (it sends
//!   no state then either), so it ends the sign-in without a state check.
//!
//! Every answer shows the same "not completed" page, except the one that follows an exchange
//! that gave a key. No page ever holds the key.

mod http1;
mod pages;

use crate::exchange::exchange_code;
use http1::{REQUEST_TIMEOUT, parse_head, read_head, respond};
use openchat_core::http::SharedFetch;
use openchat_core::{Error, Result, t};
use pages::{done_page, failed_page};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::net::TcpStream;
use url::Url;

/// The path of the callback address. The authorization address names it, and it is the only
/// path this server answers on.
pub(crate) const CALLBACK_PATH: &str = "/callback";

/// What one sign-in's connections share.
pub(crate) struct Session {
    /// The port the listeners are bound to: the `Host` header has to name it.
    pub(crate) port: u16,
    /// The state value the authorization address carries, which the callback has to bring back.
    pub(crate) state: String,
    /// The PKCE verifier, kept for the exchange.
    pub(crate) verifier: String,
    /// What makes the exchange's request: the app's injected one.
    pub(crate) fetch: SharedFetch,
    /// A code carrying this sign-in's state has been taken: no second one is.
    pub(crate) exchanging: AtomicBool,
    /// The sign-in has settled; what still arrives gets the "not completed" page.
    pub(crate) finished: AtomicBool,
}

/// Whether two strings are the same, in a time that does not depend on where they differ.
///
/// The state value is compared with this. A plain comparison stops at the first byte that
/// differs, and the time it takes tells whoever sends guesses how much of a guess was right.
fn same_string(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    a.len() == b.len() && std::hint::black_box(a.iter().zip(b).fold(0u8, |diff, (x, y)| diff | (x ^ y))) == 0
}

/// Answer one connection. `Some` is how the sign-in ends (the browser has its
/// page by then); `None` is a request that changes nothing.
pub(crate) async fn serve(session: Arc<Session>, mut stream: TcpStream) -> Option<Result<String>> {
    let head = tokio::time::timeout(REQUEST_TIMEOUT, read_head(&mut stream)).await.ok()??;
    let Some(request) = parse_head(&head) else {
        respond(&mut stream, 400, &failed_page(), false).await;
        return None;
    };
    let head_only = request.method == "HEAD";
    // Require HTTP/1.1 origin-form (`/path?...`), rejecting absolute or scheme-relative targets
    if !request.target.starts_with('/') || request.target.starts_with("//") {
        respond(&mut stream, 400, &failed_page(), head_only).await;
        return None;
    }
    // The target is read the way a browser's URL is: `/callback/../x` is `/x`
    let base = Url::parse("http://localhost").expect("a valid URL");
    let Ok(url) = base.join(&request.target) else {
        respond(&mut stream, 400, &failed_page(), head_only).await;
        return None;
    };
    // The Host check keeps a page on another origin from reaching this
    // server through a DNS name it controls
    let port = session.port;
    let expected_hosts = [format!("localhost:{port}"), format!("127.0.0.1:{port}"), format!("[::1]:{port}")];
    let host_ok = expected_hosts.iter().any(|expected| expected.eq_ignore_ascii_case(&request.host));
    if request.method != "GET" || url.path() != CALLBACK_PATH || !host_ok {
        respond(&mut stream, 404, &failed_page(), head_only).await;
        return None;
    }
    if session.exchanging.load(Ordering::SeqCst) || session.finished.load(Ordering::SeqCst) {
        respond(&mut stream, 400, &failed_page(), false).await;
        return None;
    }
    let param = |name: &str| url.query_pairs().find(|(key, _)| key == name).map(|(_, value)| value.into_owned());
    let Some(code) = param("code").filter(|code| !code.is_empty()) else {
        // OpenRouter sends no code (and no state) when the user declines
        respond(&mut stream, 200, &failed_page(), false).await;
        return Some(Err(Error::new(t!("errors.signInDenied"))));
    };
    // A code that doesn't carry this sign-in's state did not come from the
    // page this app opened: answer it, and keep waiting for the real one
    if !same_string(&param("state").unwrap_or_default(), &session.state) {
        respond(&mut stream, 400, &failed_page(), false).await;
        return None;
    }
    session.exchanging.store(true, Ordering::SeqCst);
    match exchange_code(&code, &session.verifier, &session.fetch).await {
        Ok(key) => {
            respond(&mut stream, 200, &done_page(), false).await;
            Some(Ok(key))
        }
        Err(err) => {
            respond(&mut stream, 200, &failed_page(), false).await;
            Some(Err(err))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strings_are_compared_whole() {
        assert!(same_string("abc", "abc"));
        assert!(same_string("", ""));
        assert!(!same_string("abc", "abd"));
        assert!(!same_string("abc", "abcd"));
        assert!(!same_string("", "a"));
    }
}
