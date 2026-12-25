//! "Sign in with OpenRouter": the browser sign-in that gets the user an OpenRouter API key for
//! this app without creating one by hand and pasting it.
//!
//! # The only sign-in the app has, and the only one it may have
//!
//! This crate exists because OpenRouter offers this flow to apps: OAuth with PKCE
//! (<https://openrouter.ai/docs/use-cases/oauth-pkce>). No other provider gets a sign-in here.
//!
//! Accounts with Anthropic and OpenAI (a Claude or ChatGPT subscription) are used only through
//! their makers' own programs, which the user installs and signs in to themselves and which
//! `openchat-agents` starts. Their terms allow a subscription in their own programs, not in a
//! third party's. So this crate never gets a "Sign in with ChatGPT" or a Claude login, and
//! nothing here reads, stores or passes on a token that such a program keeps. For a provider
//! reached over its API, a key the user pastes is the only other way in.
//!
//! # The flow
//!
//! The browser does the signing in. This crate opens the authorization page, waits for the
//! browser to come back to a server on the loopback interface, and exchanges the code it brings
//! for a key. There is no client secret: PKCE takes its place. One call of
//! [`OpenRouterAuth::sign_in`] is one sign-in, in these steps:
//!
//! 1. **A sign-in in progress is cancelled.** There is at most one at a time: the user has one
//!    browser tab to come back from, and the app one place to put the key.
//! 2. **Two secrets are made** from the operating system's random numbers (`pkce`): the PKCE
//!    verifier with its challenge, and the state value.
//! 3. **A listener is bound to 127.0.0.1**, on a port the system picks, and a second one to
//!    `::1` on the same port where the machine has it (`localhost` is `::1` first on some
//!    systems). Nothing is ever bound to another interface: no other machine can connect.
//! 4. **The authorization address is built** (`authorization_url`) from the provider table and
//!    the values of steps 2 and 3. It is never taken from the page: the page is untrusted, and
//!    the address decides where the user types their password and where the code goes. It
//!    carries the challenge and the state, never the verifier.
//! 5. **The address is opened in the browser**, by the opener the caller hands in. The
//!    listeners answer from before that moment, because the browser can be back before the
//!    opener returns.
//! 6. **The user signs in or declines**, and OpenRouter sends the browser to the callback
//!    address. Every request to the loopback port is checked (`callback_server` has the table):
//!    the `Host` header against DNS rebinding, the state value against a code that did not
//!    come from the page this app opened, and only the first code that passes is taken.
//! 7. **The code is exchanged for the key** (`exchange`), in one request to OpenRouter through
//!    the caller's `Fetch`, with the verifier in its body. That is the only place the verifier
//!    goes: a code that leaked on its way through the browser is useless without it.
//! 8. **The browser tab gets its page** ("signed in" or "not completed", never the key), and
//!    `sign_in` resolves to the key or fails.
//!
//! Whichever way a sign-in ends, its listeners are closed when `sign_in` returns, and it ends
//! after its time limit ([`SIGN_IN_TIMEOUT`] in the app) at the latest: no port stays open
//! behind an abandoned sign-in.
//!
//! # The modules
//!
//! - `pkce`: random tokens, and the PKCE pair made of one.
//! - `authorization_url`: the address the browser is sent to.
//! - `callback_server`: what answers a connection to the loopback port, and which request it
//!   accepts. Its submodules: `http1` (reading one request head, writing one answer) and
//!   `pages` (the two pages a browser tab can end on).
//! - `exchange`: the request that turns the code into a key.
//! - this file: [`OpenRouterAuth`], which holds the sign-in in progress, and `sign_in`, which
//!   binds the listeners and runs the steps above.
//!
//! # What the caller hands in
//!
//! The crate knows nothing of Tauri. The two things a sign-in needs from the app are arguments
//! of [`OpenRouterAuth::sign_in`]: the function that opens an address in the user's browser,
//! and the [`Fetch`](openchat_core::http::Fetch) that makes the exchange's request (the app's
//! follows the system proxy). So the whole flow runs in the crate's tests, with a few lines
//! that play the browser and a stand-in for OpenRouter.
//!
//! # The messages a sign-in fails with
//!
//! They follow the rule of [`openchat_core::error`], and a new one should too:
//!
//! - What a user is expected to meet is translated (`errors.signIn…` in `src/shared/locales/`):
//!   cancelled, declined in the browser, timed out, refused by OpenRouter.
//! - The detail inside the translated "refused" message is not: it is OpenRouter's own reason
//!   where it gave one, else the English `HTTP <status>` or `no key in the response`.
//! - A fault of the system or of the app itself is plain English: no random numbers, an
//!   authorization address in the provider table that is not a URL, an exchange that ran out of
//!   time ([`openchat_core::error::TIMEOUT_MESSAGE`]).
//! - An error from outside is passed on with its own text: the system's, when a listener
//!   cannot be bound; the opener's, when the browser cannot be opened; the `Fetch`'s, when the
//!   exchange's request cannot be made.

mod authorization_url;
mod callback_server;
mod exchange;
mod pkce;

use authorization_url::authorization_url;
use callback_server::{Session, serve};
use futures_util::stream::{FuturesUnordered, StreamExt};
use openchat_core::http::SharedFetch;
use openchat_core::sync::lock;
use openchat_core::{CancellationToken, Error, Result, t};
use pkce::{PkcePair, pkce_pair, random_token};
use std::future::Future;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::net::{TcpListener, TcpStream};

/// How long a sign-in may take, from the call of [`OpenRouterAuth::sign_in`] to the key.
///
/// OpenRouter's authorization codes expire 10 minutes after issuance, so a
/// sign-in still open after that can no longer succeed.
pub const SIGN_IN_TIMEOUT: Duration = Duration::from_secs(10 * 60);

/// After the sign-in has settled, requests already on their way are still
/// answered, for this long at most.
///
/// A browser may have a second request to the callback under way when the first one settles
/// the sign-in (a reload, a connection opened ahead). It gets the "not completed" page and not
/// a connection that breaks off. The limit keeps a connection that never sends its request
/// from outliving the sign-in by more than a moment.
const LINGER: Duration = Duration::from_secs(5);

/// The sign-in in progress.
struct Active {
    /// Which sign-in this is: [`Forget`] clears the slot only of its own.
    id: u64,
    /// Cancelling it ends the sign-in's `sign_in` with "cancelled".
    cancel: CancellationToken,
}

/// OpenRouter's browser sign-in. One for the app: it holds the sign-in in
/// progress, of which there is at most one.
///
/// The crate's documentation describes the flow, and why this is the only sign-in the app has.
#[derive(Default)]
pub struct OpenRouterAuth {
    /// The sign-in in progress, if any. It is replaced in one assignment, so the lock is taken
    /// with [`lock`], which a panic elsewhere cannot make fail.
    active: Mutex<Option<Active>>,
    /// The id the next sign-in gets.
    next_id: AtomicU64,
}

/// Forgets a sign-in when it is over, however it ended (unless a newer one has taken its place).
struct Forget<'a> {
    auth: &'a OpenRouterAuth,
    id: u64,
}

impl Drop for Forget<'_> {
    fn drop(&mut self) {
        let mut active = lock(&self.auth.active);
        if active.as_ref().is_some_and(|active| active.id == self.id) {
            *active = None;
        }
    }
}

impl OpenRouterAuth {
    /// The app's sign-in, with none in progress.
    pub fn new() -> Self {
        Self::default()
    }

    /// Abandon the sign-in in progress, if any. Its `sign_in` fails with "cancelled".
    pub fn cancel_sign_in(&self) {
        if let Some(active) = lock(&self.active).as_ref() {
            active.cancel.cancel();
        }
    }

    /// Run one sign-in: open the authorization page with `open_external(url)`,
    /// wait for the browser to come back, and resolve to the new API key.
    /// Fails when the user declines, cancels, or lets it time out. Starting a
    /// second sign-in cancels the first.
    ///
    /// `open_external` is given the authorization address, which this crate has built, and
    /// opens it in the user's browser. When it fails, the sign-in fails with its error.
    ///
    /// `fetch` makes the one request this takes (the code for the key); it is
    /// the app's injected one, which follows the system proxy.
    ///
    /// `timeout` is how long the whole sign-in may take; when it has passed, the sign-in fails
    /// with `errors.signInTimeout` and its listeners are closed. The app always passes
    /// [`SIGN_IN_TIMEOUT`]. The limit is an argument, and not that constant used here, so that
    /// a test can let a sign-in run into it within milliseconds.
    ///
    /// The crate's documentation lists the messages a sign-in fails with.
    pub async fn sign_in<F, Fut>(&self, open_external: F, fetch: SharedFetch, timeout: Duration) -> Result<String>
    where
        F: FnOnce(String) -> Fut,
        Fut: Future<Output = Result<()>>,
    {
        let PkcePair { verifier, challenge } = pkce_pair()?;
        let state = random_token(16)?;
        let cancel = CancellationToken::new();
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        if let Some(previous) = lock(&self.active).replace(Active { id, cancel: cancel.clone() }) {
            previous.cancel.cancel();
        }
        let _forget = Forget { auth: self, id };
        let cancelled = || Error::new(t!("errors.signInCancelled"));

        // The servers are closed when this function is left, whichever way.
        // "localhost" resolves to ::1 first on many systems: if another local process already
        // holds that port on ::1, pick another ephemeral port rather than leaving ::1 bound by
        // someone else.
        let mut attempts = 0u8;
        let (v4, port, v6) = loop {
            let v4 = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
            let port = v4.local_addr()?.port();
            if cancel.is_cancelled() {
                return Err(cancelled());
            }
            match TcpListener::bind((Ipv6Addr::LOCALHOST, port)).await {
                Ok(v6) => break (v4, port, Some(v6)),
                Err(err) if err.kind() == std::io::ErrorKind::AddrInUse && attempts < 16 => {
                    attempts += 1;
                    drop(v4);
                }
                Err(err) if err.kind() == std::io::ErrorKind::AddrInUse => return Err(err.into()),
                // IPv6 loopback is disabled or unavailable on this system: IPv4 alone serves
                Err(_) => break (v4, port, None),
            }
        };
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

        let auth_url = authorization_url(port, &challenge, &state)?;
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
