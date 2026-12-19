// The OpenRouter browser sign-in, end to end: the port of
// tests/openrouterAuth.test.js, test for test and in its order; what was
// added for the Rust side is at the end. The "browser" is a few lines that
// send a GET to the loopback server, and the code exchange is a stand-in.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use openchat_auth::{OpenRouterAuth, SIGN_IN_TIMEOUT, pkce_pair};
use openchat_core::http::{FetchError, Method, Request, Response, SharedFetch, fetch_fn};
use openchat_core::shared::provider;
use openchat_core::{APP_NAME, Error, Result, t};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::io;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use url::Url;

struct Page {
    status: u16,
    body: String,
}

/// Send `request` to the loopback server on `address` and read what comes back.
async fn exchange_bytes(address: (&str, u16), request: String) -> io::Result<Page> {
    let mut stream = TcpStream::connect(address).await?;
    stream.write_all(request.as_bytes()).await?;
    let mut response = Vec::new();
    stream.read_to_end(&mut response).await?;
    let response = String::from_utf8(response).expect("the page is text");
    let (head, body) = response.split_once("\r\n\r\n").expect("a response with headers");
    let status = head.split(' ').nth(1).and_then(|code| code.parse().ok()).expect("a status line");
    Ok(Page { status, body: body.to_owned() })
}

fn target(url: &Url) -> String {
    match url.query() {
        Some(query) => format!("{}?{query}", url.path()),
        None => url.path().to_owned(),
    }
}

/// GET a loopback URL the way a browser redirect would.
async fn get(url: &Url) -> io::Result<Page> {
    get_as(url, &format!("localhost:{}", url.port().unwrap())).await
}

/// The same, under another Host name.
async fn get_as(url: &Url, host: &str) -> io::Result<Page> {
    let request = format!("GET {} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n", target(url));
    exchange_bytes(("127.0.0.1", url.port().unwrap()), request).await
}

type Calls = Arc<Mutex<Vec<Request>>>;

/// A fetch stand-in for the code exchange that records what it was sent.
fn exchange_stub(status: u16, json: Value) -> (Calls, SharedFetch) {
    let calls = Calls::default();
    let seen = calls.clone();
    let fetch = fetch_fn(move |request: Request| {
        seen.lock().unwrap().push(request);
        let response = Response::json(status, &json);
        async move { Ok(response) }
    });
    (calls, fetch)
}

fn key_stub() -> (Calls, SharedFetch) {
    exchange_stub(200, json!({ "key": "sk-or-v1-test" }))
}

fn body_of(request: &Request) -> Value {
    serde_json::from_str(&request.body_text()).unwrap()
}

struct Started {
    auth_url: Url,
    result: JoinHandle<Result<String>>,
}

impl Started {
    fn callback(&self) -> Url {
        Url::parse(&param(&self.auth_url, "callback_url").unwrap()).unwrap()
    }

    fn state(&self) -> String {
        param(&self.auth_url, "state").unwrap()
    }

    /// The callback URL as the provider would redirect to it.
    fn callback_with(&self, code: &str, state: Option<&str>) -> Url {
        let mut url = self.callback();
        url.query_pairs_mut().append_pair("code", code);
        if let Some(state) = state {
            url.query_pairs_mut().append_pair("state", state);
        }
        url
    }

    async fn result(self) -> Result<String> {
        self.result.await.unwrap()
    }
}

fn param(url: &Url, name: &str) -> Option<String> {
    url.query_pairs().find(|(key, _)| key == name).map(|(_, value)| value.into_owned())
}

/// Start a sign-in. Resolves, once the authorization page has been "opened",
/// to the opened URL and the sign-in still running.
async fn start_with(auth: &Arc<OpenRouterAuth>, fetch: SharedFetch, timeout: Duration) -> Started {
    let (opened, when_opened) = oneshot::channel();
    let auth = auth.clone();
    let result = tokio::spawn(async move {
        let open_external = move |url: String| async move {
            let _ = opened.send(url);
            Ok(())
        };
        auth.sign_in(open_external, fetch, timeout).await
    });
    let auth_url = Url::parse(&when_opened.await.expect("the authorization page was opened")).unwrap();
    Started { auth_url, result }
}

async fn start(auth: &Arc<OpenRouterAuth>, fetch: SharedFetch) -> Started {
    start_with(auth, fetch, SIGN_IN_TIMEOUT).await
}

fn message(result: Result<String>) -> String {
    result.expect_err("the sign-in fails").message().to_owned()
}

/// Nothing answers on the port any more.
async fn assert_gone(url: &Url) {
    let Err(err) = get(url).await else { panic!("the server still answers") };
    assert!(matches!(err.kind(), io::ErrorKind::ConnectionRefused | io::ErrorKind::ConnectionReset), "{err:?}");
}

#[test]
fn pkce_pair_the_challenge_is_the_base64url_sha_256_of_the_verifier() {
    let pair = pkce_pair().unwrap();
    assert_eq!(pair.verifier.len(), 43);
    assert!(pair.verifier.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-'), "{}", pair.verifier);
    assert_eq!(pair.challenge, URL_SAFE_NO_PAD.encode(Sha256::digest(pair.verifier.as_bytes())));
    assert_ne!(pkce_pair().unwrap().verifier, pair.verifier);
}

#[tokio::test]
async fn sign_in_opens_the_provider_page_with_a_loopback_callback_and_resolves_to_the_exchanged_key() {
    let auth = Arc::new(OpenRouterAuth::new());
    let (calls, fetch) = key_stub();
    let started = start(&auth, fetch).await;
    let auth_url = started.auth_url.clone();
    let visited = {
        let url = started.callback_with("auth-code-1", Some(&started.state()));
        tokio::spawn(async move { get(&url).await })
    };

    let openrouter = provider("openrouter").unwrap();
    assert_eq!(format!("{}{}", auth_url.origin().ascii_serialization(), auth_url.path()), openrouter.auth_url.clone().unwrap());
    assert_eq!(param(&auth_url, "code_challenge_method").as_deref(), Some("S256"));
    assert_eq!(param(&auth_url, "key_label").as_deref(), Some(APP_NAME));
    let callback = started.callback();
    assert_eq!(callback.scheme(), "http");
    assert_eq!(callback.host_str(), Some("localhost"));
    assert_eq!(callback.path(), "/callback");
    assert!(callback.port().unwrap() > 0);

    assert_eq!(started.result().await.unwrap(), "sk-or-v1-test");
    let page = visited.await.unwrap().unwrap();
    assert_eq!(page.status, 200);
    assert!(page.body.contains(&t!("auth.pageDoneTitle")));
    assert!(!page.body.contains("sk-or-v1-test"), "the key never reaches the browser tab");

    let calls = calls.lock().unwrap().clone();
    assert_eq!(calls.len(), 1);
    let call = &calls[0];
    assert_eq!(call.url, format!("{}/auth/keys", openrouter.base_url));
    assert_eq!(call.method, Method::Post);
    assert_eq!(call.header_value("content-type"), Some("application/json"));
    let body = body_of(call);
    assert_eq!(body["code"], "auth-code-1");
    assert_eq!(body["code_challenge_method"], "S256");
    // The verifier sent in the exchange is the one the opened URL's challenge was derived from
    let verifier = body["code_verifier"].as_str().unwrap();
    assert_eq!(Some(URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))), param(&auth_url, "code_challenge"));
    assert!(!auth_url.as_str().contains(verifier), "the verifier is never put in a URL");

    // The one-shot server is gone once the sign-in settles
    assert_gone(&callback).await;
}

#[tokio::test]
async fn sign_in_a_code_without_this_sign_ins_state_is_refused_and_the_sign_in_keeps_waiting() {
    let auth = Arc::new(OpenRouterAuth::new());
    let (calls, fetch) = key_stub();
    let started = start(&auth, fetch).await;

    let forged = started.callback_with("forged", Some("not-the-state"));
    assert_eq!(get(&forged).await.unwrap().status, 400);
    let stateless = started.callback_with("forged", None);
    assert_eq!(get(&stateless).await.unwrap().status, 400);
    assert_eq!(calls.lock().unwrap().len(), 0);

    let real = started.callback_with("real", Some(&started.state()));
    assert_eq!(get(&real).await.unwrap().status, 200);
    assert_eq!(started.result().await.unwrap(), "sk-or-v1-test");
    let calls = calls.lock().unwrap();
    assert_eq!(calls.len(), 1);
    assert_eq!(body_of(&calls[0])["code"], "real");
}

#[tokio::test]
async fn sign_in_other_paths_methods_and_host_names_get_nothing() {
    let auth = Arc::new(OpenRouterAuth::new());
    let (calls, fetch) = key_stub();
    let started = start(&auth, fetch).await;
    let callback = started.callback();
    let with_code = started.callback_with("x", Some(&started.state()));

    assert_eq!(get(&callback.join("/").unwrap()).await.unwrap().status, 404);
    assert_eq!(get(&callback.join("/callback/extra").unwrap()).await.unwrap().status, 404);
    // A request that reached this port under another DNS name (rebinding)
    assert_eq!(get_as(&with_code, &format!("attacker.example:{}", callback.port().unwrap())).await.unwrap().status, 404);
    // (The JavaScript test names "methods" and tries none. Here are two.)
    let port = callback.port().unwrap();
    for method in ["POST", "HEAD"] {
        let request =
            format!("{method} {} HTTP/1.1\r\nHost: localhost:{port}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n", target(&with_code));
        let page = exchange_bytes(("127.0.0.1", port), request).await.unwrap();
        assert_eq!(page.status, 404, "{method}");
        assert_eq!(page.body.is_empty(), method == "HEAD");
    }
    assert_eq!(calls.lock().unwrap().len(), 0);

    auth.cancel_sign_in();
    assert_eq!(message(started.result().await), t!("errors.signInCancelled"));
}

#[tokio::test]
async fn sign_in_the_user_declining_in_the_browser_rejects() {
    let auth = Arc::new(OpenRouterAuth::new());
    let (calls, fetch) = key_stub();
    let started = start(&auth, fetch).await;
    let callback = started.callback();
    let visited = tokio::spawn(async move { get(&callback).await });
    assert_eq!(message(started.result().await), t!("errors.signInDenied"));
    assert!(visited.await.unwrap().unwrap().body.contains(&t!("auth.pageFailedTitle")));
    assert_eq!(calls.lock().unwrap().len(), 0);
}

#[tokio::test]
async fn sign_in_a_refused_exchange_rejects_with_the_providers_reason() {
    let auth = Arc::new(OpenRouterAuth::new());
    let (_, fetch) = exchange_stub(403, json!({ "error": { "message": "Invalid code or code_verifier" } }));
    let started = start(&auth, fetch).await;
    let url = started.callback_with("stale", Some(&started.state()));
    let visited = tokio::spawn(async move { get(&url).await });
    let reason = message(started.result().await);
    assert_eq!(reason, t!("errors.signInExchange", detail = "Invalid code or code_verifier"));
    assert!(reason.contains("Invalid code or code_verifier"));
    assert!(visited.await.unwrap().unwrap().body.contains(&t!("auth.pageFailedTitle")));
}

#[tokio::test]
async fn sign_in_a_200_exchange_without_a_key_rejects() {
    let auth = Arc::new(OpenRouterAuth::new());
    let (_, fetch) = exchange_stub(200, json!({}));
    let started = start(&auth, fetch).await;
    let url = started.callback_with("c", Some(&started.state()));
    let visited = tokio::spawn(async move { get(&url).await });
    assert_eq!(message(started.result().await), t!("errors.signInExchange", detail = "no key in the response"));
    assert_eq!(visited.await.unwrap().unwrap().status, 200);
}

#[tokio::test]
async fn sign_in_times_out_and_closes_its_server() {
    let auth = Arc::new(OpenRouterAuth::new());
    let (_, fetch) = key_stub();
    let started = start_with(&auth, fetch, Duration::from_millis(30)).await;
    let callback = started.callback();
    assert_eq!(message(started.result().await), t!("errors.signInTimeout"));
    assert_gone(&callback).await;
}

#[tokio::test]
async fn sign_in_starting_a_second_sign_in_cancels_the_first() {
    let auth = Arc::new(OpenRouterAuth::new());
    let first = start(&auth, key_stub().1).await;
    let second = start(&auth, key_stub().1).await;
    let (first_port, first_state) = (first.callback().port(), first.state());
    assert_eq!(message(first.result().await), t!("errors.signInCancelled"));
    assert_ne!(first_port, second.callback().port());
    assert_ne!(first_state, second.state());
    auth.cancel_sign_in();
    assert_eq!(message(second.result().await), t!("errors.signInCancelled"));
}

#[tokio::test]
async fn sign_in_a_browser_that_cannot_be_opened_rejects_and_leaves_nothing_listening() {
    let auth = OpenRouterAuth::new();
    let seen = Arc::new(Mutex::new(None));
    let opened = seen.clone();
    let result = auth
        .sign_in(
            move |url: String| async move {
                *opened.lock().unwrap() = Some(url);
                Err(Error::new("no browser"))
            },
            key_stub().1,
            SIGN_IN_TIMEOUT,
        )
        .await;
    assert!(message(result).contains("no browser"));
    let auth_url = Url::parse(seen.lock().unwrap().as_deref().unwrap()).unwrap();
    assert_gone(&Url::parse(&param(&auth_url, "callback_url").unwrap()).unwrap()).await;
    // Nothing left to cancel
    auth.cancel_sign_in();
}

#[tokio::test]
async fn sign_in_a_stray_codeless_callback_during_an_active_exchange_does_not_abort_it() {
    let auth = Arc::new(OpenRouterAuth::new());
    let (release_exchange, exchange_gate) = oneshot::channel::<()>();
    let exchange_gate = Arc::new(Mutex::new(Some(exchange_gate)));
    let (entered, in_exchange) = oneshot::channel::<()>();
    let entered = Arc::new(Mutex::new(Some(entered)));
    let fetch = fetch_fn(move |_request: Request| {
        let gate = exchange_gate.lock().unwrap().take().expect("one exchange");
        let entered = entered.lock().unwrap().take();
        async move {
            if let Some(entered) = entered {
                let _ = entered.send(());
            }
            gate.await.map_err(|_| FetchError::Network("the test ended".into()))?;
            Ok(Response::json(200, &json!({ "key": "sk-or-late" })))
        }
    });
    let started = start(&auth, fetch).await;
    let good = started.callback_with("c1", Some(&started.state()));
    let first_request = tokio::spawn(async move { get(&good).await });
    // Wait until the server is in the exchange (the JavaScript waits 25 ms and hopes)
    in_exchange.await.unwrap();
    let stray = get(&started.callback()).await.unwrap(); // no code
    assert_eq!(stray.status, 400);
    release_exchange.send(()).unwrap();
    assert_eq!(started.result().await.unwrap(), "sk-or-late");
    assert_eq!(first_request.await.unwrap().unwrap().status, 200);
}

// ------------------------------------------- added for the Rust side

#[tokio::test]
async fn sign_in_answers_on_the_ipv6_loopback_too_where_there_is_one() {
    let auth = Arc::new(OpenRouterAuth::new());
    let started = start(&auth, key_stub().1).await;
    let port = started.callback().port().unwrap();
    let url = started.callback_with("v6", Some(&started.state()));
    let request = format!("GET {} HTTP/1.1\r\nHost: [::1]:{port}\r\nConnection: close\r\n\r\n", target(&url));
    match exchange_bytes(("::1", port), request).await {
        Ok(page) => {
            assert_eq!(page.status, 200);
            assert_eq!(started.result().await.unwrap(), "sk-or-v1-test");
        }
        // A machine without IPv6 loopback, or with the port taken there: IPv4 alone serves
        Err(_) => {
            let url = started.callback_with("v4", Some(&started.state()));
            assert_eq!(get_as(&url, &format!("127.0.0.1:{port}")).await.unwrap().status, 200);
            assert_eq!(started.result().await.unwrap(), "sk-or-v1-test");
        }
    }
}

#[tokio::test]
async fn sign_in_reads_the_callback_the_way_a_browser_writes_it() {
    let auth = Arc::new(OpenRouterAuth::new());
    let (calls, fetch) = exchange_stub(200, json!({ "key": "  sk-or-v1-padded\n" }));
    let started = start(&auth, fetch).await;
    let port = started.callback().port().unwrap();
    let ask = |request: String| exchange_bytes(("127.0.0.1", port), request);

    // What is not a request at all
    assert_eq!(ask("nonsense\r\n\r\n".into()).await.unwrap().status, 400);
    // A path that only looks like the callback
    let host = format!("localhost:{port}");
    assert_eq!(ask(format!("GET /call%62ack?code=x HTTP/1.1\r\nHost: {host}\r\n\r\n")).await.unwrap().status, 404);
    assert_eq!(ask("GET /callback HTTP/1.1\r\n\r\n".into()).await.unwrap().status, 404);
    // A code with characters a URL escapes arrives as it was issued, in a request that comes in pieces
    let state = started.state();
    let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let request = format!("GET /x/../callback?state={state}&code=a%2Fb+c%3D HTTP/1.1\r\nhost: {host}\r\n\r\n");
    for piece in request.as_bytes().chunks(7) {
        stream.write_all(piece).await.unwrap();
        stream.flush().await.unwrap();
        tokio::task::yield_now().await;
    }
    let mut response = String::new();
    stream.read_to_string(&mut response).await.unwrap();
    assert!(response.starts_with("HTTP/1.1 200 OK\r\n"), "{response}");
    for header in [
        "Content-Type: text/html; charset=utf-8",
        "Cache-Control: no-store",
        "Referrer-Policy: no-referrer",
        "X-Content-Type-Options: nosniff",
        "Content-Security-Policy: default-src 'none'; style-src 'unsafe-inline'",
        "Connection: close",
    ] {
        assert!(response.contains(&format!("\r\n{header}\r\n")), "{header}");
    }
    assert!(response.contains(&t!("auth.pageDoneBody", app = APP_NAME)));
    // The key is taken without the white space around it
    assert_eq!(started.result().await.unwrap(), "sk-or-v1-padded");
    assert_eq!(body_of(&calls.lock().unwrap()[0])["code"], "a/b c=");
}

#[tokio::test]
async fn sign_in_an_exchange_that_cannot_be_made_or_read_rejects() {
    let auth = Arc::new(OpenRouterAuth::new());
    // Nothing answers
    let fetch = fetch_fn(|_request: Request| async { Err(FetchError::Network("no route to host".into())) });
    let started = start(&auth, fetch).await;
    let url = started.callback_with("c", Some(&started.state()));
    assert_eq!(get(&url).await.unwrap().status, 200);
    assert_eq!(message(started.result().await), "no route to host");

    // An answer that is not JSON is reported by its status
    let fetch = fetch_fn(|_request: Request| async { Ok(Response::text(502, "<html>Bad Gateway</html>")) });
    let started = start(&auth, fetch).await;
    let url = started.callback_with("c", Some(&started.state()));
    assert_eq!(get(&url).await.unwrap().status, 200);
    assert_eq!(message(started.result().await), t!("errors.signInExchange", detail = "HTTP 502"));

    // A reason of any length is cut to 200 characters, whole ones
    let (_, fetch) = exchange_stub(400, json!({ "message": "語".repeat(500) }));
    let started = start(&auth, fetch).await;
    let url = started.callback_with("c", Some(&started.state()));
    assert_eq!(get(&url).await.unwrap().status, 200);
    assert_eq!(message(started.result().await), t!("errors.signInExchange", detail = "語".repeat(200)));
}

#[test]
fn a_sign_in_can_be_awaited_on_any_thread() {
    fn shared<T: Send + Sync>() {}
    shared::<OpenRouterAuth>();
    fn sendable<T: Send>(_: T) {}
    let auth = OpenRouterAuth::new();
    sendable(auth.sign_in(|_url: String| async { Ok(()) }, key_stub().1, SIGN_IN_TIMEOUT));
}
