//! What a model takes and refuses, read off its id.

use crate::request::Config;
use regex::Regex;
use serde_json::Value;
use std::sync::LazyLock;

// `[0-9]`, not `\d`: in the regex crate `\d` is every Unicode digit, in
// JavaScript only these ten.
pub(crate) fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).expect("a pattern that compiles")
}

// A dated snapshot's 8 digits are not a minor. The JavaScript ends this with
// a look-ahead; here the same characters are matched and left out of the groups.
static CLAUDE_VERSION: LazyLock<Regex> = LazyLock::new(|| regex(r"^claude-[a-z]+-([0-9]+)(?:[-.]([0-9]{1,2}))?(?:[-.@:]|$)"));
static CLAUDE_OPUS_4_5: LazyLock<Regex> = LazyLock::new(|| regex(r"^claude-opus-4-5(?:[-.@:]|$)"));
static LATEST_ALIAS: LazyLock<Regex> = LazyLock::new(|| regex(r"-latest(?:[:@]|$)"));
static OPENROUTER_ANTHROPIC: LazyLock<Regex> = LazyLock::new(|| regex(r"^~?anthropic/(.+)$"));
static VENDOR_AND_MODEL: LazyLock<Regex> = LazyLock::new(|| regex(r"^~?([^/]+)/(.+)$"));
static OPENAI_FAMILY: LazyLock<Regex> = LazyLock::new(|| regex(r"gpt|^o[0-9]"));
static OPENAI_NOT_CHAT: LazyLock<Regex> =
    LazyLock::new(|| regex(r"audio|realtime|transcribe|tts|image|embedding|moderation|instruct|codex|deep-research|-pro(?:-|$)"));

/// (major, minor) of a "claude-<family>-<major>[-<minor>]" id, or `None` for older naming.
fn claude_version(model: &str) -> Option<(u64, u64)> {
    let found = CLAUDE_VERSION.captures(model)?;
    // Digits only, so the one way this fails to parse is by being too long for a u64
    let number = |group: usize| found.get(group).map_or(0, |m| m.as_str().parse().unwrap_or(u64::MAX));
    Some((number(1), number(2)))
}

fn claude_at_least(model: &str, major: u64, minor: u64) -> bool {
    let id = model.to_lowercase();
    if id.contains("fable") || id.contains("mythos") {
        return true; // newer than every numbered rule below
    }
    claude_version(&id).is_some_and(|version| version >= (major, minor))
}

/// Claude 4.7 and later reject a non-default temperature, top_p or top_k with
/// a 400 on the API version this app speaks (2023-06-01), so those models get
/// none of the three. Covers opus/sonnet/haiku 4.7+, every 5.x id, and the
/// Fable and Mythos families; older ids ("claude-sonnet-4-6",
/// "claude-haiku-4-5-20251001", "claude-3-5-haiku-…") keep their samplers.
pub fn claude_rejects_sampling(model: &str) -> bool {
    claude_at_least(model, 4, 7)
}

/// Claude 4.6 and later answer a prefilled (trailing assistant) message with a 400.
pub fn claude_rejects_prefill(model: &str) -> bool {
    claude_at_least(model, 4, 6)
}

/// Models that take output_config.effort: Opus 4.5, and everything from 4.6 on.
pub fn claude_supports_effort(model: &str) -> bool {
    claude_at_least(model, 4, 6) || CLAUDE_OPUS_4_5.is_match(&model.to_lowercase())
}

/// The same rule for OpenRouter ids: "anthropic/claude-opus-4.8", "~anthropic/claude-sonnet-latest".
pub fn openrouter_claude_rejects_sampling(model: &str) -> bool {
    let id = model.to_lowercase();
    let Some(found) = OPENROUTER_ANTHROPIC.captures(&id) else { return false };
    LATEST_ALIAS.is_match(&found[1]) || claude_rejects_sampling(&found[1])
}

/// Whether the model continues a trailing assistant message in place (a
/// prefill), which is how "Continue" resumes a reply cut off at the token
/// limit. Claude 4.6 and later answer a prefill with a 400, and OpenAI's chat
/// models start a fresh reply instead of continuing; both get the partial
/// reply followed by a user turn asking for the rest.
///
/// `config` is the page's own: only its `provider` and `model` are read.
pub fn accepts_prefill(config: &Value) -> bool {
    let config = Config::new(config);
    let model = config.model().to_lowercase();
    match config.provider() {
        "claude" => !claude_rejects_prefill(&model),
        "openai" => false,
        "openrouter" => match VENDOR_AND_MODEL.captures(&model) {
            Some(found) if &found[1] == "openai" => false,
            Some(found) if &found[1] == "anthropic" => !(LATEST_ALIAS.is_match(&found[2]) || claude_rejects_prefill(&found[2])),
            _ => true,
        },
        _ => true,
    }
}

/// Whether an id from OpenAI's model list can be used for chat. The list also
/// holds speech, transcription, realtime, image and embedding models, the
/// completions-only "instruct" ones, and models served only by the Responses
/// API ("-pro", Codex, deep research): each fails on chat/completions.
pub fn is_openai_chat_model(id: &str) -> bool {
    let name = id.to_lowercase();
    OPENAI_FAMILY.is_match(&name) && !OPENAI_NOT_CHAT.is_match(&name)
}
