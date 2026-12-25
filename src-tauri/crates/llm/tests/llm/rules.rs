//! What a model takes and refuses, read off its id (`src/rules.rs`). Pure functions: no request
//! is made here. That a request is built by these rules is checked in `requests.rs`.

use openchat_llm::{
    accepts_prefill, claude_rejects_prefill, claude_rejects_sampling, claude_supports_effort, is_openai_chat_model,
    openrouter_claude_rejects_sampling,
};

#[test]
fn claude_4_7_and_later_reject_sampling_parameters_older_ids_keep_them() {
    for id in [
        "claude-opus-4-7",
        "claude-opus-4-8",
        "claude-opus-5",
        "claude-opus-5-5",
        "claude-sonnet-5-5",
        "claude-haiku-5-5",
        "claude-fable-5",
        "claude-mythos-preview",
        "claude-opus-4-8-20260101",
    ] {
        assert!(claude_rejects_sampling(id), "{id}");
    }
    for id in [
        "claude-sonnet-4-6",
        "claude-opus-4-6",
        "claude-haiku-4-5-20251001",
        "claude-sonnet-4-20250514",
        "claude-opus-4-1-20250805",
        "claude-3-5-haiku-20241022",
        "",
    ] {
        assert!(!claude_rejects_sampling(id), "{id}");
    }
}

#[test]
fn openrouter_ids_of_claude_4_7_and_later_and_the_latest_aliases_reject_sampling_parameters() {
    for id in [
        "anthropic/claude-opus-4.8",
        "anthropic/claude-opus-4.7:batch",
        "anthropic/claude-sonnet-5.5",
        "anthropic/claude-fable-5.2",
        "~anthropic/claude-sonnet-latest",
    ] {
        assert!(openrouter_claude_rejects_sampling(id), "{id}");
    }
    for id in
        ["anthropic/claude-sonnet-4.6", "anthropic/claude-sonnet-4-6", "anthropic/claude-haiku-4.5", "openai/gpt-4o", "claude-opus-4-8", ""]
    {
        assert!(!openrouter_claude_rejects_sampling(id), "{id}");
    }
}

#[test]
fn claude_4_6_and_later_reject_a_prefill() {
    assert!(claude_rejects_prefill("claude-sonnet-4-6"));
    assert!(claude_rejects_prefill("claude-opus-5-5"));
    assert!(claude_rejects_prefill("claude-fable-5-2"));
    assert!(!claude_rejects_prefill("claude-haiku-4-5-20251001"));
    assert!(!claude_rejects_prefill("claude-3-5-haiku-20241022"));
}

#[test]
fn a_provider_no_rule_knows_takes_a_prefill_and_gemini_openai_local_and_modern_claude_do_not() {
    assert!(!accepts_prefill("gemini", "gemini-2.5-pro"));
    assert!(!accepts_prefill("local", "llama3.3"));
    assert!(!accepts_prefill("openrouter", "google/gemini-2.5-flash"));
    assert!(!accepts_prefill("nanogpt", "google/gemini-2.5-pro"));
    assert!(!accepts_prefill("nanogpt", "anthropic/claude-sonnet-4.6"));
    assert!(!accepts_prefill("openrouter", "~anthropic/claude-sonnet-latest"));
    assert!(accepts_prefill("openrouter", "meta-llama/llama-3.3-70b-instruct"));
    assert!(accepts_prefill("custom-provider", "some-model"));
}

#[test]
fn opus_4_5_and_everything_from_claude_4_6_on_take_an_effort() {
    assert!(claude_supports_effort("claude-sonnet-5-5"));
    assert!(claude_supports_effort("claude-opus-4-5-20251101"));
    assert!(!claude_supports_effort("claude-haiku-4-5-20251001"));
}

#[test]
fn openai_only_chat_models_are_listed() {
    for id in ["gpt-4o", "gpt-4o-mini", "gpt-4.1", "o3", "o4-mini", "gpt-5.1", "chatgpt-4o-latest", "gpt-4o-search-preview"] {
        assert!(is_openai_chat_model(id), "{id}");
    }
    for id in [
        "gpt-4o-realtime-preview",
        "gpt-4o-audio-preview",
        "gpt-4o-transcribe",
        "gpt-4o-mini-tts",
        "gpt-image-1",
        "gpt-3.5-turbo-instruct",
        "text-embedding-3-small",
        "whisper-1",
        "dall-e-3",
        "gpt-5-codex",
        "o3-pro",
        "o3-deep-research",
        "gpt-5-pro-2025-10-06",
    ] {
        assert!(!is_openai_chat_model(id), "{id}");
    }
}
