//! The settings of a new install: every field the app knows, with its default and, in the
//! comment beside it, what it is for. A settings file is read over these (`Store::load_settings`
//! in the module above), so a field added here reaches every existing install with its
//! default the next time the file is loaded.
//!
//! The field names are the page's (camelCase; the generation parameters are snake_case, as
//! providers name them) and are part of the settings file's format.

use crate::js_compat;
use crate::json_format::{Object, object};
use openchat_core::shared::novelai;
use serde_json::{Value, json};

/// The generation parameters a new install (and the "Default" preset) has.
pub(crate) fn default_generation_params() -> Object {
    object(json!({
        // Reasoning models spend part of this thinking before the reply starts; a
        // smaller default cut ordinary answers off mid-sentence. Still within the
        // output limit of every model in the fallback lists.
        "max_tokens": 4096,
        "context_size": 16384,
        // Match the selected model's advertised max context when the provider
        // reports one; context_size is the fallback for models that don't.
        "context_size_auto": true,
        "temperature": 0.7,
        "top_p": 1,
        "top_k": 0,
        "frequency_penalty": 0,
        "presence_penalty": 0,
        "repetition_penalty": 1,
        "stop_sequences": [],
        "stream_response": true,
        // Reasoning-model thinking: 'auto' (model default) | 'none' | 'low' | 'medium' | 'high'
        "reasoning_effort": "auto",
        "min_p": 0,
        "top_a": 0,
        "typical_p": 1,
        "tfs": 1,
        "mirostat_mode": 0,
        "mirostat_tau": 5,
        "mirostat_eta": 0.1,
        "seed": -1,
    }))
}

/// The provider a new install talks to, and the one fallen back on when the
/// settings name one that cannot chat.
pub(super) const DEFAULT_API: &str = "openrouter";

/// The image settings a new install starts with, as the settings file holds them.
fn novelai_defaults() -> Value {
    let mut defaults = serde_json::to_value(&novelai().defaults).unwrap_or_else(|_| json!({}));
    // The table has the scale as a float; in a settings file it is `5`
    js_compat::whole_floats_to_integers(&mut defaults);
    defaults
}

/// The settings of a new install: every field the app knows, with its default. A fresh value
/// every time: nothing a caller
/// does to it reaches the next one.
///
/// Public for this crate's own tests in `tests/storage/`, which compare what a store loads with
/// the defaults; the app itself gets them through [`crate::Store::load_settings`].
pub fn default_settings() -> Object {
    object(json!({
        "language": "system", // UI language: system | en | es | zh-CN | ja
        "lastSeenVersion": "", // last app version launched; drives the What's New dialog
        "chatSystemPrompt": "", // the assistant's system prompt ('' = built-in default)
        "requestImageOutput": false, // ask the chat model itself for image responses (advanced)
        // Dedicated image generation (the image button): provider '' = same as chat.
        // Per-provider options live alongside, keyed by provider id.
        "imageGen": { "enabled": false, "provider": "", "model": "", "novelai": novelai_defaults() },
        // Summarize older messages so long chats stop resending the full history
        "chatCompression": { "enabled": true, "afterMessages": 60, "prompt": "" },
        // Recall (openchat-memory): passages from earlier conversations and from
        // the document library that bear on the question are added to the prompt.
        // Off until the user turns it on: it sends text from other conversations
        // to whichever provider answers.
        "memory": { "enabled": false, "conversations": true, "documents": true },
        "appFontSize": 13, // base UI font size (px)
        "appFontFamily": "system", // system | serif | rounded | mono
        "activeAPI": DEFAULT_API,
        "userName": "User",
        "theme": "system", // system | light | dark
        "uiMode": "regular", // regular | advanced
        "uiScale": 1,
        "apiKeys": {},
        "models": {}, // per-provider selected model
        "baseURLs": {}, // per-provider base URL overrides (advanced)
        "generationParams": default_generation_params(),
        "activePresetName": "Default",
        // Chat text size (px). A settings file may hold other fields in this group that
        // nothing reads; like every field the app does not know, they are written back as
        // they are.
        "chatStyle": { "fontSize": 14 },
        "sendOnEnter": true,
        "textButtons": false, // short text labels instead of icon buttons
        "unreadConversations": {}, // "Assistant/<file>.jsonl" -> true (reply finished while backgrounded)
        "modelContextCache": {}, // "provider|modelId" -> advertised max context (0 = provider doesn't report one)
        "modelPricingCache": {}, // "provider|modelId" -> {inPerM, outPerM} USD per million tokens
        "pinnedConversations": [], // conversation files pinned to the top of the sidebar
        "showCostEstimates": true, // estimate per-reply cost from token counts and known model pricing
        "showThinking": true, // display reasoning-model thinking blocks above replies
        "updateCheck": true, // daily version check against GitHub Releases
        "skippedUpdateVersion": "", // release the user chose to ignore
        "developerMode": false,
        // Command-line agents (Claude Code, Codex CLI). Only the app itself
        // changes this, after asking the user in a native dialog: see set_cli_agents.
        "cliAgents": { "enabled": false, "dataAccess": false },
        "onboardingComplete": false,
        "sidebarWidth": 280,
        "chatInputHeight": 38, // user-resizable input bar base height (px; the page clamps to >= 38)
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json_format::stringify;
    use openchat_core::shared::provider;

    #[test]
    fn the_defaults_are_written_with_whole_numbers_and_in_a_fixed_order_of_keys() {
        // Whole numbers have no ".0", and the keys come in the order the defaults list them
        let params = stringify(&default_generation_params());
        assert_eq!(
            params,
            r#"{"max_tokens":4096,"context_size":16384,"context_size_auto":true,"temperature":0.7,"top_p":1,"top_k":0,"frequency_penalty":0,"presence_penalty":0,"repetition_penalty":1,"stop_sequences":[],"stream_response":true,"reasoning_effort":"auto","min_p":0,"top_a":0,"typical_p":1,"tfs":1,"mirostat_mode":0,"mirostat_tau":5,"mirostat_eta":0.1,"seed":-1}"#
        );
        let settings = default_settings();
        assert_eq!(
            stringify(&settings["imageGen"]),
            r#"{"enabled":false,"provider":"","model":"","novelai":{"size":"portrait","steps":28,"scale":5,"sampler":"k_euler_ancestral","ucPreset":true,"negativePrompt":""}}"#
        );
        assert_eq!(settings.keys().next().map(String::as_str), Some("language"));
        assert_eq!(settings.keys().next_back().map(String::as_str), Some("chatInputHeight"));
        assert_eq!(settings.len(), 35);
        assert!(provider(settings["activeAPI"].as_str().unwrap()).is_some());
    }
}
