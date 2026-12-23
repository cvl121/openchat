//! The page's `config`: which provider and model a request is for, the key, the endpoint and the
//! sampling parameters.
//!
//! The page sends it as loosely typed JSON with every request (`src/renderer/js/config.js` puts it
//! together from the settings). [`Config`] reads it without copying it and without a schema: any
//! field may be missing, and a field of the wrong type counts as missing. Every module of the
//! crate reads the config through it, so the fields have one reading each.
//!
//! The fields, as the crate uses them:
//!
//! | field           | what it is                                                             |
//! |-----------------|------------------------------------------------------------------------|
//! | `provider`      | a provider id of `src/shared/providers.js`                             |
//! | `model`         | the model id, as the provider spells it                                |
//! | `apiKey`        | the user's key for the provider                                        |
//! | `baseURL`       | an endpoint the user set in place of the provider's own; "" for none   |
//! | `params`        | sampling and length parameters (`max_tokens`, `temperature`, …), and   |
//! |                 | `stream_response`, `reasoning_effort`, `stop_sequences`, `seed`        |
//! | `requestImages` | the reply may hold images (OpenRouter and Gemini image models)         |
//! | `image`         | NovelAI's picture settings (see `request/novelai.rs`)                  |

use crate::js_compat::{display, str_of};
use openchat_core::js_compat::present;
use openchat_core::shared::{Provider, provider};
use serde_json::Value;
use std::borrow::Cow;

/// A view of the page's `config` (see the module's documentation for its fields).
#[derive(Clone, Copy)]
pub(crate) struct Config<'a> {
    raw: &'a Value,
}

impl<'a> Config<'a> {
    /// Reads `raw` as a config. Nothing is checked here: a config that is no object simply has
    /// no fields.
    pub fn new(raw: &'a Value) -> Self {
        Self { raw }
    }

    /// The field `key` as the page sent it, or `None` where it sent none.
    pub fn get(&self, key: &str) -> Option<&'a Value> {
        self.raw.get(key)
    }

    /// The provider id, or "" where there is none or it is no text.
    pub fn provider(&self) -> &'a str {
        str_of(self.get("provider"))
    }

    /// The provider's row in the table of `src/shared/providers.js`, or `None` for an id the
    /// table does not have.
    pub fn provider_row(&self) -> Option<&'static Provider> {
        provider(self.provider())
    }

    /// The provider's name for a message: its label, or the id where the table has none.
    pub fn label(&self) -> String {
        self.provider_row().map_or_else(|| display(self.get("provider")), |row| row.label.clone())
    }

    /// Whether the provider draws pictures and answers no chat (NovelAI).
    pub fn image_only(&self) -> bool {
        self.provider_row().is_some_and(|row| row.image_only)
    }

    /// The model id as text ("" where there is none), for the rules that read it.
    pub fn model(&self) -> Cow<'a, str> {
        match present(self.get("model")) {
            None => Cow::Borrowed(""),
            Some(Value::String(id)) => Cow::Borrowed(id),
            other => Cow::Owned(display(other)),
        }
    }

    /// `config.params.<key>`: one sampling or length parameter, or `None` where the page sent
    /// none.
    pub fn param(&self, key: &str) -> Option<&'a Value> {
        self.get("params")?.get(key)
    }

    /// The API key as it goes into a header. A config without one gives the text "undefined":
    /// the request is made all the same and the provider rejects it, which is the error the
    /// user is then shown.
    pub fn api_key(&self) -> String {
        display(self.get("apiKey"))
    }

    /// The endpoint the user set, or the provider's own, without a trailing slash.
    pub fn base_url(&self) -> String {
        let custom = str_of(self.get("baseURL"));
        let base = if custom.is_empty() { self.provider_row().map_or("", |row| row.base_url.as_str()) } else { custom };
        base.trim_end_matches('/').to_owned()
    }
}
