//! What the tests share: a sign-in that is started and waiting, the "browser" that visits its
//! callback, and the stand-in for OpenRouter's side of the code exchange.

use openchat_auth::{OpenRouterAuth, SIGN_IN_TIMEOUT};
use openchat_core::Result;
use openchat_core::http::testing::fetch_fn;
use openchat_core::http::{Request, Response, SharedFetch};
use serde_json::{Value, json};
use std::io;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use url::Url;

// --- The browser ---

/// What the loopback server answered.
pub struct Page {
    pub status: u16,
    pub body: String,
}

/// Send `request` to the loopback server on `address` and read what comes back.
pub async fn exchange_bytes(address: (&str, u16), request: String) -> io::Result<Page> {
    let mut stream = TcpStream::connect(address).await?;
    stream.write_all(request.as_bytes()).await?;
    let mut response = Vec::new();
    stream.read_to_end(&mut response).await?;
    let response = String::from_utf8(response).expect("the page is text");
    let (head, body) = response.split_once("\r\n\r\n").expect("a response with headers");
    let status = head.split(' ').nth(1).and_then(|code| code.parse().ok()).expect("a status line");
    Ok(Page { status, body: body.to_owned() })
}

/// The request target of `url`: its path and query.
pub fn target(url: &Url) -> String {
    match url.query() {
        Some(query) => format!("{}?{query}", url.path()),
        None => url.path().to_owned(),
    }
}

/// GET a loopback URL the way a browser redirect would.
pub async fn get(url: &Url) -> io::Result<Page> {
    get_as(url, &format!("localhost:{}", url.port().unwrap())).await
}

/// The same, under another Host name.
pub async fn get_as(url: &Url, host: &str) -> io::Result<Page> {
    let request = format!("GET {} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n", target(url));
    exchange_bytes(("127.0.0.1", url.port().unwrap()), request).await
}

/// Nothing answers on the port any more.
pub async fn assert_gone(url: &Url) {
    let Err(err) = get(url).await else { panic!("the server still answers") };
    assert!(matches!(err.kind(), io::ErrorKind::ConnectionRefused | io::ErrorKind::ConnectionReset), "{err:?}");
}

// --- OpenRouter's side of the exchange ---

/// The requests a stand-in was sent.
pub type Calls = Arc<Mutex<Vec<Request>>>;

/// A fetch stand-in for the code exchange that records what it was sent.
pub fn exchange_stub(status: u16, json: Value) -> (Calls, SharedFetch) {
    let calls = Calls::default();
    let seen = calls.clone();
    let fetch = fetch_fn(move |request: Request| {
        seen.lock().unwrap().push(request);
        let response = Response::json(status, &json);
        async move { Ok(response) }
    });
    (calls, fetch)
}

/// A stand-in that issues the key `sk-or-v1-test`.
pub fn key_stub() -> (Calls, SharedFetch) {
    exchange_stub(200, json!({ "key": "sk-or-v1-test" }))
}

/// The JSON body of a request a stand-in recorded.
pub fn body_of(request: &Request) -> Value {
    serde_json::from_str(&request.body_text()).unwrap()
}

// --- A sign-in under way ---

/// A sign-in that has opened its authorization page and is waiting for the browser.
pub struct Started {
    /// The address the sign-in asked to have opened.
    pub auth_url: Url,
    result: JoinHandle<Result<String>>,
}

impl Started {
    /// The callback address the authorization address names.
    pub fn callback(&self) -> Url {
        Url::parse(&param(&self.auth_url, "callback_url").unwrap()).unwrap()
    }

    /// The state value the authorization address carries.
    pub fn state(&self) -> String {
        param(&self.auth_url, "state").unwrap()
    }

    /// The callback URL as the provider would redirect to it.
    pub fn callback_with(&self, code: &str, state: Option<&str>) -> Url {
        let mut url = self.callback();
        url.query_pairs_mut().append_pair("code", code);
        if let Some(state) = state {
            url.query_pairs_mut().append_pair("state", state);
        }
        url
    }

    /// How the sign-in ended.
    pub async fn result(self) -> Result<String> {
        self.result.await.unwrap()
    }
}

/// The first query parameter called `name`.
pub fn param(url: &Url, name: &str) -> Option<String> {
    url.query_pairs().find(|(key, _)| key == name).map(|(_, value)| value.into_owned())
}

/// Start a sign-in. Resolves, once the authorization page has been "opened",
/// to the opened URL and the sign-in still running.
pub async fn start_with(auth: &Arc<OpenRouterAuth>, fetch: SharedFetch, timeout: Duration) -> Started {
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

/// The same, with the time limit the app gives a sign-in.
pub async fn start(auth: &Arc<OpenRouterAuth>, fetch: SharedFetch) -> Started {
    start_with(auth, fetch, SIGN_IN_TIMEOUT).await
}

/// The message a sign-in failed with.
pub fn message(result: Result<String>) -> String {
    result.expect_err("the sign-in fails").message().to_owned()
}
