//! One reply (`send_message`): when a request is refused, what the program is started with,
//! and how its output becomes the reply the caller gets.

use crate::support::{Bench, Call, Heard, Script, bench, claude_stream, failed, hi, line, text_delta, usage_seen, watching};
use openchat_core::{CancellationToken, ReplyCallbacks};
use serde_json::{Value, json};
use std::sync::Arc;

// ------------------------------------------------- requests that start nothing

#[tokio::test]
async fn send_message_refuses_while_the_agents_are_switched_off() {
    let bench = bench();
    assert!(failed(bench.ask(hi(), json!({ "provider": "claude-code" })).await).contains("switched off"));
    assert_eq!(bench.fake.calls().len(), 0);
}

#[tokio::test]
async fn send_message_a_provider_reached_over_an_api_is_not_an_agent() {
    let bench = bench();
    assert!(failed(bench.ask(hi(), json!({ "provider": "openai" })).await).contains("Not a command-line agent"));
    assert_eq!(bench.fake.calls().len(), 0);
}

#[tokio::test]
async fn send_message_a_provider_that_is_not_text_is_not_an_agent() {
    let bench = Bench::on();
    assert_eq!(failed(bench.ask(hi(), json!({})).await), "Not a command-line agent: undefined");
    assert_eq!(failed(bench.ask(hi(), Value::Null).await), "Not a command-line agent: undefined");
    assert_eq!(failed(bench.ask(hi(), json!({ "provider": "toString" })).await), "Not a command-line agent: toString");
    assert_eq!(bench.fake.calls().len(), 0);
}

#[tokio::test]
async fn send_message_says_when_the_program_is_not_on_this_computer() {
    let bench = Bench::on();
    let elsewhere = bench.searching(vec![bench.tmp.path().join("nowhere")]);
    let result = elsewhere
        .send_message(hi().as_array().unwrap(), &json!({ "provider": "codex-cli" }), &ReplyCallbacks::default(), &CancellationToken::new())
        .await;
    assert!(failed(result).contains("Codex CLI was not found"));
    assert_eq!(bench.fake.calls().len(), 0);
}

// -------------------------------------------------------------- Claude Code

/// A conversation of four messages with Claude Code, watched. The configuration carries an
/// API key, which is none of the program's business.
async fn a_conversation_with_claude_code(bench: &Bench, callbacks: &ReplyCallbacks) -> (String, Arc<Call>) {
    bench.fake.script(Script::says(claude_stream("Flyway, as decided.")));
    let text = bench
        .send(
            json!([
                { "role": "system", "content": "You are a helpful assistant." },
                { "role": "user", "content": "Which tool?" },
                { "role": "assistant", "content": "Flyway." },
                { "role": "user", "content": "Are you sure?" },
            ]),
            json!({ "provider": "claude-code", "model": "sonnet", "apiKey": "must-not-be-used" }),
            callbacks,
        )
        .await
        .unwrap();
    (text, bench.fake.calls()[0].clone())
}

#[tokio::test]
async fn send_message_claude_code_streams_the_reply_in_pieces_and_reports_usage() {
    let bench = Bench::on();
    let (mut callbacks, chunks) = watching();
    let usage = usage_seen(&mut callbacks);
    let (text, _) = a_conversation_with_claude_code(&bench, &callbacks).await;
    assert_eq!(text, "Flyway, as decided.");
    assert_eq!(chunks.lock().unwrap().concat(), "Flyway, as decided.");
    assert!(chunks.lock().unwrap().len() > 1, "the reply arrived in pieces");
    assert_eq!(*usage.lock().unwrap(), Some(json!({ "inTokens": 612, "outTokens": 4 })));
}

#[tokio::test]
async fn send_message_claude_code_is_started_in_the_workspace_without_tools_the_system_prompt_as_an_option() {
    let bench = Bench::on();
    let (callbacks, _) = watching();
    let (_, call) = a_conversation_with_claude_code(&bench, &callbacks).await;
    assert_eq!(call.program, bench.exe("claude"));
    // `Launch` has a program and its arguments, and nothing that could ask for a shell
    assert_eq!(call.cwd, Some(bench.workspace()));
    assert!(bench.workspace().is_dir());
    assert_eq!(call.arg_after("--system-prompt"), "You are a helpful assistant.");
    assert_eq!(call.arg_after("--tools"), "");
    assert!(!call.has("--add-dir"));
}

#[tokio::test]
async fn send_message_the_conversation_travels_on_standard_input_and_no_key_or_message_text_as_an_argument() {
    let bench = Bench::on();
    let (callbacks, _) = watching();
    let (_, call) = a_conversation_with_claude_code(&bench, &callbacks).await;
    // The conversation is the prompt; no key and no message text travels as an argument
    assert!(call.stdin().contains("User: Which tool?\n\nAssistant: Flyway."));
    assert!(call.stdin().ends_with("Are you sure?"));
    assert!(!call.args.join(" ").contains("Are you sure"));
    assert!(!call.args.iter().any(|arg| arg.contains("must-not-be-used")));
    assert!(!call.env.iter().any(|(_, value)| value.to_string_lossy().contains("must-not-be-used")));
}

#[tokio::test]
async fn send_message_the_folder_the_program_is_in_is_on_its_path() {
    let bench = Bench::on();
    let (callbacks, _) = watching();
    let (_, call) = a_conversation_with_claude_code(&bench, &callbacks).await;
    // The variable is spelled Path on Windows
    let (_, path) = call.env.iter().find(|(name, _)| name.to_string_lossy().eq_ignore_ascii_case("PATH")).unwrap();
    assert!(std::env::split_paths(path).any(|dir| dir == bench.bin));
}

#[tokio::test]
async fn send_message_claude_code_a_reply_that_was_not_streamed_is_still_delivered_once() {
    let bench = Bench::on();
    bench.fake.script(Script::says(line(json!({ "type": "result", "subtype": "success", "is_error": false, "result": "whole reply" }))));
    let (callbacks, chunks) = watching();
    assert_eq!(bench.send(hi(), json!({ "provider": "claude-code" }), &callbacks).await.unwrap(), "whole reply");
    assert_eq!(*chunks.lock().unwrap(), ["whole reply"]);
}

#[tokio::test]
async fn send_message_claude_code_blocks_of_text_are_set_apart_by_a_blank_line() {
    let bench = Bench::on();
    let (callbacks, _) = watching();
    // A reply over several turns of the program: each block of text begins with content_block_start
    let block_start =
        line(json!({ "type": "stream_event", "event": { "type": "content_block_start", "content_block": { "type": "text" } } }));
    bench.fake.script(Script::says(
        block_start.clone()
            + &text_delta("First.")
            + &block_start
            + &text_delta("Second.")
            + &line(json!({ "type": "result", "subtype": "success", "is_error": false, "result": "First.\n\nSecond." })),
    ));
    assert_eq!(bench.send(hi(), json!({ "provider": "claude-code" }), &callbacks).await.unwrap(), "First.\n\nSecond.");
}

#[tokio::test]
async fn send_message_output_cut_inside_a_line_or_inside_a_character_is_put_back_together() {
    let bench = Bench::on();
    let stream =
        (text_delta("héllo ") + &text_delta("wörld 😀") + "{\"type\":\"result\",\"subtype\":\"success\",\"result\":\"x\"}").into_bytes();
    // One byte at a time: every line and every character longer than a byte is cut
    bench.fake.script(Script::in_pieces(stream.iter().map(|byte| vec![*byte]).collect()));
    let (callbacks, chunks) = watching();
    assert_eq!(bench.send(hi(), json!({ "provider": "claude-code" }), &callbacks).await.unwrap(), "héllo wörld 😀");
    assert_eq!(*chunks.lock().unwrap(), ["héllo ", "wörld 😀"]);
}

// ---------------------------------------------------------------- Codex CLI

/// A turn of Codex CLI with reasoning and a reply in two messages, watched.
async fn a_turn_with_codex_cli(bench: &Bench, callbacks: &ReplyCallbacks) -> (String, Arc<Call>) {
    bench.fake.script(Script::says(
        line(json!({ "type": "thread.started", "thread_id": "t1" }))
            + &line(json!({ "type": "turn.started" }))
            + &line(json!({ "type": "item.completed", "item": { "id": "i1", "type": "reasoning", "text": "Thinking it over" } }))
            + &line(json!({ "type": "item.completed", "item": { "id": "i2", "type": "agent_message", "text": "First part." } }))
            + &line(json!({ "type": "item.completed", "item": { "id": "i3", "type": "agent_message", "text": "Second part." } }))
            + &line(json!({
                "type": "turn.completed",
                "usage": { "input_tokens": 100, "cached_input_tokens": 80, "output_tokens": 9, "reasoning_output_tokens": 0 },
            })),
    ));
    let text = bench
        .send(
            json!([{ "role": "system", "content": "Be brief." }, { "role": "user", "content": "Explain" }]),
            json!({ "provider": "codex-cli", "model": "" }),
            callbacks,
        )
        .await
        .unwrap();
    (text, bench.fake.calls()[0].clone())
}

#[tokio::test]
async fn send_message_codex_cli_whole_messages_are_set_apart_and_reasoning_and_usage_are_reported() {
    let bench = Bench::on();
    let (mut callbacks, chunks) = watching();
    let thinking = Heard::default();
    let thought = thinking.clone();
    callbacks.on_reasoning = Some(Arc::new(move |r: &str| thought.lock().unwrap().push(r.to_owned())));
    let usage = usage_seen(&mut callbacks);
    let (text, _) = a_turn_with_codex_cli(&bench, &callbacks).await;
    assert_eq!(text, "First part.\n\nSecond part.");
    assert_eq!(*chunks.lock().unwrap(), ["First part.", "\n\nSecond part."]);
    assert_eq!(*thinking.lock().unwrap(), ["Thinking it over\n"]);
    assert_eq!(*usage.lock().unwrap(), Some(json!({ "inTokens": 100, "outTokens": 9 })));
}

#[tokio::test]
async fn send_message_codex_cli_is_started_read_only_in_the_workspace_the_system_prompt_leading_the_prompt() {
    let bench = Bench::on();
    let (callbacks, _) = watching();
    let (_, call) = a_turn_with_codex_cli(&bench, &callbacks).await;
    assert_eq!(call.program, bench.exe("codex"));
    let workspace = bench.workspace().to_string_lossy().into_owned();
    assert_eq!(
        call.args,
        ["exec", "--json", "--skip-git-repo-check", "--sandbox", "read-only", "--ephemeral", "-C", workspace.as_str(), "-"]
    );
    assert_eq!(call.stdin(), "[Instructions for this conversation]\nBe brief.\n\nExplain");
}
