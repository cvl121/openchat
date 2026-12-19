//! The tests of tests/llm.test.js, against a stand-in for the providers: a
//! `Fetch` that answers the way the JavaScript tests' local HTTP server did
//! (OpenAI/OpenRouter SSE, Anthropic, Gemini, NovelAI), so nothing here opens
//! a socket. Plus what the JavaScript could not test without waiting for
//! real minutes: the stall guard and the caller's stop.

mod catalog;
mod novelai;
mod pricing;
mod requests;
mod retries;
mod streaming;
mod support;
