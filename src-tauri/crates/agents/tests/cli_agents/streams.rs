//! How each program's output stream is read: one line in, the events it stands for out
//! (`read_claude_code_line`, `read_codex_cli_line`).

use openchat_agents::{AgentEvent, read_claude_code_line, read_codex_cli_line};
use serde_json::{Value, json};

fn text(text: &str) -> AgentEvent {
    AgentEvent::Text { text: text.to_owned(), whole: false }
}

// -------------------------------------------------------------- Claude Code

#[test]
fn read_claude_code_line_text_and_thinking_are_events_as_they_come() {
    let delta = |d: Value| json!({ "type": "stream_event", "event": { "type": "content_block_delta", "delta": d } }).to_string();
    assert_eq!(read_claude_code_line(&delta(json!({ "type": "text_delta", "text": "po" }))), [text("po")]);
    assert_eq!(read_claude_code_line(&delta(json!({ "type": "thinking_delta", "thinking": "hm" }))), [AgentEvent::Reasoning("hm".into())]);
}

#[test]
fn read_claude_code_line_lines_that_say_nothing_the_app_shows_are_no_event() {
    assert_eq!(read_claude_code_line(&json!({ "type": "stream_event", "event": { "type": "message_stop" } }).to_string()), []);
    assert_eq!(read_claude_code_line(&json!({ "type": "system", "subtype": "init" }).to_string()), []);
    // The finished message repeats what the pieces already delivered
    assert_eq!(
        read_claude_code_line(&json!({ "type": "assistant", "message": { "content": [{ "type": "text", "text": "pong" }] } }).to_string()),
        []
    );
}

#[test]
fn read_claude_code_line_the_result_gives_usage_with_cached_input_counted_and_the_whole_reply() {
    assert_eq!(
        read_claude_code_line(
            &json!({
                "type": "result",
                "subtype": "success",
                "is_error": false,
                "result": "pong",
                "usage": { "input_tokens": 2, "cache_creation_input_tokens": 602, "cache_read_input_tokens": 0, "output_tokens": 4 },
            })
            .to_string()
        ),
        [AgentEvent::Usage(json!({ "inTokens": 604, "outTokens": 4 })), AgentEvent::Final("pong".into())]
    );
}

#[test]
fn read_claude_code_line_a_reply_cut_at_the_token_limit_has_the_finish_reason_length() {
    assert_eq!(
        read_claude_code_line(&json!({ "type": "result", "subtype": "success", "result": "cut", "stop_reason": "max_tokens" }).to_string()),
        [AgentEvent::FinishReason("length".into()), AgentEvent::Final("cut".into())]
    );
}

#[test]
fn read_claude_code_line_an_error_result_is_an_error() {
    assert_eq!(
        read_claude_code_line(
            &json!({ "type": "result", "subtype": "success", "is_error": true, "result": "Invalid API key · Please run /login" })
                .to_string()
        ),
        [AgentEvent::Error("Invalid API key · Please run /login".into())]
    );
    assert_eq!(
        read_claude_code_line(&json!({ "type": "result", "subtype": "error_max_turns" }).to_string()),
        [AgentEvent::Error("Claude Code stopped: error_max_turns".into())]
    );
    let exec_err = json!({
        "type": "result",
        "subtype": "error_during_execution",
        "is_error": true,
        "errors": ["Not logged in · Please run /login"],
    });
    assert_eq!(read_claude_code_line(&exec_err.to_string()), [AgentEvent::Error("Not logged in · Please run /login".into())]);
}

#[test]
fn read_claude_code_line_what_is_not_a_whole_json_object_is_no_event() {
    assert_eq!(read_claude_code_line(""), []);
    assert_eq!(read_claude_code_line("warning: something on stdout"), []);
    assert_eq!(read_claude_code_line("{\"type\":\"stream_event\",\"event\":"), []);
}

// ---------------------------------------------------------------- Codex CLI

#[test]
fn read_codex_cli_line_the_start_of_a_thread_a_turn_or_an_item_is_no_event() {
    assert_eq!(read_codex_cli_line(r#"{"type":"thread.started","thread_id":"0199a213"}"#), []);
    assert_eq!(read_codex_cli_line(r#"{"type":"turn.started"}"#), []);
    assert_eq!(
        read_codex_cli_line(
            r#"{"type":"item.started","item":{"id":"item_1","type":"command_execution","command":"bash -lc ls","status":"in_progress"}}"#
        ),
        []
    );
}

#[test]
fn read_codex_cli_line_a_message_arrives_whole_and_reasoning_as_a_line_of_its_own() {
    assert_eq!(
        read_codex_cli_line(r#"{"type":"item.completed","item":{"id":"item_3","type":"agent_message","text":"Repo contains docs."}}"#),
        [AgentEvent::Text { text: "Repo contains docs.".into(), whole: true }]
    );
    assert_eq!(
        read_codex_cli_line(r#"{"type":"item.completed","item":{"id":"item_2","type":"reasoning","text":"Looking"}}"#),
        [AgentEvent::Reasoning("Looking\n".into())]
    );
}

#[test]
fn read_codex_cli_line_a_completed_turn_gives_usage_and_says_that_the_turn_ended_well() {
    assert_eq!(
        read_codex_cli_line(
            r#"{"type":"turn.completed","usage":{"input_tokens":24763,"cached_input_tokens":24448,"output_tokens":122,"reasoning_output_tokens":0}}"#
        ),
        [AgentEvent::Usage(json!({ "inTokens": 24763, "outTokens": 122 })), AgentEvent::Completed]
    );
    assert_eq!(read_codex_cli_line(r#"{"type":"turn.completed"}"#), [AgentEvent::Completed]);
}

#[test]
fn read_codex_cli_line_a_failed_turn_and_an_error_are_errors_in_the_programs_words() {
    assert_eq!(
        read_codex_cli_line(r#"{"type":"turn.failed","error":{"message":"usage limit reached"}}"#),
        [AgentEvent::Error("usage limit reached".into())]
    );
    assert_eq!(read_codex_cli_line(r#"{"type":"error","message":"not logged in"}"#), [AgentEvent::Error("not logged in".into())]);
}
