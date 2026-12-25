//! The data-access switch: what each program is given when the user has allowed it to read
//! the app's data, and when not.

use crate::support::{Bench, Script, after, claude_stream, hi, line};
use openchat_agents::data_access_note;
use openchat_core::ASSISTANT_NAME;
use serde_json::json;
use std::path::PathBuf;

fn text(path: PathBuf) -> String {
    path.to_string_lossy().into_owned()
}

/// A bench whose data folder has all three folders a program may read, and `user/`.
fn bench_with_data() -> (Bench, PathBuf, [String; 3]) {
    let bench = Bench::on();
    let root = bench.data.root().to_path_buf();
    std::fs::create_dir_all(root.join("documents")).unwrap();
    std::fs::create_dir_all(root.join("chats").join(ASSISTANT_NAME)).unwrap();
    let dirs = [text(root.join("documents")), text(root.join("chats").join(ASSISTANT_NAME)), text(root.join("uploads"))];
    (bench, root, dirs)
}

/// What Claude Code is started with for a short conversation that has a system message.
async fn claude_code_args_for(bench: &Bench) -> Vec<String> {
    bench.fake.script(Script::says(claude_stream("ok")));
    bench
        .ask(json!([{ "role": "system", "content": "S" }, { "role": "user", "content": "hi" }]), json!({ "provider": "claude-code" }))
        .await
        .unwrap();
    bench.fake.calls().last().unwrap().args.clone()
}

#[tokio::test]
async fn send_message_claude_code_with_data_access_it_may_read_the_documents_the_conversations_and_their_attachments() {
    let (bench, _, dirs) = bench_with_data();
    bench.switch(true, true);
    let args = claude_code_args_for(&bench).await;
    assert_eq!(after(&args, "--tools"), "Read,Glob,Grep");
    // Exactly these three: the option after the last of them is the next flag
    let at = args.iter().position(|arg| arg == "--add-dir").unwrap();
    assert_eq!(args[at + 1..at + 4], dirs);
    assert_eq!(args[at + 4], "--restricted");
}

#[tokio::test]
async fn send_message_claude_code_with_data_access_it_is_never_handed_the_settings_or_the_whole_data_folder() {
    let (bench, root, _) = bench_with_data();
    bench.switch(true, true);
    let args = claude_code_args_for(&bench).await;
    // The settings (and with them the API keys) are in user/: never handed over
    assert!(root.join("user").exists());
    assert!(!args.iter().any(|arg| *arg == text(root.join("user")) || *arg == text(root.clone())));
    assert!(!after(&args, "--system-prompt").contains(&text(root.join("user"))));
}

#[tokio::test]
async fn send_message_claude_code_with_data_access_it_is_told_where_the_folders_are() {
    let (bench, _, dirs) = bench_with_data();
    bench.switch(true, true);
    let args = claude_code_args_for(&bench).await;
    let system = after(&args, "--system-prompt");
    assert!(system.starts_with("S\n\nYou may read (never change)"));
    for dir in &dirs {
        assert!(system.contains(dir.as_str()));
    }
}

#[tokio::test]
async fn send_message_claude_code_without_data_access_it_has_no_tools_no_folders_and_no_word_about_them() {
    let (bench, _, _) = bench_with_data();
    bench.fake.script(Script::says(claude_stream("ok")));
    bench.ask(hi(), json!({ "provider": "claude-code" })).await.unwrap();
    let calls = bench.fake.calls();
    assert_eq!(calls[0].arg_after("--tools"), "");
    assert!(!calls[0].has("--add-dir") && !calls[0].has("--system-prompt"));
}

#[tokio::test]
async fn send_message_claude_code_switching_data_access_off_again_takes_the_folders_away() {
    let (bench, _, _) = bench_with_data();
    bench.switch(true, true);
    claude_code_args_for(&bench).await;
    bench.switch(true, false);
    bench.ask(hi(), json!({ "provider": "claude-code" })).await.unwrap();
    let calls = bench.fake.calls();
    assert_eq!(calls[1].arg_after("--tools"), "");
    assert!(!calls[1].has("--add-dir") && !calls[1].has("--system-prompt"));
}

/// Codex CLI takes no list of folders: the switch changes what it is told, in its prompt, and
/// not one of its options. (`src/data_access.rs` says what that means for what it can read.)
#[tokio::test]
async fn send_message_codex_cli_with_data_access_it_is_told_where_the_folders_are_and_its_options_stay_the_same() {
    let (bench, root, dirs) = bench_with_data();
    let workspace = bench.workspace().to_string_lossy().into_owned();
    let options = ["exec", "--json", "--skip-git-repo-check", "--sandbox", "read-only", "--ephemeral", "-C", workspace.as_str(), "-"];
    let turn = line(json!({ "type": "item.completed", "item": { "type": "agent_message", "text": "ok" } }))
        + &line(json!({ "type": "turn.completed", "usage": { "input_tokens": 1, "output_tokens": 1 } }));
    bench.fake.script(Script::says(turn));

    bench.ask(hi(), json!({ "provider": "codex-cli" })).await.unwrap();
    bench.switch(true, true);
    bench.ask(hi(), json!({ "provider": "codex-cli" })).await.unwrap();
    let calls = bench.fake.calls();
    let (without, with) = (&calls[0], &calls[1]);

    assert_eq!(without.args, options);
    assert_eq!(without.stdin(), "hi");
    assert_eq!(with.args, options);
    let prompt = with.stdin();
    assert!(prompt.starts_with("[Instructions for this conversation]\nYou may read (never change)"), "{prompt}");
    for dir in &dirs {
        assert!(prompt.contains(dir.as_str()));
    }
    assert!(prompt.ends_with("\n\nhi"));
    // It is not told about user/, and no argument names it or the data folder
    assert!(!prompt.contains(&text(root.join("user"))));
    assert!(!with.args.iter().any(|arg| *arg == text(root.join("user")) || *arg == text(root.clone())));
}

#[tokio::test]
async fn send_message_with_no_data_access_flag_suppresses_tools_and_folders_even_when_switch_is_on() {
    let (bench, _, _) = bench_with_data();
    bench.switch(true, true);
    bench.fake.script(Script::says(claude_stream("Title")));
    bench.ask(hi(), json!({ "provider": "claude-code", "noDataAccess": true })).await.unwrap();
    let call = bench.fake.calls().last().unwrap().clone();
    assert_eq!(call.arg_after("--tools"), "");
    assert!(!call.has("--add-dir") && !call.has("--system-prompt"));
}

#[test]
fn data_access_note_says_nothing_where_there_is_no_folder_to_name() {
    assert_eq!(data_access_note(&[]), "");
}
