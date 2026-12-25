//! One sign-in from start to end: the address it opens, the key it resolves to, and the ways
//! it ends without one.

use crate::support::{assert_gone, body_of, get, key_stub, message, param, start, start_with};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use openchat_auth::{OpenRouterAuth, SIGN_IN_TIMEOUT};
use openchat_core::http::Method;
use openchat_core::shared::provider;
use openchat_core::{APP_NAME, Error, t};
use sha2::{Digest, Sha256};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use url::Url;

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
async fn sign_in_fails_when_the_user_declines_in_the_browser() {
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
async fn concurrent_sign_ins_leave_at_most_one_active_and_cancel_stops_it() {
    let auth = Arc::new(OpenRouterAuth::new());
    let (_, fetch1) = key_stub();
    let (_, fetch2) = key_stub();
    let a1 = auth.clone();
    let a2 = auth.clone();
    let t1 = tokio::spawn(async move { a1.sign_in(|_| async { Ok(()) }, fetch1, Duration::from_secs(5)).await });
    let t2 = tokio::spawn(async move { a2.sign_in(|_| async { Ok(()) }, fetch2, Duration::from_secs(5)).await });
    tokio::time::sleep(Duration::from_millis(40)).await;
    auth.cancel_sign_in();
    let (r1, r2) = tokio::join!(t1, t2);
    assert_eq!(message(r1.unwrap()), t!("errors.signInCancelled"));
    assert_eq!(message(r2.unwrap()), t!("errors.signInCancelled"));
}

#[tokio::test]
async fn sign_in_fails_when_the_browser_cannot_be_opened_and_leaves_nothing_listening() {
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

/// The app keeps one `OpenRouterAuth` in the state its commands share, and a command's future
/// moves between the threads of the runtime.
#[test]
fn a_sign_in_can_be_awaited_on_any_thread() {
    fn shared<T: Send + Sync>() {}
    shared::<OpenRouterAuth>();
    fn sendable<T: Send>(_: T) {}
    let auth = OpenRouterAuth::new();
    sendable(auth.sign_in(|_url: String| async { Ok(()) }, key_stub().1, SIGN_IN_TIMEOUT));
}
