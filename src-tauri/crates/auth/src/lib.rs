//! "Sign in with OpenRouter": OpenRouter's OAuth PKCE flow
//! (https://openrouter.ai/docs/use-cases/oauth-pkce) with a loopback callback,
//! so a user gets an API key for this app without creating and pasting one.
//! The port of src/main/openrouterAuth.js.
//!
//! The browser does the signing in. This crate only opens the authorization
//! page, waits for the redirect on a one-shot HTTP server bound to the
//! loopback interface, and exchanges the returned code for a key. There is no
//! client secret: the code is useless without the verifier, which never
//! leaves this process.
//!
//! The authorization URL is built here, from the provider table: never taken
//! from the page.
//!
//! Free of Tauri on purpose (the browser opener and the HTTP client are
//! handed in), so the whole flow runs under `cargo test`.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use futures_util::stream::{FuturesUnordered, StreamExt};
use openchat_core::http::{FetchError, Request, SharedFetch};
use openchat_core::i18n::current_locale;
use openchat_core::js::trim as js_trim;
use openchat_core::shared::provider;
use openchat_core::text::truncate_chars;
use openchat_core::{APP_NAME, CancellationToken, Error, Result, t};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::future::Future;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use url::Url;

const CALLBACK_PATH: &str = "/callback";
/// OpenRouter's authorization codes expire 10 minutes after issuance, so a
/// sign-in still open after that can no longer succeed.
pub const SIGN_IN_TIMEOUT: Duration = Duration::from_secs(10 * 60);
const EXCHANGE_TIMEOUT: Duration = Duration::from_secs(30);
/// A connection that has not sent its request after this long is dropped (Node's `headersTimeout`).
const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);
/// A request line and headers longer than this are not a browser's redirect (Node's limit is the same).
const MAX_REQUEST_BYTES: usize = 16 * 1024;
/// After the sign-in has settled, requests already on their way are still
/// answered, for this long at most.
const LINGER: Duration = Duration::from_secs(5);

/// A PKCE pair: the secret verifier and the S256 challenge derived from it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PkcePair {
    pub verifier: String,
    pub challenge: String,
}

/// `bytes` random bytes from the operating system, as base64url without padding.
fn random_token(bytes: usize) -> Result<String> {
    let mut raw = vec![0u8; bytes];
    getrandom::fill(&mut raw).map_err(|err| Error::new(format!("No random numbers from the system: {err}")))?;
    Ok(URL_SAFE_NO_PAD.encode(raw))
}

/// A fresh PKCE pair. Fails only where the system has no random numbers to give.
pub fn pkce_pair() -> Result<PkcePair> {
    let verifier = random_token(32)?;
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    Ok(PkcePair { verifier, challenge })
}

/// Whether two strings are the same, in a time that does not depend on where they differ.
fn same_string(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    a.len() == b.len() && std::hint::black_box(a.iter().zip(b).fold(0u8, |diff, (x, y)| diff | (x ^ y))) == 0
}

fn escape_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' | '<' | '>' | '"' | '\'' => out.push_str(&format!("&#{};", c as u32)),
            _ => out.push(c),
        }
    }
    out
}

/// The page the browser tab ends on. No script, no external resources.
fn result_page(title: &str, body: &str) -> String {
    format!(
        "<!doctype html><html lang=\"{lang}\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\"><title>{title}</title>\
         <style>body{{font:16px/1.5 system-ui,sans-serif;display:grid;place-items:center;min-height:100vh;margin:0;\
         background:#16161a;color:#e8e8ee}}main{{text-align:center;padding:24px}}h1{{font-size:20px;margin:0 0 8px}}\
         p{{margin:0;color:#a0a0b0}}</style></head>\
         <body><main><h1>{title}</h1><p>{body}</p></main></body></html>",
        lang = escape_html(current_locale()),
        title = escape_html(title),
        body = escape_html(body),
    )
}

fn failed_page() -> String {
    result_page(&t!("auth.pageFailedTitle"), &t!("auth.pageFailedBody", app = APP_NAME))
}

fn done_page() -> String {
    result_page(&t!("auth.pageDoneTitle"), &t!("auth.pageDoneBody", app = APP_NAME))
}

/// What a request to the loopback server said, as far as this server reads it.
#[derive(Debug, PartialEq, Eq)]
struct RequestHead {
    method: String,
    /// The request target, as sent (`/callback?code=…`).
    target: String,
    /// The Host header ("" where there is none).
    host: String,
}

/// Read a request up to the blank line that ends its headers. `None` where
/// the connection ended, broke or sent too much before that.
async fn read_head(stream: &mut TcpStream) -> Option<Vec<u8>> {
    let mut head = Vec::new();
    let mut chunk = [0u8; 2048];
    loop {
        // The end may be cut in two by the pieces the request arrives in
        let from = head.len().saturating_sub(3);
        let n = stream.read(&mut chunk).await.ok().filter(|n| *n > 0)?;
        head.extend_from_slice(&chunk[..n]);
        if let Some(at) = head[from..].windows(4).position(|w| w == b"\r\n\r\n") {
            head.truncate(from + at);
            return Some(head);
        }
        if head.len() > MAX_REQUEST_BYTES {
            return None;
        }
    }
}

fn parse_head(head: &[u8]) -> Option<RequestHead> {
    let text = String::from_utf8_lossy(head);
    let mut lines = text.split("\r\n");
    let mut parts = lines.next()?.split(' ');
    let (method, target, version) = (parts.next()?, parts.next()?, parts.next()?);
    if method.is_empty() || target.is_empty() || !version.starts_with("HTTP/1.") || parts.next().is_some() {
        return None;
    }
    // The first Host header is the one that counts, as it is to Node
    let host = lines
        .filter_map(|line| line.split_once(':'))
        .find(|(name, _)| name.eq_ignore_ascii_case("host"))
        .map(|(_, value)| value.trim_matches([' ', '\t']).to_owned())
        .unwrap_or_default();
    Some(RequestHead { method: method.to_owned(), target: target.to_owned(), host })
}

async fn respond(stream: &mut TcpStream, status: u16, html: &str, head_only: bool) {
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        _ => "Not Found",
    };
    let mut response = format!(
        "HTTP/1.1 {status} {reason}\r\n\
         Content-Type: text/html; charset=utf-8\r\n\
         Cache-Control: no-store\r\n\
         Referrer-Policy: no-referrer\r\n\
         X-Content-Type-Options: nosniff\r\n\
         Content-Security-Policy: default-src 'none'; style-src 'unsafe-inline'\r\n\
         Connection: close\r\n\
         Content-Length: {}\r\n\r\n",
        html.len()
    )
    .into_bytes();
    if !head_only {
        response.extend_from_slice(html.as_bytes());
    }
    // A browser that has gone away is not this sign-in's trouble
    let _ = stream.write_all(&response).await;
    let _ = stream.shutdown().await;
}

/// `value || …`: the value as text where JavaScript would take it as true.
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

async fn exchange_code(code: &str, verifier: &str, fetch: &SharedFetch) -> Result<String> {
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
    let (status, json) =
        tokio::time::timeout(EXCHANGE_TIMEOUT, answer).await.map_err(|_| Error::new("The operation was aborted due to timeout"))??;
    let json = json.as_ref();
    if !(200..300).contains(&status) {
        let detail = truthy_text(json.and_then(|j| j.get("error")).and_then(|e| e.get("message")))
            .or_else(|| truthy_text(json.and_then(|j| j.get("message"))))
            .unwrap_or_else(|| format!("HTTP {status}"));
        // 200 characters where the JavaScript took 200 UTF-16 units: never half of one
        return Err(Error::new(t!("errors.signInExchange", detail = truncate_chars(&detail, 200))));
    }
    let key = json.and_then(|j| j.get("key")).and_then(Value::as_str).map(js_trim).unwrap_or_default();
    if key.is_empty() {
        return Err(Error::new(t!("errors.signInExchange", detail = "no key in the response")));
    }
    Ok(key.to_owned())
}

/// What one sign-in's connections share.
struct Session {
    port: u16,
    state: String,
    verifier: String,
    fetch: SharedFetch,
    /// A code carrying this sign-in's state has been taken: no second one is.
    exchanging: AtomicBool,
    /// The sign-in has settled; what still arrives gets the "not completed" page.
    finished: AtomicBool,
}

/// Answer one connection. `Some` is how the sign-in ends (the browser has its
/// page by then); `None` is a request that changes nothing.
async fn serve(session: Arc<Session>, mut stream: TcpStream) -> Option<Result<String>> {
    let head = tokio::time::timeout(REQUEST_TIMEOUT, read_head(&mut stream)).await.ok()??;
    let Some(request) = parse_head(&head) else {
        respond(&mut stream, 400, &failed_page(), false).await;
        return None;
    };
    let head_only = request.method == "HEAD";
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
    if request.method != "GET" || url.path() != CALLBACK_PATH || !expected_hosts.contains(&request.host) {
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

/// `url.searchParams.set(name, value)` for each of `params`.
fn set_params(url: &mut Url, params: &[(&str, &str)]) {
    let kept: Vec<(String, String)> = url
        .query_pairs()
        .filter(|(name, _)| !params.iter().any(|(set, _)| set == name))
        .map(|(name, value)| (name.into_owned(), value.into_owned()))
        .collect();
    url.query_pairs_mut().clear().extend_pairs(kept).extend_pairs(params);
}

/// The sign-in in progress.
struct Active {
    id: u64,
    cancel: CancellationToken,
}

/// OpenRouter's browser sign-in. One for the app: it holds the sign-in in
/// progress, of which there is at most one.
#[derive(Default)]
pub struct OpenRouterAuth {
    active: Mutex<Option<Active>>,
    next_id: AtomicU64,
}

/// Forgets a sign-in when it is over, however it ended (unless a newer one has taken its place).
struct Forget<'a> {
    auth: &'a OpenRouterAuth,
    id: u64,
}

impl Drop for Forget<'_> {
    fn drop(&mut self) {
        let mut active = self.auth.active.lock().unwrap_or_else(|e| e.into_inner());
        if active.as_ref().is_some_and(|active| active.id == self.id) {
            *active = None;
        }
    }
}

impl OpenRouterAuth {
    pub fn new() -> Self {
        Self::default()
    }

    /// Abandon the sign-in in progress, if any. Its `sign_in` fails with "cancelled".
    pub fn cancel_sign_in(&self) {
        if let Some(active) = self.active.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            active.cancel.cancel();
        }
    }

    /// Run one sign-in: open the authorization page with `open_external(url)`,
    /// wait for the browser to come back, and resolve to the new API key.
    /// Fails when the user declines, cancels, or lets it time out (`timeout`
    /// is `SIGN_IN_TIMEOUT` in the app). Starting a second sign-in cancels
    /// the first.
    ///
    /// `fetch` makes the one request this takes (the code for the key); it is
    /// the app's injected one, which follows the system proxy.
    pub async fn sign_in<F, Fut>(&self, open_external: F, fetch: SharedFetch, timeout: Duration) -> Result<String>
    where
        F: FnOnce(String) -> Fut,
        Fut: Future<Output = Result<()>>,
    {
        self.cancel_sign_in();

        let PkcePair { verifier, challenge } = pkce_pair()?;
        let state = random_token(16)?;
        let cancel = CancellationToken::new();
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        *self.active.lock().unwrap_or_else(|e| e.into_inner()) = Some(Active { id, cancel: cancel.clone() });
        let _forget = Forget { auth: self, id };
        let cancelled = || Error::new(t!("errors.signInCancelled"));

        // The servers are closed when this function is left, whichever way
        let v4 = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let port = v4.local_addr()?.port();
        if cancel.is_cancelled() {
            return Err(cancelled());
        }
        // "localhost" resolves to ::1 first on some systems; answer there too
        // when the machine has IPv6 loopback and the port is free on it
        let v6 = TcpListener::bind((Ipv6Addr::LOCALHOST, port)).await.ok();
        if cancel.is_cancelled() {
            return Err(cancelled());
        }
        let accept_v6 = || async {
            match &v6 {
                Some(listener) => listener.accept().await,
                None => std::future::pending().await,
            }
        };

        let deadline = tokio::time::sleep(timeout);
        tokio::pin!(deadline);

        let auth_url = provider("openrouter").and_then(|p| p.auth_url.as_deref()).unwrap_or_default();
        let mut auth_url = Url::parse(auth_url).map_err(|err| Error::new(format!("OpenRouter's sign-in page: {err}")))?;
        set_params(
            &mut auth_url,
            &[
                ("callback_url", &format!("http://localhost:{port}{CALLBACK_PATH}")),
                ("code_challenge", &challenge),
                ("code_challenge_method", "S256"),
                ("state", &state),
                ("key_label", APP_NAME),
            ],
        );
        let session =
            Arc::new(Session { port, state, verifier, fetch, exchanging: AtomicBool::new(false), finished: AtomicBool::new(false) });

        // The page is opened while the servers already answer: the browser may be back before the opener is
        let opening = open_external(auth_url.into());
        tokio::pin!(opening);
        let mut opened = false;
        let mut connections = FuturesUnordered::new();
        let take = |accepted: std::io::Result<(TcpStream, std::net::SocketAddr)>, connections: &mut FuturesUnordered<_>| {
            if let Ok((stream, _)) = accepted {
                connections.push(serve(session.clone(), stream));
            }
        };
        let result = loop {
            tokio::select! {
                biased;
                // Cancelled or timed out: the connections are dropped with the servers
                _ = cancel.cancelled() => return Err(cancelled()),
                _ = &mut deadline => return Err(Error::new(t!("errors.signInTimeout"))),
                result = &mut opening, if !opened => {
                    opened = true;
                    result?;
                }
                Some(outcome) = connections.next(), if !connections.is_empty() => {
                    if let Some(result) = outcome {
                        break result;
                    }
                }
                accepted = v4.accept() => take(accepted, &mut connections),
                accepted = accept_v6() => take(accepted, &mut connections),
            }
        };
        // Settled by the browser. Requests already on their way still get an
        // answer (the "not completed" page); no new one is taken.
        session.finished.store(true, Ordering::SeqCst);
        if !connections.is_empty() {
            tokio::spawn(async move {
                let _ = tokio::time::timeout(LINGER, async { while connections.next().await.is_some() {} }).await;
            });
        }
        result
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

    #[test]
    fn the_result_page_escapes_what_it_is_given_and_loads_nothing() {
        let page = result_page("a <b> & \"c\"", "it's");
        assert!(page.starts_with("<!doctype html><html lang=\""));
        assert!(page.contains("<title>a &#60;b&#62; &#38; &#34;c&#34;</title>"));
        assert!(page.contains("<h1>a &#60;b&#62; &#38; &#34;c&#34;</h1><p>it&#39;s</p>"));
        assert!(!page.contains("<script") && !page.contains("http"));
        assert!(page.contains("<style>body{font:16px/1.5 system-ui,sans-serif;"));
    }

    #[test]
    fn a_request_is_read_for_its_method_target_and_first_host() {
        let head = parse_head(b"GET /callback?code=a%20b HTTP/1.1\r\nUser-Agent: x\r\nhOsT:  localhost:1234 \r\nHost: other").unwrap();
        assert_eq!(head, RequestHead { method: "GET".into(), target: "/callback?code=a%20b".into(), host: "localhost:1234".into() });
        assert_eq!(parse_head(b"POST / HTTP/1.0").unwrap().host, "");
        for bad in [&b""[..], b"GET", b"GET /", b"GET / HTTP/2", b"GET / x HTTP/1.1", b" / HTTP/1.1", b"GET  HTTP/1.1"] {
            assert_eq!(parse_head(bad), None, "{:?}", String::from_utf8_lossy(bad));
        }
    }

    #[test]
    fn setting_a_parameter_replaces_it() {
        let mut url = Url::parse("https://example.test/auth?keep=1&state=old").unwrap();
        set_params(&mut url, &[("state", "new"), ("callback_url", "http://localhost:1/callback")]);
        assert_eq!(url.as_str(), "https://example.test/auth?keep=1&state=new&callback_url=http%3A%2F%2Flocalhost%3A1%2Fcallback");
    }

    #[test]
    fn a_reason_is_taken_as_javascript_would_take_it() {
        assert_eq!(truthy_text(Some(&json!("no"))), Some("no".into()));
        assert_eq!(truthy_text(Some(&json!(403))), Some("403".into()));
        for nothing in [json!(""), json!(null), json!(0), json!(false)] {
            assert_eq!(truthy_text(Some(&nothing)), None, "{nothing}");
        }
        assert_eq!(truthy_text(None), None);
        assert_eq!(js_trim(" \u{feff}key\r\n"), "key");
    }
}
