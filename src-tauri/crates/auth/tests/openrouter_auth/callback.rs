//! The loopback server: which requests it accepts as the callback, and what every other one
//! gets.

use crate::support::{body_of, exchange_bytes, exchange_stub, get, get_as, key_stub, message, start, target};
use openchat_auth::OpenRouterAuth;
use openchat_core::http::testing::fetch_fn;
use openchat_core::http::{FetchError, Request, Response};
use openchat_core::{APP_NAME, t};
use serde_json::json;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::oneshot;

#[tokio::test]
async fn a_code_without_this_sign_ins_state_is_refused_and_the_sign_in_keeps_waiting() {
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
async fn other_paths_methods_and_host_names_get_a_404_and_change_nothing() {
    let auth = Arc::new(OpenRouterAuth::new());
    let (calls, fetch) = key_stub();
    let started = start(&auth, fetch).await;
    let callback = started.callback();
    let with_code = started.callback_with("x", Some(&started.state()));

    assert_eq!(get(&callback.join("/").unwrap()).await.unwrap().status, 404);
    assert_eq!(get(&callback.join("/callback/extra").unwrap()).await.unwrap().status, 404);
    // A request that reached this port under another DNS name (rebinding)
    assert_eq!(get_as(&with_code, &format!("attacker.example:{}", callback.port().unwrap())).await.unwrap().status, 404);
    // Another method, also with the right code and state. HEAD gets the headers alone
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
async fn a_request_without_a_code_during_the_exchange_does_not_end_the_sign_in() {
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
    // Wait until the server is in the exchange
    in_exchange.await.unwrap();
    let stray = get(&started.callback()).await.unwrap(); // no code
    assert_eq!(stray.status, 400);
    release_exchange.send(()).unwrap();
    assert_eq!(started.result().await.unwrap(), "sk-or-late");
    assert_eq!(first_request.await.unwrap().unwrap().status, 200);
}

#[tokio::test]
async fn the_ipv6_loopback_answers_too_where_there_is_one() {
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
async fn the_callback_is_read_the_way_a_browser_writes_it() {
    let auth = Arc::new(OpenRouterAuth::new());
    let (calls, fetch) = exchange_stub(200, json!({ "key": "  sk-or-v1-padded\n" }));
    let started = start(&auth, fetch).await;
    let port = started.callback().port().unwrap();
    let ask = |request: String| exchange_bytes(("127.0.0.1", port), request);

    // What is not a request at all
    assert_eq!(ask("nonsense\r\n\r\n".into()).await.unwrap().status, 400);
    // Duplicate Host headers and non-origin-form targets are 400
    let host = format!("localhost:{port}");
    assert_eq!(ask(format!("GET /callback?code=x HTTP/1.1\r\nHost: {host}\r\nHost: evil\r\n\r\n")).await.unwrap().status, 400);
    assert_eq!(ask(format!("GET //evil.test/callback?code=x HTTP/1.1\r\nHost: {host}\r\n\r\n")).await.unwrap().status, 400);
    assert_eq!(ask(format!("GET http://localhost:{port}/callback?code=x HTTP/1.1\r\nHost: {host}\r\n\r\n")).await.unwrap().status, 400);
    // A path that only looks like the callback
    assert_eq!(ask(format!("GET /call%62ack?code=x HTTP/1.1\r\nHost: {host}\r\n\r\n")).await.unwrap().status, 404);
    // The callback without a Host header
    assert_eq!(ask("GET /callback HTTP/1.1\r\n\r\n".into()).await.unwrap().status, 404);
    // A code with characters a URL escapes arrives as it was issued, in a request that comes in pieces (mixed-case Host accepted)
    let state = started.state();
    let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let upper_host = format!("LOCALHOST:{port}");
    let request = format!("GET /x/../callback?state={state}&code=a%2Fb+c%3D HTTP/1.1\r\nhost: {upper_host}\r\n\r\n");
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
