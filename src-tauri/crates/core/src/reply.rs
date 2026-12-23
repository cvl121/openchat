//! How a reply reaches whoever asked for it. A provider's API (openchat-llm)
//! and a command-line agent (openchat-agents) answer the same call, so what
//! they call back with is defined once, here.

use std::sync::Arc;

/// A callback that is given a piece of text. It may be called from any thread.
pub type TextCallback = Arc<dyn Fn(&str) + Send + Sync>;

/// A callback that is given a JSON value. It may be called from any thread.
pub type ValueCallback = Arc<dyn Fn(&serde_json::Value) + Send + Sync>;

/// What a reply calls back with while it is being produced. Every one is
/// optional. `on_chunk` set means "streamed, and somebody is watching";
/// unset means a one-shot request (a title, a summary) whose whole text is
/// only the returned value.
///
/// Whoever produces the reply calls the functions below (`chunk`, `reasoning`, …), which do
/// nothing where the callback is not set.
#[derive(Clone, Default)]
pub struct ReplyCallbacks {
    /// A piece of the reply's text, as it arrives.
    pub on_chunk: Option<TextCallback>,
    /// A piece of the model's reasoning, as it arrives.
    pub on_reasoning: Option<TextCallback>,
    /// An image the model made, as a data URL.
    pub on_image: Option<TextCallback>,
    /// Why the reply ended, in the provider's own word ("stop", "length", …).
    pub on_finish_reason: Option<TextCallback>,
    /// Token counts, in the shape the page shows them.
    pub on_usage: Option<ValueCallback>,
}

impl ReplyCallbacks {
    /// Hand on a piece of the reply's text.
    pub fn chunk(&self, text: &str) {
        if let Some(f) = &self.on_chunk {
            f(text);
        }
    }

    /// Hand on a piece of the model's reasoning.
    pub fn reasoning(&self, text: &str) {
        if let Some(f) = &self.on_reasoning {
            f(text);
        }
    }

    /// Hand on an image the model made, as a data URL.
    pub fn image(&self, data_url: &str) {
        if let Some(f) = &self.on_image {
            f(data_url);
        }
    }

    /// Hand on why the reply ended.
    pub fn finish_reason(&self, reason: &str) {
        if let Some(f) = &self.on_finish_reason {
            f(reason);
        }
    }

    /// Hand on the token counts.
    pub fn usage(&self, usage: &serde_json::Value) {
        if let Some(f) = &self.on_usage {
            f(usage);
        }
    }
}
