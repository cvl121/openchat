//! The connection test: one small request that shows whether the key, the endpoint and the
//! model of a configuration work together.

use crate::Llm;
use crate::config::Config;
use crate::error::LlmError;
use crate::js_compat::display;
use openchat_core::text::truncate_chars;
use openchat_core::{CancellationToken, ReplyCallbacks, t};
use serde::Serialize;
use serde_json::{Value, json};
use std::time::Duration;

/// How long the test may take before it counts as failed.
const CONNECTION_TEST_TIMEOUT: Duration = Duration::from_secs(30);
/// How much of the model's answer the test reports, in characters.
const SAMPLE_CHARS: usize = 80;

/// What `test_connection` answers: `{ok, latencyMs, sample}`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionTest {
    /// Always `true`: a test that fails is an error, not a `ConnectionTest`.
    pub ok: bool,
    /// How long the test took, in milliseconds.
    pub latency_ms: u64,
    /// The start of what the model answered, for the user to see that it did; for NovelAI,
    /// the account's balance ("13267 Anlas").
    pub sample: String,
}

impl Llm {
    /// Send a tiny request to verify the API key / connection: one user message that asks for
    /// the word "ok", in one piece, with the user's own model and parameters.
    ///
    /// NovelAI is asked for the account's balance in place of a picture, which would cost
    /// Anlas; no key at all fails there as a rejected key.
    ///
    /// Fails as the request fails (see [`Llm::send_message`]), and with a `TimedOut` error
    /// after 30 seconds.
    pub async fn test_connection(&self, config: &Value) -> Result<ConnectionTest, LlmError> {
        let started = std::time::Instant::now();
        let latency_ms = || u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        if Config::new(config).provider() == "novelai" {
            // A real generation would spend Anlas; the account endpoint proves the key
            let credits = self.get_credits(config).await?;
            if credits.is_null() {
                let label = Config::new(config).label();
                return Err(LlmError::new(t!("errors.keyRejected", label = label, status = 401))
                    .with_status(401)
                    .with_retryable(Some(false)));
            }
            return Ok(ConnectionTest {
                ok: true,
                latency_ms: latency_ms(),
                sample: format!("{} Anlas", display(credits.get("remaining"))),
            });
        }
        let messages = [json!({ "role": "user", "content": "Say \"ok\" and nothing else." })];
        let mut test_config = config.as_object().cloned().unwrap_or_default();
        let mut params = config.get("params").and_then(Value::as_object).cloned().unwrap_or_default();
        // Room for a reasoning model to think before its two-letter answer: with
        // a tighter cap the whole budget goes to thinking and the sample is empty
        params.insert("max_tokens".to_owned(), json!(512));
        params.insert("stream_response".to_owned(), json!(false));
        params.insert("stop_sequences".to_owned(), json!([]));
        params.insert("seed".to_owned(), json!(-1));
        test_config.insert("params".to_owned(), Value::Object(params));
        let test_config = Value::Object(test_config);
        let (callbacks, never_stopped) = (ReplyCallbacks::default(), CancellationToken::new());
        let sending = self.send_message(&messages, &test_config, &callbacks, &never_stopped);
        let text = tokio::time::timeout(CONNECTION_TEST_TIMEOUT, sending).await.unwrap_or_else(|_| Err(LlmError::timed_out()))?;
        Ok(ConnectionTest { ok: true, latency_ms: latency_ms(), sample: truncate_chars(&text, SAMPLE_CHARS).to_owned() })
    }
}
