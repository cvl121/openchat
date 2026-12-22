//! A reply that did not come: what the user is shown, in the program's words where it said
//! something.

use crate::support::{Bench, Script, failed, hi, line, text_delta, watching};
use openchat_agents::SendError;
use serde_json::json;

#[test]
fn send_error_a_stopped_request_can_be_told_from_a_failure_and_both_are_an_error_the_app_can_show() {
    assert!(SendError::Stopped.is_stopped());
    assert!(!SendError::Failed("x".into()).is_stopped());
    assert_eq!(openchat_core::Error::from(SendError::Stopped).message(), "The request was stopped");
    assert_eq!(openchat_core::Error::from(SendError::Failed("Codex CLI: no".into())).message(), "Codex CLI: no");
    assert_eq!(SendError::Failed("Codex CLI: no".into()).to_string(), "Codex CLI: no");
}

#[tokio::test]
async fn send_message_an_error_the_program_reports_reaches_the_user_with_how_to_sign_in_when_that_is_the_trouble() {
    let bench = Bench::on();
    bench.fake.script(
        Script::says(line(
            json!({ "type": "result", "subtype": "success", "is_error": true, "result": "Invalid API key · Please run /login" }),
        ))
        .exits(1),
    );
    let message = failed(bench.ask(hi(), json!({ "provider": "claude-code" })).await);
    assert!(message.starts_with("Claude Code: Invalid API key · Please run /login"), "{message}");
    assert!(message.contains("run “claude” in a terminal"), "{message}");
}

#[tokio::test]
async fn send_message_a_bad_exit_is_explained_by_what_the_program_wrote_to_standard_error() {
    let bench = Bench::on();
    bench.fake.script(Script::silent().complains("error: unexpected argument --ephemeral\n").exits(2));
    let message = failed(bench.ask(hi(), json!({ "provider": "codex-cli" })).await);
    assert_eq!(message, "Codex CLI: error: unexpected argument --ephemeral");
}

#[tokio::test]
async fn send_message_a_program_that_ends_well_without_a_reply_is_a_failure() {
    let bench = Bench::on();
    bench.fake.script(Script::silent());
    let message = failed(bench.ask(hi(), json!({ "provider": "codex-cli" })).await);
    assert!(message.contains("Codex CLI: the program ended without a reply"), "{message}");
}

#[tokio::test]
async fn send_message_a_bad_exit_after_part_of_a_reply_is_a_failure_not_a_reply_cut_short() {
    let bench = Bench::on();
    let (callbacks, _) = watching();
    bench.fake.script(Script::says(text_delta("Half")).complains("boom").exits(1));
    assert!(failed(bench.send(hi(), json!({ "provider": "claude-code" }), &callbacks).await).contains("boom"));
}

#[tokio::test]
async fn send_message_codex_cli_an_error_the_program_recovered_from_does_not_cost_the_reply_one_it_did_not_is_reported() {
    let bench = Bench::on();
    let reconnecting = line(json!({ "type": "error", "message": "Reconnecting... 1/5 (stream disconnected before completion)" }));
    let answer = line(json!({ "type": "item.completed", "item": { "type": "agent_message", "text": "The full answer." } }));
    let ask = || async {
        let (callbacks, _) = watching();
        bench.send(hi(), json!({ "provider": "codex-cli", "model": "" }), &callbacks).await
    };
    bench.fake.script(Script::says(
        reconnecting.clone() + &answer + &line(json!({ "type": "turn.completed", "usage": { "input_tokens": 1, "output_tokens": 1 } })),
    ));
    assert_eq!(ask().await.unwrap(), "The full answer.");
    // The turn never completed
    bench.fake.script(Script::says(answer.clone() + &reconnecting).exits(1));
    assert!(failed(ask().await).contains("Reconnecting"));
    // It completed with nothing to show for it: the error is the explanation
    bench.fake.script(Script::says(reconnecting.clone() + &line(json!({ "type": "turn.completed" }))));
    assert!(failed(ask().await).contains("Reconnecting"));
}

#[tokio::test]
async fn send_message_only_the_end_of_a_long_complaint_is_shown_and_no_character_is_cut() {
    let bench = Bench::on();
    // Far more than is kept, in a script whose characters are three bytes each
    let complaint = format!("{}the cause", "語".repeat(20_000));
    bench.fake.script(Script::silent().complains(&complaint).exits(1));
    let message = failed(bench.ask(hi(), json!({ "provider": "codex-cli" })).await);
    let shown = message.strip_prefix("Codex CLI: ").unwrap();
    assert_eq!(shown.chars().count(), 600);
    assert!(shown.ends_with("語語the cause"));
    assert!(!shown.contains('\u{fffd}'));
}
