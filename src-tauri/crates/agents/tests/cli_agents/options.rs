//! What a program is started with: the two functions that hold the whole list of options
//! (`claude_code_args`, `codex_cli_args`), and what keeps text from the page from ever being
//! read as one.
//!
//! These tests pin the lists. A change to an option changes a test here, on purpose.

use crate::support::{Bench, Script, after, claude_stream, failed, has, hi, messages, strings, watching};
use openchat_agents::{InvocationOptions, MAX_SYSTEM_ARG_CHARS, claude_code_args, codex_cli_args, invocation_for};
use openchat_core::shared::cli_agents;
use serde_json::json;

#[test]
fn claude_code_args_no_tools_unless_folders_are_named_then_only_the_reading_ones_inside_those_folders() {
    let plain = claude_code_args("sonnet", "Be brief", &[]);
    assert_eq!(plain[..5], ["-p", "--output-format", "stream-json", "--include-partial-messages", "--verbose"]);
    assert_eq!(after(&plain, "--tools"), "");
    assert!(!has(&plain, "--add-dir"));
    assert_eq!(after(&plain, "--system-prompt"), "Be brief");
    assert_eq!(after(&plain, "--model"), "sonnet");

    let reading = claude_code_args("", "", &strings(&["/data/documents", "/data/chats/Assistant"]));
    assert_eq!(after(&reading, "--tools"), "Read,Glob,Grep");
    let at = reading.iter().position(|arg| arg == "--add-dir").unwrap();
    assert_eq!(reading[at + 1..at + 3], ["/data/documents", "/data/chats/Assistant"]);
    assert!(!has(&reading, "--model") && !has(&reading, "--system-prompt"));
}

#[test]
fn claude_code_args_always_restricted_never_asking_never_widened() {
    for args in [claude_code_args("", "", &[]), claude_code_args("", "", &strings(&["/x"]))] {
        for flag in ["--restricted", "--safe-mode", "--strict-mcp-config", "--no-session-persistence", "--disable-slash-commands"] {
            assert!(has(&args, flag), "{flag}");
        }
        assert_eq!(after(&args, "--permission-prompts"), "none");
        let joined = args.join(" ");
        for never in ["dangerously", "bypassPermissions", "acceptEdits", "Bash", "Write", "Edit", "--bare"] {
            assert!(!joined.contains(never), "{never} in {joined}");
        }
    }
}

#[test]
fn claude_code_args_the_whole_list_in_order() {
    assert_eq!(
        claude_code_args("sonnet", "Be brief", &strings(&["/data/documents", "/data/uploads"])),
        [
            "-p",
            "--output-format",
            "stream-json",
            "--include-partial-messages",
            "--verbose",
            "--tools",
            "Read,Glob,Grep",
            "--add-dir",
            "/data/documents",
            "/data/uploads",
            "--restricted",
            "--safe-mode",
            "--strict-mcp-config",
            "--permission-prompts",
            "none",
            "--no-session-persistence",
            "--disable-slash-commands",
            "--system-prompt",
            "Be brief",
            "--model",
            "sonnet",
        ]
    );
    assert_eq!(
        claude_code_args("", "", &[]),
        [
            "-p",
            "--output-format",
            "stream-json",
            "--include-partial-messages",
            "--verbose",
            "--tools",
            "",
            "--restricted",
            "--safe-mode",
            "--strict-mcp-config",
            "--permission-prompts",
            "none",
            "--no-session-persistence",
            "--disable-slash-commands",
        ]
    );
}

#[test]
fn codex_cli_args_exec_read_only_nothing_saved_the_prompt_from_standard_input() {
    let args = codex_cli_args("gpt-x", "/data/agent-workspace");
    assert_eq!(
        args,
        [
            "exec",
            "--json",
            "--skip-git-repo-check",
            "--sandbox",
            "read-only",
            "--ephemeral",
            "-C",
            "/data/agent-workspace",
            "-m",
            "gpt-x",
            "-"
        ]
    );
    assert_eq!(codex_cli_args("", ""), ["exec", "--json", "--skip-git-repo-check", "--sandbox", "read-only", "--ephemeral", "-"]);
    let joined = codex_cli_args("", "").join(" ");
    for never in ["danger", "workspace-write", "approve"] {
        assert!(!joined.contains(never), "{never} in {joined}");
    }
}

#[test]
fn invocation_for_has_a_program_for_every_id_of_the_table_and_for_no_other() {
    let conversation = messages(hi());
    let options = InvocationOptions { messages: &conversation, ..Default::default() };
    for id in cli_agents().keys() {
        assert!(invocation_for(id, &options).is_some(), "{id} is in the table and has no arm in invocation_for");
    }
    assert!(invocation_for("openai", &options).is_none());
    assert!(invocation_for("", &options).is_none());
}

#[test]
fn invocation_for_a_system_prompt_that_begins_with_a_dash_travels_in_the_prompt_not_as_an_option_value() {
    let conversation = messages(json!([
        { "role": "system", "content": "- Be brief" },
        { "role": "user", "content": "Hi" },
    ]));
    let invocation = invocation_for("claude-code", &InvocationOptions { messages: &conversation, ..Default::default() }).unwrap();
    assert!(!has(&invocation.args, "--system-prompt"), "leading-dash system prompt must not be passed as an option value");
    assert!(invocation.prompt.contains("[Instructions for this conversation]\n- Be brief"));
}

#[tokio::test]
async fn send_message_claude_code_a_long_system_prompt_travels_in_the_prompt_not_as_an_argument() {
    let bench = Bench::on();
    bench.fake.script(Script::says(claude_stream("ok")));
    let long = "x".repeat(MAX_SYSTEM_ARG_CHARS + 1);
    bench
        .ask(json!([{ "role": "system", "content": long }, { "role": "user", "content": "hi" }]), json!({ "provider": "claude-code" }))
        .await
        .unwrap();
    let calls = bench.fake.calls();
    assert!(!calls[0].has("--system-prompt"));
    assert!(calls[0].stdin().starts_with(&format!("[Instructions for this conversation]\n{long}\n\nhi")));
}

#[tokio::test]
async fn send_message_a_model_name_that_could_be_read_as_an_option_is_refused_before_anything_is_started() {
    let bench = Bench::on();
    let (callbacks, _) = watching();
    let message =
        failed(bench.send(hi(), json!({ "provider": "claude-code", "model": "--dangerously-skip-permissions" }), &callbacks).await);
    assert!(message.contains("invalid model name"), "{message}");
    assert_eq!(bench.fake.calls().len(), 0);
}
