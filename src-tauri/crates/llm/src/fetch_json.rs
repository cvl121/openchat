//! A GET that answers with JSON, under a hard time limit: what asking for a model list
//! (`catalog.rs`) and asking for a balance (`credits.rs`) share.

use crate::Llm;
use crate::error::LlmError;
use crate::send::{MAX_JSON_RESPONSE_BYTES, decode_body, read_body_capped, read_error_body};
use openchat_core::http::Request;
use openchat_core::js_compat::parse_json;
use serde_json::Value;
use std::time::Duration;

/// How long a model list or a balance may take, from the request to the end of the body.
const LOOKUP_TIMEOUT: Duration = Duration::from_secs(15);

impl Llm {
    /// GET a JSON document with a hard timeout: catalog and balance lookups have no streaming
    /// to reset an idle clock, so a hung socket would otherwise pin the model picker forever.
    ///
    /// The errors: a non-2xx status is a provider error carrying the status and what the body
    /// said, with `error_for(status)` as its message (`HTTP <status>` where there is none); a
    /// body that is no JSON is `Malformed`; running out of time is `TimedOut`; a failure of the
    /// transport is `Network`.
    pub(crate) async fn fetch_json(
        &self,
        url: String,
        headers: Vec<(&str, String)>,
        error_for: Option<&(dyn Fn(u16) -> String + Send + Sync)>,
    ) -> Result<Value, LlmError> {
        let work = async {
            let mut request = Request::get(url);
            for (name, value) in headers {
                request = request.header(name, value);
            }
            let response = self.fetch.fetch(request).await?;
            if !response.ok() {
                let status = response.status;
                // The body says why (Gemini reports a bad key as a plain 400)
                let body = read_error_body(response).await;
                let message = error_for.map_or_else(|| format!("HTTP {status}"), |error_for| error_for(status));
                return Err(LlmError::new(message).with_status(status).with_body(body));
            }
            let bytes = read_body_capped(response, MAX_JSON_RESPONSE_BYTES).await?;
            parse_json(&decode_body(&bytes)).map_err(|err| LlmError::malformed(err.to_string()))
        };
        tokio::time::timeout(LOOKUP_TIMEOUT, work).await.unwrap_or_else(|_| Err(LlmError::timed_out()))
    }
}
