//! The little of HTTP/1 the callback server speaks: reading one request's head, and writing one
//! HTML answer.
//!
//! The server takes one kind of request, a browser's `GET` of a short address, and answers every
//! connection once and closes it. That is small enough to read and write by hand, which keeps an
//! HTTP server library out of the app, and it is all this module does: no request body is read,
//! no connection is kept open for a second request. Which request gets which answer is decided
//! one level up, in `callback_server`.

use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

/// How long a connection has to send its whole request head. One that has not by then is
/// dropped without an answer. A browser sends the head at once; it also opens connections it
/// then does not use, and this limit is what closes those while the sign-in is still waiting.
pub(super) const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);

/// The most bytes of request line and headers that are read. A connection that sends more
/// without ending its head is dropped without an answer. The callback is a short address with
/// a browser's usual headers, a few hundred bytes; 16 KiB leaves room for every browser and
/// bounds what a connection can make this process hold. The length is checked after each read,
/// so up to one read (2048 bytes) more than this can be held for a moment.
const MAX_REQUEST_BYTES: usize = 16 * 1024;

/// What a request to the loopback server said, as far as this server reads it.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct RequestHead {
    /// The method, as sent (`GET`).
    pub(super) method: String,
    /// The request target, as sent (`/callback?code=…`).
    pub(super) target: String,
    /// The Host header ("" where there is none).
    pub(super) host: String,
}

/// Read a request up to the blank line that ends its headers. `None` where
/// the connection ended, broke or sent too much before that.
pub(super) async fn read_head(stream: &mut TcpStream) -> Option<Vec<u8>> {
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

/// The request line and the Host header of a head that [`read_head`] returned. `None` where the
/// first line is not `METHOD target HTTP/1.x`, with single spaces and nothing after it: what
/// sent that is not a browser.
pub(super) fn parse_head(head: &[u8]) -> Option<RequestHead> {
    let text = String::from_utf8_lossy(head);
    let mut lines = text.split("\r\n");
    let mut parts = lines.next()?.split(' ');
    let (method, target, version) = (parts.next()?, parts.next()?, parts.next()?);
    if method.is_empty() || target.is_empty() || !version.starts_with("HTTP/1.") || parts.next().is_some() {
        return None;
    }
    // RFC 9112 §3.2: more than one Host header is a malformed request
    let mut hosts = lines
        .filter_map(|line| line.split_once(':'))
        .filter(|(name, _)| name.eq_ignore_ascii_case("host"))
        .map(|(_, value)| value.trim_matches([' ', '\t']).to_owned());
    let host = hosts.next().unwrap_or_default();
    if hosts.next().is_some() {
        return None;
    }
    Some(RequestHead { method: method.to_owned(), target: target.to_owned(), host })
}

/// Answer the connection with the page `html` and close it. `status` is 200, 400 or 404, the
/// three this server uses. `head_only` leaves the page out, for the answer to a `HEAD` request.
///
/// The headers are the same for every answer, and each is there for the address the browser
/// has just loaded, which holds the authorization code:
/// - `Cache-Control: no-store`: the browser keeps no copy of the answer.
/// - `Referrer-Policy: no-referrer`: the address is not passed on to wherever the tab goes next.
/// - `Content-Security-Policy: default-src 'none'; style-src 'unsafe-inline'`: the page can load
///   and run nothing; its own style sheet is all it has.
/// - `X-Content-Type-Options: nosniff`: the answer is HTML and is not to be taken for anything
///   else.
/// - `Connection: close`: one request per connection.
pub(super) async fn respond(stream: &mut TcpStream, status: u16, html: &str, head_only: bool) {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_is_read_for_its_method_target_and_unique_host() {
        let head = parse_head(b"GET /callback?code=a%20b HTTP/1.1\r\nUser-Agent: x\r\nhOsT:  localhost:1234 ").unwrap();
        assert_eq!(head, RequestHead { method: "GET".into(), target: "/callback?code=a%20b".into(), host: "localhost:1234".into() });
        assert_eq!(parse_head(b"POST / HTTP/1.0").unwrap().host, "");
        for bad in [
            &b""[..],
            b"GET",
            b"GET /",
            b"GET / HTTP/2",
            b"GET / x HTTP/1.1",
            b" / HTTP/1.1",
            b"GET  HTTP/1.1",
            b"GET /callback HTTP/1.1\r\nHost: localhost:1\r\nHost: other:1",
        ] {
            assert_eq!(parse_head(bad), None, "{:?}", String::from_utf8_lossy(bad));
        }
    }
}
