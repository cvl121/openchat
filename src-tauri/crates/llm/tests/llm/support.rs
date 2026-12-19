//! The stand-in provider and the small helpers the tests share.

use bytes::Bytes;
use openchat_core::http::{FetchError, Request, Response, fetch_fn};
use openchat_core::reply::TextCallback;
use openchat_core::{CancellationToken, ReplyCallbacks};
use openchat_llm::{Llm, LlmError};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

pub const BASE: &str = "http://mock.test";
pub const PNG: [u8; 16] = [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 0x0d, 0x49, 0x48, 0x44, 0x52];

/// One request the stand-in received.
#[derive(Clone)]
pub struct Seen {
    pub request: Request,
    /// Its body as JSON (`{}` where it had none).
    pub body: Value,
    /// 1 for the first request, 2 for the second…
    pub number: usize,
}

impl Seen {
    pub fn url(&self) -> &str {
        &self.request.url
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.request.header_value(name)
    }
}

/// An `Llm` whose every request is answered by a closure, with a record of
/// what was asked.
pub struct Server {
    pub llm: Arc<Llm>,
    seen: Arc<Mutex<Vec<Seen>>>,
}

impl Server {
    pub fn new(handler: impl Fn(&Seen) -> Result<Response, FetchError> + Send + Sync + 'static) -> Self {
        let seen: Arc<Mutex<Vec<Seen>>> = Arc::default();
        let record = seen.clone();
        let fetch = fetch_fn(move |request: Request| {
            let body = serde_json::from_slice(request.body.as_deref().unwrap_or(b"{}")).unwrap_or_else(|_| json!({}));
            let mut all = record.lock().unwrap();
            let one = Seen { request, body, number: all.len() + 1 };
            let answer = handler(&one);
            all.push(one);
            async move { answer }
        });
        Self { llm: Arc::new(Llm::new(fetch)), seen }
    }

    /// The stand-in for an `http.createServer` that answers everything alike.
    pub fn answering(handler: impl Fn(&Seen) -> Response + Send + Sync + 'static) -> Self {
        Self::new(move |seen| Ok(handler(seen)))
    }

    pub fn last(&self) -> Seen {
        self.seen.lock().unwrap().last().cloned().expect("a request was made")
    }

    pub fn all(&self) -> Vec<Seen> {
        self.seen.lock().unwrap().clone()
    }

    pub fn requests(&self) -> usize {
        self.seen.lock().unwrap().len()
    }

    pub fn forget(&self) {
        self.seen.lock().unwrap().clear();
    }

    /// `sendMessage(messages, config, null)`.
    pub async fn send(&self, messages: Value, config: Value) -> Result<String, LlmError> {
        self.send_to(messages, config, &ReplyCallbacks::default()).await
    }

    pub async fn send_to(&self, messages: Value, config: Value, callbacks: &ReplyCallbacks) -> Result<String, LlmError> {
        self.llm.send_message(messages.as_array().expect("a list of messages"), &config, callbacks, &CancellationToken::new()).await
    }

    /// Send `messages` non-streaming and return the request body the provider received.
    pub async fn sent_body(&self, messages: &Value, overrides: Value, params: Value) -> Value {
        let mut all = json!({ "stream_response": false });
        merge(&mut all, params);
        self.send(messages.clone(), with_params(config(overrides), all)).await.expect("the request goes through");
        self.last().body
    }
}

fn merge(target: &mut Value, extra: Value) {
    let Value::Object(extra) = extra else { panic!("an object of overrides") };
    for (key, value) in extra {
        target[key] = value;
    }
}

/// The config the JavaScript tests start from, with `overrides` on top.
pub fn config(overrides: Value) -> Value {
    let mut config = json!({
        "provider": "openrouter",
        "apiKey": "test-key",
        "baseURL": BASE,
        "model": "test-model",
        "params": {
            "max_tokens": 128,
            "temperature": 0.7,
            "top_p": 1,
            "top_k": 0,
            "frequency_penalty": 0,
            "presence_penalty": 0,
            "repetition_penalty": 1,
            "min_p": 0,
            "top_a": 0,
            "stop_sequences": [],
            "seed": -1,
            "stream_response": true,
        },
    });
    merge(&mut config, overrides);
    config
}

/// `config.params.x = …`.
pub fn with_params(mut config: Value, params: Value) -> Value {
    merge(&mut config["params"], params);
    config
}

pub fn user(text: &str) -> Value {
    json!([{ "role": "user", "content": text }])
}

/// The pieces of an event stream: one `data:` event per payload, then "[DONE]".
pub fn sse(payloads: &[Value]) -> Vec<String> {
    let mut pieces: Vec<String> = payloads.iter().map(|payload| format!("data: {payload}\n\n")).collect();
    pieces.push("data: [DONE]\n\n".to_owned());
    pieces
}

pub fn event_stream(payloads: &[Value]) -> Response {
    Response::chunks(200, sse(payloads)).with_header("content-type", "text/event-stream")
}

/// A streamed piece of reply text, in the OpenAI wire format.
pub fn delta(text: &str) -> Value {
    json!({ "choices": [{ "delta": { "content": text } }] })
}

/// A body cut into pieces the size a socket delivers.
pub fn pieces(body: &str, size: usize) -> Vec<Bytes> {
    body.as_bytes().chunks(size).map(Bytes::copy_from_slice).collect()
}

/// What the callbacks of one reply were called with.
#[derive(Default, Clone)]
pub struct Heard {
    chunks: Arc<Mutex<Vec<String>>>,
    reasoning: Arc<Mutex<Vec<String>>>,
    images: Arc<Mutex<Vec<String>>>,
    finish: Arc<Mutex<Vec<String>>>,
    usage: Arc<Mutex<Vec<Value>>>,
}

impl Heard {
    pub fn callbacks(&self) -> ReplyCallbacks {
        let text = |into: &Arc<Mutex<Vec<String>>>| -> Option<TextCallback> {
            let into = into.clone();
            Some(Arc::new(move |text: &str| into.lock().unwrap().push(text.to_owned())))
        };
        let usage = self.usage.clone();
        ReplyCallbacks {
            on_chunk: text(&self.chunks),
            on_reasoning: text(&self.reasoning),
            on_image: text(&self.images),
            on_finish_reason: text(&self.finish),
            on_usage: Some(Arc::new(move |reported: &Value| usage.lock().unwrap().push(reported.clone()))),
        }
    }

    pub fn chunks(&self) -> Vec<String> {
        self.chunks.lock().unwrap().clone()
    }

    pub fn reasoning(&self) -> Vec<String> {
        self.reasoning.lock().unwrap().clone()
    }

    pub fn images(&self) -> Vec<String> {
        self.images.lock().unwrap().clone()
    }

    /// The finish reason, if one was reported (it is reported once at most).
    pub fn finish(&self) -> Option<String> {
        let all = self.finish.lock().unwrap();
        assert!(all.len() <= 1, "the finish reason was reported {} times", all.len());
        all.first().cloned()
    }

    pub fn usage(&self) -> Option<Value> {
        let all = self.usage.lock().unwrap();
        assert!(all.len() <= 1, "usage was reported {} times", all.len());
        all.first().cloned()
    }
}

/// The stand-in every provider is behind: `startMockServer` of the JavaScript tests.
pub fn start_mock_server() -> Server {
    Server::answering(|seen| {
        let json = &seen.body;
        let url = seen.url();
        if url.ends_with("/chat/completions") {
            if json["model"] == "error-model" {
                return Response::json(401, &json!({ "error": { "message": "Invalid API key" } }));
            }
            if json["stream"] != true {
                return Response::json(
                    200,
                    &json!({ "choices": [{ "message": { "content": "Hello complete" } }], "usage": { "prompt_tokens": 12, "completion_tokens": 4 } }),
                );
            }
            if json["model"] == "image-model" {
                // OpenRouter image-capable models: image arrives on the delta
                let delta = json!({ "content": "", "images": [{ "image_url": { "url": "data:image/png;base64,AAAA" } }] });
                return event_stream(&[json!({ "choices": [{ "delta": delta, "finish_reason": "stop" }] })]);
            }
            if json["model"] == "reasoning-model" {
                // GLM/R1-style: thinking streams before any content; legacy
                // `reasoning` string and structured `reasoning_details` both occur
                return event_stream(&[
                    json!({ "choices": [{ "delta": { "reasoning": "hmm, " } }] }),
                    json!({ "choices": [{ "delta": { "reasoning_details": [{ "type": "reasoning.text", "text": "let me think" }] } }] }),
                    json!({ "choices": [{ "delta": { "content": "The answer." }, "finish_reason": "stop" }] }),
                ]);
            }
            // Usage accounting arrives on a trailing content-less chunk
            // (OpenRouter shape: exact cost + cached-token details)
            let usage =
                json!({ "prompt_tokens": 12, "completion_tokens": 4, "cost": 0.00042, "prompt_tokens_details": { "cached_tokens": 8 } });
            event_stream(&[delta("Hello"), delta(" from"), delta(" the"), delta(" tavern!"), json!({ "choices": [], "usage": usage })])
        } else if url.ends_with("/messages") {
            // Anthropic Messages API (non-streaming)
            Response::json(
                200,
                &json!({
                    "content": [{ "type": "text", "text": "Claude says hi" }],
                    "stop_reason": "end_turn",
                    "usage": { "input_tokens": 42, "output_tokens": 7, "cache_read_input_tokens": 100, "cache_creation_input_tokens": 10 },
                }),
            )
        } else if url.ends_with("/ai/generate-image") {
            // NovelAI: a zip of PNGs (deflated, with data descriptors), or a
            // JSON error in its {statusCode, message} shape
            if json["model"] == "bogus-model" {
                return Response::json(400, &json!({ "statusCode": 400, "message": "Validation error: model bogus-model doesn't exist" }));
            }
            let zip = openchat_core::zip::testing::make_zip(&[("image_0.png", &PNG)], true, true);
            Response::bytes(200, zip).with_header("content-type", "binary/octet-stream")
        } else if url.ends_with("/user/subscription") {
            if seen.header("authorization") != Some("Bearer test-key") {
                return Response::json(401, &json!({ "statusCode": 401, "message": "Unauthorized" }));
            }
            Response::json(
                200,
                &json!({ "tier": 3, "active": true, "trainingStepsLeft": { "fixedTrainingStepsLeft": 5509, "purchasedTrainingSteps": 7758 } }),
            )
        } else if url.contains(":generateContent") {
            // Gemini generateContent (non-streaming)
            Response::json(
                200,
                &json!({
                    "candidates": [{ "content": { "parts": [{ "text": "Gemini says hi" }] }, "finishReason": "STOP" }],
                    "usageMetadata": { "promptTokenCount": 30, "candidatesTokenCount": 5, "cachedContentTokenCount": 20 },
                }),
            )
        } else {
            Response::text(404, "")
        }
    })
}
