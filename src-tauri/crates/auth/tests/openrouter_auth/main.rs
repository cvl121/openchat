//! The OpenRouter browser sign-in, end to end, through the crate's public API.
//!
//! Nothing here leaves the machine or opens a browser. The "browser" is a few lines that send
//! a request to the sign-in's loopback server, the way a redirect from OpenRouter would, and
//! OpenRouter's side of the code exchange is a `Fetch` stand-in that records what it was sent.
//! Both are in `support`.
//!
//! The tests, by subject:
//! - `sign_in`: one sign-in from the opened address to the key, and the ways it ends without
//!   one (declined, cancelled, timed out, no browser).
//! - `callback`: which requests the loopback server accepts, and what the others get.
//! - `exchange`: the request that turns the code into a key, and what its failures say.
//!
//! What is private to the crate (the PKCE pair, the request parser, the result page, the
//! comparison of the state value) is tested beside its code, in `src/`.

mod callback;
mod exchange;
mod sign_in;
mod support;
