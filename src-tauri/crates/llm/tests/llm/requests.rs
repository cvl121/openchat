//! What each provider is sent.

use crate::support::{BASE, Heard, Server, config, start_mock_server, user, with_params};
use openchat_core::http::Response;
use openchat_llm::{
    accepts_prefill, claude_rejects_prefill, claude_rejects_sampling, claude_supports_effort, openrouter_claude_rejects_sampling,
};
use serde_json::{Value, json};

fn roles(messages: &Value) -> Vec<&str> {
    messages.as_array().unwrap().iter().map(|m| m["role"].as_str().unwrap()).collect()
}

fn last(list: &Value) -> &Value {
    list.as_array().unwrap().last().unwrap()
}

#[tokio::test]
async fn non_streaming_mode_returns_complete_text() {
    let server = start_mock_server();
    let full = server.send(user("hi"), with_params(config(json!({})), json!({ "stream_response": false }))).await.unwrap();
    assert_eq!(full, "Hello complete");
    assert_eq!(server.last().body["stream"], false);
}

#[tokio::test]
async fn modalities_omitted_unless_image_output_is_requested() {
    let server = start_mock_server();
    server.send(user("hi"), config(json!({}))).await.unwrap();
    assert_eq!(server.last().body.get("modalities"), None);
}

#[tokio::test]
async fn generated_images_in_history_become_image_url_parts_on_assistant_turns() {
    let server = start_mock_server();
    let png = "data:image/png;base64,BBBB";
    let messages = json!([
        { "role": "user", "content": "draw an apple" },
        { "role": "assistant", "content": "", "images": [png] },
        { "role": "user", "content": "now a pear" },
    ]);
    server.send(messages, config(json!({}))).await.unwrap();
    let assistant_turn = &server.last().body["messages"][1];
    assert_eq!(assistant_turn["role"], "assistant");
    assert_eq!(assistant_turn["content"], json!([{ "type": "image_url", "image_url": { "url": png } }]));
}

#[tokio::test]
async fn sampler_params_only_included_when_active() {
    let server = start_mock_server();
    let cfg = with_params(config(json!({})), json!({ "min_p": 0.05, "top_k": 40, "seed": 42 }));
    server.send(user("hi"), cfg).await.unwrap();
    let body = server.last().body;
    assert_eq!(body["min_p"], 0.05);
    assert_eq!(body["top_k"], 40);
    assert_eq!(body["seed"], 42);
    assert_eq!(body.get("top_a"), None); // 0 = disabled, omitted
    assert_eq!(body.get("repetition_penalty"), None); // 1.0 = disabled, omitted
}

#[tokio::test]
async fn messages_with_images_become_multimodal_content_parts() {
    let server = start_mock_server();
    let messages = json!([
        { "role": "system", "content": "sys" },
        { "role": "user", "content": "look", "images": ["data:image/png;base64,AAAA"] },
    ]);
    server.send(messages, config(json!({}))).await.unwrap();
    let sent = &server.last().body["messages"];
    assert_eq!(sent[0]["content"], "sys"); // no images → plain string
    assert_eq!(
        sent[1]["content"],
        json!([{ "type": "text", "text": "look" }, { "type": "image_url", "image_url": { "url": "data:image/png;base64,AAAA" } }])
    );
}

#[tokio::test]
async fn openai_reasoning_models_get_max_completion_tokens_and_no_sampling_params() {
    let server = start_mock_server();
    server.send(user("hi"), config(json!({ "provider": "openai", "model": "o3-mini" }))).await.unwrap();
    let body = server.last().body;
    assert_eq!(body["max_completion_tokens"], 128);
    assert_eq!(body.get("max_tokens"), None);
    assert_eq!(body.get("temperature"), None);
    assert_eq!(body.get("top_p"), None);
    server.send(user("hi"), config(json!({ "provider": "openai", "model": "gpt-4o" }))).await.unwrap();
    let body = server.last().body;
    assert_eq!(body["max_tokens"], 128);
    assert_eq!(body["temperature"], 0.7);
}

#[tokio::test]
async fn nanogpt_uses_the_openai_wire_format_with_bearer_auth_and_sampler_passthrough() {
    let server = start_mock_server();
    let cfg = with_params(config(json!({ "provider": "nanogpt" })), json!({ "min_p": 0.05 }));
    let full = server.send(user("hi"), cfg).await.unwrap();
    assert_eq!(full, "Hello from the tavern!");
    let seen = server.last();
    assert!(seen.url().ends_with("/chat/completions"));
    assert_eq!(seen.header("authorization"), Some("Bearer test-key"));
    assert_eq!(seen.body["max_tokens"], 128);
    // Aggregator: provider-specific samplers pass straight through
    assert_eq!(seen.body["min_p"], 0.05);
}

#[tokio::test]
async fn non_streaming_responses_also_report_usage() {
    let server = start_mock_server();
    let heard = Heard::default();
    let cfg = with_params(config(json!({})), json!({ "stream_response": false }));
    server.send_to(user("hi"), cfg, &heard.callbacks()).await.unwrap();
    // No cache/cost fields in this payload → the optional keys are absent
    assert_eq!(heard.usage(), Some(json!({ "inTokens": 12, "outTokens": 4 })));
}

#[tokio::test]
async fn anthropic_models_via_openrouter_get_a_cache_control_breakpoint_on_the_leading_system_message() {
    let server = start_mock_server();
    let messages = json!([{ "role": "system", "content": "CARD" }, { "role": "user", "content": "hi" }]);
    server.send(messages.clone(), config(json!({ "model": "anthropic/claude-sonnet-4-6" }))).await.unwrap();
    assert_eq!(
        server.last().body["messages"][0],
        json!({ "role": "system", "content": [{ "type": "text", "text": "CARD", "cache_control": { "type": "ephemeral" } }] })
    );
    // Non-Anthropic models keep plain string content (implicit caching)
    server.send(messages, config(json!({ "model": "openai/gpt-4o" }))).await.unwrap();
    assert_eq!(server.last().body["messages"][0]["content"], "CARD");
}

#[tokio::test]
async fn openai_streams_request_usage_via_stream_options_aggregators_do_not() {
    let server = start_mock_server();
    server.send(user("hi"), config(json!({ "provider": "openai" }))).await.unwrap();
    assert_eq!(server.last().body["stream_options"], json!({ "include_usage": true }));
    server.send(user("hi"), config(json!({}))).await.unwrap();
    assert_eq!(server.last().body.get("stream_options"), None);
}

#[tokio::test]
async fn claude_leading_system_cached_later_system_messages_keep_their_position_as_user_turns() {
    let server = start_mock_server();
    let cfg = with_params(config(json!({ "provider": "claude", "model": "claude-sonnet-5" })), json!({ "stream_response": false }));
    let heard = Heard::default();
    let messages = json!([
        { "role": "system", "content": "CARD" },
        { "role": "system", "content": "PERSONA" },
        { "role": "user", "content": "hi" },
        { "role": "assistant", "content": "hello" },
        { "role": "system", "content": "SUMMARY" },
        { "role": "user", "content": "go on" },
        { "role": "system", "content": "REMINDER" },
    ]);
    let text = server.send_to(messages, cfg, &heard.callbacks()).await.unwrap();
    assert_eq!(text, "Claude says hi");
    let seen = server.last();
    assert!(seen.url().ends_with("/messages"));
    assert_eq!(seen.header("x-api-key"), Some("test-key"));
    let body = seen.body;
    // The leading run of system messages is hoisted with a cache breakpoint
    assert_eq!(body["system"], json!([{ "type": "text", "text": "CARD\n\nPERSONA", "cache_control": { "type": "ephemeral" } }]));
    // Later system entries ride inline as user turns, merged with neighbors
    let turns: Vec<(&str, String)> = body["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| {
            let texts: Vec<&str> = m["content"].as_array().unwrap().iter().map(|b| b["text"].as_str().unwrap()).collect();
            (m["role"].as_str().unwrap(), texts.join("|"))
        })
        .collect();
    assert_eq!(turns, [("user", "hi".to_owned()), ("assistant", "hello".to_owned()), ("user", "SUMMARY\n\ngo on\n\nREMINDER".to_owned())]);
    // Anthropic's input_tokens excludes cache reads/writes: inTokens sums all three
    assert_eq!(heard.usage(), Some(json!({ "inTokens": 152, "outTokens": 7, "cachedTokens": 100, "cacheWriteTokens": 10 })));
    assert_eq!(heard.finish().as_deref(), Some("end_turn"));
}

#[tokio::test]
async fn gemini_later_system_messages_stay_positional_as_user_turns() {
    let server = start_mock_server();
    let cfg = with_params(config(json!({ "provider": "gemini", "model": "test-model" })), json!({ "stream_response": false }));
    let heard = Heard::default();
    let messages = json!([
        { "role": "system", "content": "CARD" },
        { "role": "user", "content": "hi" },
        { "role": "system", "content": "NOTE" },
    ]);
    let text = server.send_to(messages, cfg, &heard.callbacks()).await.unwrap();
    assert_eq!(text, "Gemini says hi");
    let seen = server.last();
    assert_eq!(seen.url(), format!("{BASE}/models/test-model:generateContent"));
    // The key rides in a header, never in the URL
    assert_eq!(seen.header("x-goog-api-key"), Some("test-key"));
    let body = seen.body;
    assert_eq!(body["systemInstruction"], json!({ "parts": [{ "text": "CARD" }] }));
    let contents: Vec<(&str, &str)> = body["contents"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| (c["role"].as_str().unwrap(), c["parts"][0]["text"].as_str().unwrap()))
        .collect();
    assert_eq!(contents, [("user", "hi"), ("user", "NOTE")]);
    assert_eq!(heard.usage(), Some(json!({ "inTokens": 30, "outTokens": 5, "cachedTokens": 20 })));
}

#[tokio::test]
async fn reasoning_effort_setting_maps_to_the_openrouter_reasoning_param() {
    let server = start_mock_server();
    let effort = |level: &str| with_params(config(json!({})), json!({ "reasoning_effort": level }));
    server.send(user("hi"), effort("low")).await.unwrap();
    assert_eq!(server.last().body["reasoning"], json!({ "effort": "low" }));

    server.send(user("hi"), effort("none")).await.unwrap();
    assert_eq!(server.last().body["reasoning"], json!({ "effort": "none" }));

    // 'auto' (and unset) leave the model at its own default
    server.send(user("hi"), effort("auto")).await.unwrap();
    assert_eq!(server.last().body.get("reasoning"), None);

    // Direct-API providers don't get the OpenRouter-specific param
    let openai = with_params(config(json!({ "provider": "openai" })), json!({ "reasoning_effort": "low" }));
    server.send(user("hi"), openai).await.unwrap();
    assert_eq!(server.last().body.get("reasoning"), None);
}

#[tokio::test]
async fn claude_never_sends_temperature_and_top_p_together() {
    let server = start_mock_server();
    let cfg = with_params(config(json!({ "provider": "claude", "model": "claude-sonnet-4-6" })), json!({ "stream_response": false }));
    server.send(user("hi"), cfg.clone()).await.unwrap();
    let body = server.last().body;
    assert_eq!(body["temperature"], 0.7);
    assert_eq!(body.get("top_p"), None);
    server.send(user("hi"), with_params(cfg, json!({ "top_p": 0.9 }))).await.unwrap();
    let body = server.last().body;
    assert_eq!(body["top_p"], 0.9);
    assert_eq!(body.get("temperature"), None);
}

#[tokio::test]
async fn claude_4_7_and_later_models_get_no_sampling_parameters_at_all() {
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
    let server = start_mock_server();
    let cfg = with_params(
        config(json!({ "provider": "claude", "model": "claude-opus-4-8" })),
        json!({ "stream_response": false, "top_k": 40, "stop_sequences": ["END"] }),
    );
    server.send(user("hi"), cfg.clone()).await.unwrap();
    let seen = server.last();
    assert_eq!(seen.body.get("temperature"), None);
    assert_eq!(seen.body.get("top_p"), None);
    assert_eq!(seen.body.get("top_k"), None);
    // Everything that is not a sampler still goes out
    assert_eq!(seen.body["max_tokens"], 128);
    assert_eq!(seen.body["stop_sequences"], json!(["END"]));
    assert_eq!(seen.header("anthropic-version"), Some("2023-06-01"));
    let cfg = with_params(cfg, json!({ "top_p": 0.9 }));
    server.send(user("hi"), cfg.clone()).await.unwrap();
    assert_eq!(server.last().body.get("top_p"), None);

    // An older id keeps its samplers, top_k included
    let mut older = cfg;
    older["model"] = json!("claude-haiku-4-5-20251001");
    server.send(user("hi"), older).await.unwrap();
    let body = server.last().body;
    assert_eq!(body["top_p"], 0.9);
    assert_eq!(body["top_k"], 40);
}

#[tokio::test]
async fn openrouter_claude_4_7_and_the_latest_aliases_get_no_sampling_parameters_older_claude_and_other_vendors_keep_them() {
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
    let server = start_mock_server();
    let with = |model: &str| {
        with_params(
            config(json!({ "model": model })),
            json!({ "top_k": 40, "min_p": 0.1, "repetition_penalty": 1.1, "stop_sequences": ["END"] }),
        )
    };
    server.send(user("hi"), with("anthropic/claude-opus-4.8")).await.unwrap();
    let lean = server.last().body;
    for key in ["temperature", "top_p", "top_k", "min_p", "top_a", "repetition_penalty", "frequency_penalty", "presence_penalty"] {
        assert_eq!(lean.get(key), None, "{key}");
    }
    assert!(lean["max_tokens"].as_u64().unwrap() > 0);
    assert_eq!(lean["stop"], json!(["END"]));

    server.send(user("hi"), with("anthropic/claude-sonnet-4.6")).await.unwrap();
    let full = server.last().body;
    assert!(full["temperature"].is_number());
    assert_eq!(full["top_k"], 40);
    assert_eq!(full["min_p"], 0.1);
    assert_eq!(full["repetition_penalty"], 1.1);
}

#[tokio::test]
async fn continue_a_model_that_takes_no_prefill_is_asked_for_the_rest_in_a_user_turn() {
    assert!(claude_rejects_prefill("claude-sonnet-4-6"));
    assert!(claude_rejects_prefill("claude-opus-5-5"));
    assert!(claude_rejects_prefill("claude-fable-5-2"));
    assert!(!claude_rejects_prefill("claude-haiku-4-5-20251001"));
    assert!(!claude_rejects_prefill("claude-3-5-haiku-20241022"));
    assert!(accepts_prefill(&json!({ "provider": "gemini", "model": "gemini-2.5-pro" })));
    assert!(!accepts_prefill(&json!({ "provider": "openrouter", "model": "~anthropic/claude-sonnet-latest" })));
    let server = start_mock_server();
    let partial = json!([{ "role": "user", "content": "tell me a story" }, { "role": "assistant", "content": "Once upon" }]);
    // Claude 4.6+ answers a trailing assistant message with a 400
    let body = server.sent_body(&partial, json!({ "provider": "claude", "model": "claude-sonnet-4-6" }), json!({})).await;
    assert_eq!(roles(&body["messages"]), ["user", "assistant", "user"]);
    assert_eq!(body["messages"][1]["content"][0]["text"], "Once upon");
    assert!(body["messages"][2]["content"][0]["text"].as_str().unwrap().contains("Continue your previous message"));
    // Older Claude models continue a prefill in place
    let body = server.sent_body(&partial, json!({ "provider": "claude", "model": "claude-haiku-4-5-20251001" }), json!({})).await;
    assert_eq!(last(&body["messages"])["role"], "assistant");
    let body = server.sent_body(&partial, json!({ "provider": "openai", "model": "gpt-4o" }), json!({})).await;
    assert_eq!(last(&body["messages"])["role"], "user");
    let body = server.sent_body(&partial, json!({ "model": "anthropic/claude-opus-4.8" }), json!({})).await;
    assert_eq!(last(&body["messages"])["role"], "user");
    let body = server.sent_body(&partial, json!({ "model": "meta-llama/llama-3.3-70b-instruct" }), json!({})).await;
    assert_eq!(last(&body["messages"])["role"], "assistant");
    // An ordinary turn is left alone
    let body = server.sent_body(&json!([partial[0]]), json!({ "provider": "claude", "model": "claude-sonnet-4-6" }), json!({})).await;
    assert_eq!(body["messages"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn claude_reasoning_effort_and_the_conversation_cache_breakpoint() {
    assert!(claude_supports_effort("claude-sonnet-5-5"));
    assert!(claude_supports_effort("claude-opus-4-5-20251101"));
    assert!(!claude_supports_effort("claude-haiku-4-5-20251001"));
    let server = start_mock_server();
    let turns = json!([
        { "role": "system", "content": "be brief" },
        { "role": "user", "content": "one" },
        { "role": "assistant", "content": "two" },
        { "role": "user", "content": "three" },
    ]);
    let claude = || json!({ "provider": "claude", "model": "claude-sonnet-5-5" });
    let ephemeral = json!({ "type": "ephemeral" });
    let body = server.sent_body(&turns, claude(), json!({ "reasoning_effort": "medium" })).await;
    assert_eq!(body["output_config"], json!({ "effort": "medium" }));
    // The system prompt and the end of the conversation are both cached
    assert_eq!(body["system"][0]["cache_control"], ephemeral);
    assert_eq!(last(&last(&body["messages"])["content"])["cache_control"], ephemeral);
    assert_eq!(body["messages"][0]["content"][0].get("cache_control"), None);
    // No model-independent "off": 'none' asks for the lowest effort
    let body = server.sent_body(&turns, claude(), json!({ "reasoning_effort": "none" })).await;
    assert_eq!(body["output_config"], json!({ "effort": "low" }));
    let body = server.sent_body(&turns, claude(), json!({ "reasoning_effort": "auto" })).await;
    assert_eq!(body.get("output_config"), None);
    // A model without the effort parameter is never sent one
    let haiku = json!({ "provider": "claude", "model": "claude-haiku-4-5-20251001" });
    let body = server.sent_body(&turns, haiku, json!({ "reasoning_effort": "high" })).await;
    assert_eq!(body.get("output_config"), None);
    // A first turn or a one-shot request writes no conversation cache
    let body = server.sent_body(&json!([turns[0], turns[1]]), claude(), json!({})).await;
    assert_eq!(last(&last(&body["messages"])["content"]).get("cache_control"), None);
    // OpenRouter passes the same breakpoint through for Anthropic models only
    let body = server.sent_body(&turns, json!({ "model": "~anthropic/claude-sonnet-latest" }), json!({})).await;
    assert_eq!(body["messages"][0]["content"][0]["cache_control"], ephemeral);
    assert_eq!(
        last(&last(&body["messages"])["content"]),
        &json!({ "type": "text", "text": "three", "cache_control": { "type": "ephemeral" } })
    );
    let body = server.sent_body(&turns, json!({ "model": "openai/gpt-4o" }), json!({})).await;
    assert_eq!(last(&body["messages"])["content"], "three");
    // The direct OpenAI API takes an effort level on its reasoning models
    let o4 = || json!({ "provider": "openai", "model": "o4-mini" });
    let body = server.sent_body(&turns, o4(), json!({ "reasoning_effort": "low" })).await;
    assert_eq!(body["reasoning_effort"], "low");
    let body = server.sent_body(&turns, o4(), json!({ "reasoning_effort": "none" })).await;
    assert_eq!(body.get("reasoning_effort"), None);
    let body = server.sent_body(&turns, json!({ "provider": "openai", "model": "gpt-4o" }), json!({ "reasoning_effort": "low" })).await;
    assert_eq!(body.get("reasoning_effort"), None);
}

#[tokio::test]
async fn attached_pdfs_go_to_each_provider_in_its_own_file_format() {
    let server = start_mock_server();
    let data_url = "data:application/pdf;base64,JVBERi0=";
    let messages = json!([{ "role": "user", "content": "summarize this", "files": [{ "name": "paper.pdf", "dataURL": data_url }] }]);
    let file_part = json!({ "type": "file", "file": { "filename": "paper.pdf", "file_data": data_url } });
    let body = server.sent_body(&messages, json!({}), json!({})).await;
    assert_eq!(body["messages"][0]["content"], json!([{ "type": "text", "text": "summarize this" }, file_part]));
    // The free extractor is named: the default would route some models to paid OCR
    assert_eq!(body["plugins"], json!([{ "id": "file-parser", "pdf": { "engine": "cloudflare-ai" } }]));
    let body = server.sent_body(&messages, json!({ "provider": "openai", "model": "gpt-4o" }), json!({})).await;
    assert_eq!(body["messages"][0]["content"][1], file_part);
    assert_eq!(body.get("plugins"), None);
    let body = server.sent_body(&messages, json!({ "provider": "claude", "model": "claude-sonnet-5-5" }), json!({})).await;
    assert_eq!(
        body["messages"][0]["content"][0],
        json!({ "type": "document", "source": { "type": "base64", "media_type": "application/pdf", "data": "JVBERi0=" } })
    );
    let body = server.sent_body(&messages, json!({ "provider": "gemini", "model": "gemini-2.5-pro" }), json!({})).await;
    assert_eq!(last(&body["contents"][0]["parts"]), &json!({ "inline_data": { "mime_type": "application/pdf", "data": "JVBERi0=" } }));
    // A provider without PDF input gets the text alone
    let body = server.sent_body(&messages, json!({ "provider": "nanogpt" }), json!({})).await;
    assert_eq!(body["messages"][0]["content"], "summarize this");
    // No PDF, no plugin
    let body = server.sent_body(&user("hi"), json!({}), json!({})).await;
    assert_eq!(body.get("plugins"), None);
}

#[tokio::test]
async fn a_volatile_block_does_not_carry_the_conversation_cache_breakpoint_the_message_ahead_of_it_does() {
    let server = start_mock_server();
    // What promptBuilder sends with retrieved passages: the block sits right
    // before the newest user message and will be different next turn
    let turns = json!([
        { "role": "system", "content": "be brief" },
        { "role": "user", "content": "one" },
        { "role": "assistant", "content": "two" },
        { "role": "system", "content": "EXCERPTS", "volatile": true },
        { "role": "user", "content": "three" },
    ]);
    let claude = || json!({ "provider": "claude", "model": "claude-sonnet-5-5" });
    // Direct Claude: the excerpts ride as a block of their own in the last
    // user turn, and the breakpoint is on the reply before them
    let body = server.sent_body(&turns, claude(), json!({})).await;
    assert_eq!(roles(&body["messages"]), ["user", "assistant", "user"]);
    assert_eq!(body["messages"][1]["content"], json!([{ "type": "text", "text": "two", "cache_control": { "type": "ephemeral" } }]));
    assert_eq!(body["messages"][2]["content"], json!([{ "type": "text", "text": "EXCERPTS\n\nthree" }]));
    // A stable inline note ahead of the excerpts keeps its own block, so the
    // breakpoint can sit between the two
    let with_note = json!([turns[0], turns[1], turns[2], { "role": "system", "content": "NOTE" }, turns[3], turns[4]]);
    let body = server.sent_body(&with_note, claude(), json!({})).await;
    assert_eq!(
        body["messages"][2]["content"],
        json!([{ "type": "text", "text": "NOTE", "cache_control": { "type": "ephemeral" } }, { "type": "text", "text": "EXCERPTS\n\nthree" }])
    );
    // Excerpts on a first turn: no conversation yet, nothing to mark
    let body = server.sent_body(&json!([turns[0], turns[3], turns[4]]), claude(), json!({})).await;
    let blocks = body["messages"].as_array().unwrap().iter().flat_map(|m| m["content"].as_array().unwrap());
    assert!(blocks.into_iter().all(|block| block.get("cache_control").is_none()));
    // The same through OpenRouter
    let body = server.sent_body(&turns, json!({ "model": "anthropic/claude-sonnet-4.5" }), json!({})).await;
    assert_eq!(body["messages"][2]["content"], json!([{ "type": "text", "text": "two", "cache_control": { "type": "ephemeral" } }]));
    assert_eq!(body["messages"][3]["content"], "EXCERPTS");
    assert_eq!(body["messages"][4]["content"], "three");
    // Other models are sent the block as an ordinary message, the flag dropped
    let body = server.sent_body(&turns, json!({ "model": "openai/gpt-4o" }), json!({})).await;
    assert_eq!(body["messages"][3], json!({ "role": "system", "content": "EXCERPTS" }));
}

#[tokio::test]
async fn volatile_recall_on_turn_1_stays_out_of_top_level_system_prompt_for_claude_and_gemini() {
    let params = json!({ "max_tokens": 10, "temperature": 1, "top_p": 1, "stream_response": false });
    let turns = json!([
        { "role": "system", "content": "Base system" },
        { "role": "system", "content": "RECALLED", "volatile": true },
        { "role": "user", "content": "Hello" },
    ]);
    let server = Server::answering(|seen| {
        if seen.url().contains("anthropic") {
            Response::json(200, &json!({ "content": [{ "type": "text", "text": "ok" }], "stop_reason": "end_turn" }))
        } else {
            Response::json(200, &json!({ "candidates": [{ "content": { "parts": [{ "text": "ok" }] }, "finishReason": "STOP" }] }))
        }
    });
    let claude = json!({ "provider": "claude", "model": "claude-sonnet-5-5", "apiKey": "k", "params": params });
    server.send(turns.clone(), claude).await.unwrap();
    let captured = server.last();
    // No base URL in the config: the provider's own
    assert_eq!(captured.url(), "https://api.anthropic.com/v1/messages");
    assert_eq!(captured.body["system"], json!([{ "type": "text", "text": "Base system", "cache_control": { "type": "ephemeral" } }]));
    assert!(captured.body["messages"][0]["content"][0]["text"].as_str().unwrap().contains("RECALLED"));

    let gemini = json!({ "provider": "gemini", "model": "gemini-2.5-flash", "apiKey": "k", "params": params });
    server.send(turns, gemini).await.unwrap();
    let captured = server.last();
    assert_eq!(captured.url(), "https://generativelanguage.googleapis.com/v1beta/models/gemini-2.5-flash:generateContent");
    assert_eq!(captured.body["systemInstruction"], json!({ "parts": [{ "text": "Base system" }] }));
    assert!(captured.body["contents"][0]["parts"][0]["text"].as_str().unwrap().contains("RECALLED"));
}

// --- Not in the JavaScript tests: what only a port can get wrong ------------

#[tokio::test]
async fn numbers_go_out_as_the_page_wrote_them() {
    let server = start_mock_server();
    // The page's 1 is not sent as 1.0, and nothing is reordered on the way
    let cfg = with_params(config(json!({})), json!({ "temperature": 1, "top_p": 0.95, "top_k": 40, "seed": 7 }));
    server.send(user("hi"), cfg).await.unwrap();
    assert_eq!(
        server.last().request.body_text(),
        concat!(
            r#"{"model":"test-model","messages":[{"role":"user","content":"hi"}],"max_tokens":128,"temperature":1,"top_p":0.95,"#,
            r#""frequency_penalty":0,"presence_penalty":0,"stream":true,"top_k":40,"seed":7,"usage":{"include":true}}"#
        )
    );

    // Claude: a temperature above its limit is capped at a whole 1, one within it is left alone
    let claude = |temperature: Value| {
        with_params(
            config(json!({ "provider": "claude", "model": "claude-sonnet-4-6" })),
            json!({ "stream_response": false, "temperature": temperature }),
        )
    };
    server.send(user("hi"), claude(json!(1.5))).await.unwrap();
    assert_eq!(
        server.last().request.body_text(),
        r#"{"model":"claude-sonnet-4-6","max_tokens":128,"messages":[{"role":"user","content":[{"type":"text","text":"hi"}]}],"stream":false,"temperature":1}"#
    );
    server.send(user("hi"), claude(json!(1))).await.unwrap();
    assert!(server.last().request.body_text().ends_with(r#""temperature":1}"#));
    server.send(user("hi"), claude(json!(0.25))).await.unwrap();
    assert!(server.last().request.body_text().ends_with(r#""temperature":0.25}"#));

    // Gemini: the same pass-through, in its own names
    let gemini = with_params(
        config(json!({ "provider": "gemini", "model": "g", "requestImages": true })),
        json!({ "stream_response": false, "temperature": 2, "top_k": 3, "stop_sequences": ["a", "b", "c", "d", "e", "f"] }),
    );
    server.send(user("hi"), gemini).await.unwrap();
    assert_eq!(
        server.last().request.body_text(),
        concat!(
            r#"{"contents":[{"role":"user","parts":[{"text":"hi"}]}],"generationConfig":{"maxOutputTokens":128,"temperature":2,"topP":1,"#,
            r#""topK":3,"stopSequences":["a","b","c","d","e"],"responseModalities":["TEXT","IMAGE"]}}"#
        )
    );
}

#[tokio::test]
async fn fields_the_page_left_out_are_left_out_and_an_unknown_provider_is_refused() {
    let server = start_mock_server();
    // A config with no params at all, and a message with no content
    let bare = json!({ "provider": "openai", "apiKey": "k", "baseURL": format!("{BASE}/"), "model": "gpt-4o" });
    server.send(json!([{ "role": "user" }]), bare).await.unwrap();
    assert_eq!(
        server.last().request.body_text(),
        r#"{"model":"gpt-4o","messages":[{"role":"user"}],"stream":true,"stream_options":{"include_usage":true}}"#
    );
    assert_eq!(server.last().url(), format!("{BASE}/chat/completions"));

    let err = server.send(user("hi"), json!({ "provider": "nope", "params": {} })).await.unwrap_err();
    assert_eq!(err.message, "Unknown provider: nope");
    assert_eq!(err.status, 0);
}
