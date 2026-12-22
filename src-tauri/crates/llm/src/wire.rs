//! The formats in which a provider answers a chat request.

/// The three formats the chat providers answer in. Everything that is not Claude or Gemini
/// shares the OpenAI-compatible chat/completions one (OpenRouter, NanoGPT, OpenAI itself).
///
/// `extract.rs` reads a payload by its `Wire`: every function there has one arm per format, so
/// a format added here does not compile until each of them reads it. Requests are not built by
/// `Wire` but by provider id (`request::build_request`), because providers that share a format
/// still differ in their URL and headers. NovelAI has no `Wire`: it answers with an archive of
/// pictures, which `send.rs` reads before a format is asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Wire {
    /// Anthropic's Messages API.
    Claude,
    /// Google's `generateContent` and `streamGenerateContent`.
    Gemini,
    /// Chat Completions, as OpenAI defined it and the aggregators speak it.
    OpenAi,
}

impl Wire {
    /// The format `provider` answers in. Every id but "claude" and "gemini" is read as
    /// OpenAI-compatible, an id the provider table does not have included. No such id gets
    /// this far when a conversation is sent: `request::build_request` refuses an unknown
    /// provider before anything goes out.
    pub fn of(provider: &str) -> Self {
        match provider {
            "claude" => Wire::Claude,
            "gemini" => Wire::Gemini,
            _ => Wire::OpenAi,
        }
    }
}
