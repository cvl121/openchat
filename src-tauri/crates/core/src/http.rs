//! HTTP as the rest of the app sees it: one [`Fetch`] that is handed in. The app hands in
//! [`SystemFetch`] (follows the system proxy, keeps no cookies, caches nothing: these are API
//! calls, not page loads); tests hand in a closure ([`testing::fetch_fn`]). No crate builds a
//! client of its own, so every request follows the proxy and every test can replace the network.
//!
//! Time limits and stopping are the caller's. A [`Fetch`] has no way to be given either: the
//! caller wraps the future (`tokio::time::timeout`, or `tokio::select!` with a
//! `CancellationToken`), and dropping the future ends the request, body included. The one limit
//! [`SystemFetch`] sets itself is on connecting (`CONNECT_TIMEOUT`, half a minute); once a
//! server has answered, a response may take as long as the caller lets it.

use bytes::Bytes;
use futures_util::stream::{Stream, StreamExt};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

/// A future that is boxed so that a trait can return it.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// A response body, as the pieces it arrives in.
pub type BodyStream = Pin<Box<dyn Stream<Item = Result<Bytes, FetchError>> + Send>>;

/// The [`Fetch`] the app is given, shared by everything that sends a request.
pub type SharedFetch = Arc<dyn Fetch>;

/// How long [`SystemFetch`] waits for a connection before the request fails as
/// [`FetchError::Network`]. A server that cannot be reached so fails in this time, and does not
/// keep the user waiting for the caller's own, much longer limit on a whole reply.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);

/// Why a request got no usable response. Each kind carries the detail as text; an HTTP error
/// status is not one of them (that is a [`Response`] whose [`Response::ok`] is false).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FetchError {
    /// No response: the name did not resolve, nothing answered, TLS failed.
    #[error("{0}")]
    Network(String),
    /// The response began and then broke off.
    #[error("{0}")]
    Body(String),
    /// The body was not the JSON that was asked for.
    #[error("{0}")]
    Decode(String),
}

/// The HTTP methods the app sends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    /// `GET`
    Get,
    /// `POST`
    Post,
}

impl Method {
    /// The method as it is written in a request line.
    pub fn as_str(self) -> &'static str {
        match self {
            Method::Get => "GET",
            Method::Post => "POST",
        }
    }
}

/// A request, as a [`Fetch`] is given it. Built in a chain:
/// `Request::post(url).header("Authorization", key).json(&body)`.
#[derive(Debug, Clone)]
pub struct Request {
    /// `GET` or `POST`.
    pub method: Method,
    /// The whole address, query included.
    pub url: String,
    /// The headers, in the order they were added. The same name may be there twice.
    pub headers: Vec<(String, String)>,
    /// The body, if the request has one.
    pub body: Option<Vec<u8>>,
}

impl Request {
    /// A `GET` of `url`, with no headers yet.
    pub fn get(url: impl Into<String>) -> Self {
        Self { method: Method::Get, url: url.into(), headers: Vec::new(), body: None }
    }

    /// A `POST` to `url`, with no headers and no body yet.
    pub fn post(url: impl Into<String>) -> Self {
        Self { method: Method::Post, url: url.into(), headers: Vec::new(), body: None }
    }

    /// The request with one more header.
    pub fn header(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.headers.push((name.into(), value.into()));
        self
    }

    /// The request with this body. No Content-Type is set for it.
    pub fn body(mut self, body: impl Into<Vec<u8>>) -> Self {
        self.body = Some(body.into());
        self
    }

    /// The request with a JSON body and its Content-Type.
    pub fn json(self, value: &serde_json::Value) -> Self {
        self.header("Content-Type", "application/json").body(value.to_string())
    }
}

/// A response whose status and headers are in. The body is still arriving: read it piece by
/// piece from `body`, or all at once with one of the `into_` functions.
pub struct Response {
    /// The HTTP status code.
    pub status: u16,
    /// The headers, with their names in lower case.
    pub headers: Vec<(String, String)>,
    /// The body, as the pieces it arrives in.
    pub body: BodyStream,
}

impl std::fmt::Debug for Response {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Response").field("status", &self.status).field("headers", &self.headers).finish_non_exhaustive()
    }
}

impl Response {
    /// A response out of its parts. The header names are put in lower case.
    pub fn new(status: u16, headers: Vec<(String, String)>, body: BodyStream) -> Self {
        let headers = headers.into_iter().map(|(name, value)| (name.to_ascii_lowercase(), value)).collect();
        Self { status, headers, body }
    }

    /// Whether the status is a 2xx.
    pub fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }

    /// The value of a header (its name in any case): the first one, where there are several.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }

    /// The whole body.
    pub async fn into_bytes(mut self) -> Result<Vec<u8>, FetchError> {
        let mut all = Vec::new();
        while let Some(piece) = self.body.next().await {
            all.extend_from_slice(&piece?);
        }
        Ok(all)
    }

    /// The whole body as text (bytes that are not UTF-8 become U+FFFD).
    pub async fn into_text(self) -> Result<String, FetchError> {
        Ok(String::from_utf8_lossy(&self.into_bytes().await?).into_owned())
    }

    /// The whole body, parsed as JSON.
    pub async fn into_json<T: serde::de::DeserializeOwned>(self) -> Result<T, FetchError> {
        serde_json::from_slice(&self.into_bytes().await?).map_err(|err| FetchError::Decode(err.to_string()))
    }
}

/// The one way a request leaves the Rust side. The app's is [`SystemFetch`]; a test's is a
/// closure ([`testing::fetch_fn`]).
pub trait Fetch: Send + Sync {
    /// Sends `request` and resolves once the response's status and headers are in, or with the
    /// reason there is no response. An HTTP error status is a response, not an error.
    fn fetch(&self, request: Request) -> BoxFuture<'_, Result<Response, FetchError>>;
}

/// The [`Fetch`] the app runs on: follows the system's proxy settings (and the usual environment
/// variables), trusts what the operating system trusts, keeps no cookies and no cache.
pub struct SystemFetch {
    client: reqwest::Client,
}

impl SystemFetch {
    /// A client that sends `user_agent` where a request names none of its own. Fails when the
    /// client cannot be built (its TLS setup, in practice).
    pub fn new(user_agent: &str) -> Result<Self, FetchError> {
        // TLS needs its crypto backend named once per process; whoever is
        // first does it. `ring`: it builds with a C compiler alone on every
        // platform the app is built for, and the updater plugin uses it too
        // (one backend in the binary, not two). rustls marks it deprecated
        // for having no post-quantum key exchange, which no provider's API
        // asks for.
        #[allow(deprecated)]
        if rustls::crypto::CryptoProvider::get_default().is_none() {
            let _ = rustls::crypto::ring::default_provider().install_default();
        }
        let client = reqwest::Client::builder()
            .user_agent(user_agent)
            .connect_timeout(CONNECT_TIMEOUT)
            .build()
            .map_err(|err| FetchError::Network(describe(&err)))?;
        Ok(Self { client })
    }
}

/// An error with what caused it: reqwest's own text stops at "error sending request".
fn describe(err: &reqwest::Error) -> String {
    let mut text = err.to_string();
    let mut source = std::error::Error::source(err);
    while let Some(cause) = source {
        let cause_text = cause.to_string();
        if !text.contains(&cause_text) {
            text.push_str(": ");
            text.push_str(&cause_text);
        }
        source = cause.source();
    }
    text
}

impl Fetch for SystemFetch {
    fn fetch(&self, request: Request) -> BoxFuture<'_, Result<Response, FetchError>> {
        Box::pin(async move {
            let method = reqwest::Method::from_bytes(request.method.as_str().as_bytes()).expect("a known method");
            let mut builder = self.client.request(method, &request.url);
            for (name, value) in &request.headers {
                builder = builder.header(name, value);
            }
            if let Some(body) = request.body {
                builder = builder.body(body);
            }
            let response = builder.send().await.map_err(|err| FetchError::Network(describe(&err)))?;
            let status = response.status().as_u16();
            let headers = response
                .headers()
                .iter()
                .map(|(name, value)| (name.as_str().to_owned(), String::from_utf8_lossy(value.as_bytes()).into_owned()))
                .collect();
            let body = response.bytes_stream().map(|piece| piece.map_err(|err| FetchError::Body(describe(&err))));
            Ok(Response::new(status, headers, Box::pin(body)))
        })
    }
}

/// Stand-ins for the network, for tests: a [`Fetch`] made of a closure, responses made by hand,
/// and a look at what a request holds. This crate's tests use them and so do the tests of the
/// crates that send requests, which is why the module is compiled into the crate and not behind
/// `#[cfg(test)]`. Nothing outside a test calls any of it.
pub mod testing {
    use super::{BoxFuture, Fetch, FetchError, Request, Response, SharedFetch};
    use bytes::Bytes;
    use futures_util::stream::{self, Stream};
    use std::future::Future;
    use std::sync::Arc;

    /// A [`Fetch`] out of a closure that answers each request.
    pub fn fetch_fn<F, Fut>(f: F) -> SharedFetch
    where
        F: Fn(Request) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<Response, FetchError>> + Send + 'static,
    {
        Arc::new(f)
    }

    /// What makes [`fetch_fn`] work: a closure from a request to a response's future is a
    /// [`Fetch`].
    impl<F, Fut> Fetch for F
    where
        F: Fn(Request) -> Fut + Send + Sync,
        Fut: Future<Output = Result<Response, FetchError>> + Send + 'static,
    {
        fn fetch(&self, request: Request) -> BoxFuture<'_, Result<Response, FetchError>> {
            Box::pin(self(request))
        }
    }

    /// Looking at what was sent.
    impl Request {
        /// The value of a header (its name in any case): the first one, where there are several.
        pub fn header_value(&self, name: &str) -> Option<&str> {
            self.headers.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
        }

        /// The body as text (empty where there is none).
        pub fn body_text(&self) -> String {
            String::from_utf8_lossy(self.body.as_deref().unwrap_or_default()).into_owned()
        }
    }

    /// Responses made by hand. None has a header until [`Response::with_header`] adds one.
    impl Response {
        /// A response whose body is `body`, in one piece.
        pub fn text(status: u16, body: impl Into<String>) -> Self {
            Self::bytes(status, body.into().into_bytes())
        }

        /// A response whose body is these bytes, in one piece.
        pub fn bytes(status: u16, body: impl Into<Bytes>) -> Self {
            Self::chunks(status, [body.into()])
        }

        /// A JSON response, with its Content-Type.
        pub fn json(status: u16, value: &serde_json::Value) -> Self {
            Self::text(status, value.to_string()).with_header("content-type", "application/json")
        }

        /// A response whose body arrives in these pieces.
        pub fn chunks<I, B>(status: u16, pieces: I) -> Self
        where
            I: IntoIterator<Item = B>,
            B: Into<Bytes>,
        {
            let pieces: Vec<Result<Bytes, FetchError>> = pieces.into_iter().map(|piece| Ok(piece.into())).collect();
            Self { status, headers: Vec::new(), body: Box::pin(stream::iter(pieces)) }
        }

        /// A response whose body is this stream (pieces, a break-off, a stall).
        pub fn stream(status: u16, body: impl Stream<Item = Result<Bytes, FetchError>> + Send + 'static) -> Self {
            Self { status, headers: Vec::new(), body: Box::pin(body) }
        }

        /// The response with one more header (its name is put in lower case).
        pub fn with_header(mut self, name: &str, value: impl Into<String>) -> Self {
            self.headers.push((name.to_ascii_lowercase(), value.into()));
            self
        }
    }
}

#[cfg(test)]
mod tests {
    use super::testing::fetch_fn;
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[tokio::test]
    async fn a_closure_is_a_fetch() {
        let fetch = fetch_fn(|request: Request| async move {
            assert_eq!(request.header_value("accept"), Some("text/plain"));
            Ok(Response::text(201, format!("{} {}", request.method.as_str(), request.url)).with_header("X-Seen", "yes"))
        });
        let response = fetch.fetch(Request::get("http://example.test/a").header("Accept", "text/plain")).await.unwrap();
        assert!(response.ok());
        assert_eq!(response.header("x-seen"), Some("yes"));
        assert_eq!(response.into_text().await.unwrap(), "GET http://example.test/a");
    }

    #[tokio::test]
    async fn bodies_come_in_pieces_and_as_json() {
        let response = Response::chunks(200, ["{\"a\":", "1}"]);
        let value: serde_json::Value = response.into_json().await.unwrap();
        assert_eq!(value["a"], 1);
        assert!(matches!(Response::text(200, "nope").into_json::<serde_json::Value>().await, Err(FetchError::Decode(_))));
        assert!(!Response::text(404, "").ok());
    }

    #[tokio::test]
    async fn system_fetch_talks_to_a_real_server() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut seen = Vec::new();
            let mut buffer = [0u8; 1024];
            while !String::from_utf8_lossy(&seen).ends_with("ping") {
                let n = socket.read(&mut buffer).await.unwrap();
                seen.extend_from_slice(&buffer[..n]);
            }
            socket
                .write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nX-Reply: 1\r\nContent-Length: 4\r\nConnection: close\r\n\r\npong",
                )
                .await
                .unwrap();
            String::from_utf8_lossy(&seen).into_owned()
        });
        // Not through a proxy the machine may have: this is the loopback
        let fetch = SystemFetch::new("OpenChat-test/1.0").unwrap();
        let request = Request::post(format!("http://127.0.0.1:{port}/echo")).header("X-Ask", "1").body("ping");
        let response = fetch.fetch(request).await.unwrap();
        assert_eq!(response.status, 200);
        assert_eq!(response.header("X-Reply"), Some("1"));
        assert_eq!(response.into_text().await.unwrap(), "pong");
        let seen = server.await.unwrap().to_lowercase();
        assert!(seen.starts_with("post /echo http/1.1"), "{seen}");
        assert!(seen.contains("user-agent: openchat-test/1.0"), "{seen}");
        assert!(seen.contains("x-ask: 1"), "{seen}");
        assert!(!seen.contains("cookie:"), "{seen}");
    }

    #[tokio::test]
    async fn nothing_listening_is_a_network_error() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let fetch = SystemFetch::new("OpenChat-test/1.0").unwrap();
        let err = fetch.fetch(Request::get(format!("http://127.0.0.1:{port}/"))).await.unwrap_err();
        assert!(matches!(err, FetchError::Network(_)), "{err:?}");
    }
}
