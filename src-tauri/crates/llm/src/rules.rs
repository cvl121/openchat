//! What a model takes and what it refuses, read off its id.
//!
//! A provider serves models that differ in which parameters they accept, and the only thing the
//! app knows of a model is its id. Every rule of the kind "this family, from this version on"
//! is here, as a function from an id to yes or no; the request builders (`request/`) and the
//! model list (`catalog.rs`) ask these functions and keep no pattern of their own.
//!
//! The patterns write `[0-9]`, not `\d`: in the regex crate `\d` matches every Unicode digit,
//! and the version in a model id is written in ASCII.

use crate::regex;
use regex::Regex;
use std::sync::LazyLock;

// "claude-<family>-<major>[-<minor>]". A dated snapshot's 8 digits are not a minor: the minor is
// one or two digits, and what follows it has to be a separator or the end of the id (matched
// here, and left out of the groups).
static CLAUDE_VERSION: LazyLock<Regex> = LazyLock::new(|| regex(r"^claude-[a-z]+-([0-9]+)(?:[-.]([0-9]{1,2}))?(?:[-.@:]|$)"));
static CLAUDE_OPUS_4_5: LazyLock<Regex> = LazyLock::new(|| regex(r"^claude-opus-4-5(?:[-.@:]|$)"));
// An alias that points at whatever the newest model of a family is
static LATEST_ALIAS: LazyLock<Regex> = LazyLock::new(|| regex(r"-latest(?:[:@]|$)"));
// OpenRouter's ids are "<vendor>/<model>"; a leading "~" marks an alias
static OPENROUTER_ANTHROPIC: LazyLock<Regex> = LazyLock::new(|| regex(r"^~?anthropic/(.+)$"));
static OPENROUTER_ANTHROPIC_PREFIX: LazyLock<Regex> = LazyLock::new(|| regex(r"^~?anthropic/"));
static VENDOR_AND_MODEL: LazyLock<Regex> = LazyLock::new(|| regex(r"^~?([^/]+)/(.+)$"));
static OPENAI_FAMILY: LazyLock<Regex> = LazyLock::new(|| regex(r"gpt|^o[0-9]"));
static OPENAI_NOT_CHAT: LazyLock<Regex> =
    LazyLock::new(|| regex(r"audio|realtime|transcribe|tts|image|embedding|moderation|instruct|codex|deep-research|-pro(?:-|$)"));
static OPENAI_REASONING_MODEL: LazyLock<Regex> = LazyLock::new(|| regex(r"^(o[0-9]|gpt-(?:[5-9]|[0-9]{2,}))"));
static NOVELAI_V4_OR_LATER: LazyLock<Regex> = LazyLock::new(|| regex(r"^nai-diffusion-(?:[4-9]|[0-9]{2,})"));

/// (major, minor) of a `claude-<family>-<major>[-<minor>]` id, or `None` for older naming.
fn claude_version(model: &str) -> Option<(u64, u64)> {
    let found = CLAUDE_VERSION.captures(model)?;
    // Digits only, so the one way this fails to parse is by being too long for a u64
    let number = |group: usize| found.get(group).map_or(0, |m| m.as_str().parse().unwrap_or(u64::MAX));
    Some((number(1), number(2)))
}

/// Whether a Claude id names version `major.minor` or a later one. The Fable and Mythos
/// families count as later than every numbered rule.
fn claude_at_least(model: &str, major: u64, minor: u64) -> bool {
    let id = model.to_lowercase();
    if id.contains("fable") || id.contains("mythos") {
        return true; // newer than every numbered rule below
    }
    claude_version(&id).is_some_and(|version| version >= (major, minor))
}

/// Claude 4.7 and later reject a non-default temperature, top_p or top_k with a 400 on the API
/// version this app speaks (`request::ANTHROPIC_VERSION`), so those models get none of the
/// three. Covers opus/sonnet/haiku 4.7+, every 5.x id, and the Fable and Mythos families; older
/// ids ("claude-sonnet-4-6", "claude-haiku-4-5-20251001", "claude-3-5-haiku-…") keep their
/// samplers.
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

/// [`claude_rejects_sampling`] for OpenRouter's ids: "anthropic/claude-opus-4.8",
/// "~anthropic/claude-sonnet-latest". A "-latest" alias points at a current model, so it
/// counts as one that rejects sampling.
pub fn openrouter_claude_rejects_sampling(model: &str) -> bool {
    let id = model.to_lowercase();
    let Some(found) = OPENROUTER_ANTHROPIC.captures(&id) else { return false };
    LATEST_ALIAS.is_match(&found[1]) || claude_rejects_sampling(&found[1])
}

/// Whether an OpenRouter id names a model of Anthropic's ("anthropic/…", "~anthropic/…"). Those
/// cache a prompt only up to a breakpoint the request marks (see `request/openai.rs`).
pub(crate) fn is_openrouter_anthropic(model: &str) -> bool {
    OPENROUTER_ANTHROPIC_PREFIX.is_match(&model.to_lowercase())
}

/// Whether the model continues a trailing assistant message in place (a prefill), which is how
/// "Continue" resumes a reply cut off at the token limit. Claude 4.6+, Gemini, and OpenAI's
/// chat models either reject a trailing assistant/model turn with a 400 or start a fresh reply
/// instead of continuing; they get the partial reply followed by a user turn asking for the
/// rest (`request::with_continuation`).
///
/// `provider` is a provider id and `model` the id as that provider spells it; a provider or a
/// model no rule knows takes a prefill.
pub fn accepts_prefill(provider: &str, model: &str) -> bool {
    let model = model.to_lowercase();
    match provider {
        "claude" => !claude_rejects_prefill(&model),
        "openai" | "gemini" | "local" => false,
        "openrouter" | "nanogpt" => match VENDOR_AND_MODEL.captures(&model) {
            Some(found) if matches!(&found[1], "openai" | "google") => false,
            Some(found) if &found[1] == "anthropic" => !(LATEST_ALIAS.is_match(&found[2]) || claude_rejects_prefill(&found[2])),
            _ => true,
        },
        _ => true,
    }
}

/// Whether an id from OpenAI's model list can be used for chat. The list also holds speech,
/// transcription, realtime, image and embedding models, the completions-only "instruct" ones,
/// and models served only by the Responses API ("-pro", Codex, deep research): each fails on
/// chat/completions.
pub fn is_openai_chat_model(id: &str) -> bool {
    let name = id.to_lowercase();
    OPENAI_FAMILY.is_match(&name) && !OPENAI_NOT_CHAT.is_match(&name)
}

/// Whether an OpenAI id names a reasoning model (the o-series, gpt-5+). Those take
/// `max_completion_tokens` in place of `max_tokens` and reject non-default sampling parameters.
pub(crate) fn is_openai_reasoning_model(model: &str) -> bool {
    OPENAI_REASONING_MODEL.is_match(&model.to_lowercase())
}

/// Whether a NovelAI id names a V4 model or a later one ("nai-diffusion-4-5-full",
/// "nai-diffusion-5-curated"). Those read the structured caption fields of a request and have
/// their own preset of undesired content; V3 reads the flat prompt texts only.
pub(crate) fn novelai_is_v4_or_later(model: &str) -> bool {
    NOVELAI_V4_OR_LATER.is_match(&model.to_lowercase())
}
