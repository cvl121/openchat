//! The tests of `openchat-llm`, through its public API and against a stand-in for the
//! providers: a `Fetch` that is a closure (`support.rs`), so nothing here opens a socket, and
//! a paused clock where a test is about a time limit, so none waits.
//!
//! One file per subject, named after the module of `src/` it tests:
//!
//! - `requests.rs`, `novelai.rs`: what a provider is sent.
//! - `replies.rs`, `sse.rs`: what comes back, and how it is read.
//! - `stops_and_time_limits.rs`, `retries.rs`, `errors.rs`: how a request ends when it does
//!   not end well.
//! - `rules.rs`: what a model takes, read off its id.
//! - `catalog.rs`, `fallback_models.rs`: model lists.
//! - `pricing.rs`, `reference_prices.rs`: prices.
//! - `credits.rs`, `connection_test.rs`: the balance, and the connection test.
//! - `provider_table.rs`: what the crate relies on in `src/shared/providers.js`.

mod catalog;
mod connection_test;
mod credits;
mod errors;
mod fallback_models;
mod novelai;
mod pricing;
mod provider_table;
mod reference_prices;
mod replies;
mod requests;
mod retries;
mod rules;
mod sse;
mod stops_and_time_limits;
mod support;
