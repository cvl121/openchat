//! Tests that start a real program: a shell script of the test's own, installed under the
//! name of an agent. POSIX only by nature (a script is a program there; on Windows only an
//! .exe is one, and the tests have none). The scripts name what they run by its full path:
//! the PATH a program is given is the folders that were searched, which here is the test's
//! own.

use crate::support::{Bench, alone, failed, hi, watching, write_program};
use openchat_agents::{SendError, claude_code_args};
use openchat_core::{CancellationToken, ReplyCallbacks};
use serde_json::json;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

#[tokio::test]
#[allow(clippy::await_holding_lock)] // on purpose, see `alone`
async fn a_real_program_is_given_the_prompt_on_standard_input_and_its_reply_is_read() {
    let bench = Bench::on();
    let _alone = alone();
    write_program(
        &bench.bin,
        "claude",
        r#"#!/bin/sh
if [ "$1" = "--version" ]; then echo "9.9.9 (stand-in)"; echo "more"; exit 0; fi
prompt=$(/bin/cat)
echo "a warning on standard error" >&2
printf '{"type":"result","subtype":"success","is_error":false,"result":"%s|%s|%s"}\n' "$prompt" "$(pwd -P)" "$#"
"#,
    );
    let agents = bench.starting_for_real();
    let text = agents
        .send_message(
            hi().as_array().unwrap(),
            &json!({ "provider": "claude-code" }),
            &ReplyCallbacks::default(),
            &CancellationToken::new(),
        )
        .await
        .unwrap();
    let parts: Vec<&str> = text.split('|').collect();
    assert_eq!(parts[0], "hi", "{text}");
    assert_eq!(Path::new(parts[1]), std::fs::canonicalize(bench.workspace()).unwrap());
    // Every option arrived as an argument of its own, the empty one (--tools "") included
    assert_eq!(parts[2], claude_code_args("", "", &[]).len().to_string());
    assert_eq!(agents.status().await.agents["claude-code"].version, "9.9.9 (stand-in)");
}

#[tokio::test]
#[allow(clippy::await_holding_lock)] // on purpose, see `alone`
async fn a_real_program_that_fails_says_why() {
    let bench = Bench::on();
    let _alone = alone();
    write_program(&bench.bin, "codex", "#!/bin/sh\necho 'error: 401 Unauthorized' >&2\nexit 3\n");
    let agents = bench.starting_for_real();
    let result = agents
        .send_message(hi().as_array().unwrap(), &json!({ "provider": "codex-cli" }), &ReplyCallbacks::default(), &CancellationToken::new())
        .await;
    let message = failed(result);
    assert!(message.starts_with("Codex CLI: error: 401 Unauthorized"), "{message}");
    assert!(message.contains("run “codex login” in a terminal"), "{message}");
    // Without a word on standard error, the exit code is what there is to say
    write_program(&bench.bin, "codex", "#!/bin/sh\nexit 3\n");
    let result = agents
        .send_message(hi().as_array().unwrap(), &json!({ "provider": "codex-cli" }), &ReplyCallbacks::default(), &CancellationToken::new())
        .await;
    assert_eq!(failed(result), "Codex CLI: exit code 3");
}

#[tokio::test]
#[allow(clippy::await_holding_lock)] // on purpose, see `alone`
async fn a_real_program_that_is_stopped_is_ended() {
    let bench = Bench::on();
    let _alone = alone();
    // `exec`: the sleep is the program itself, so ending the program ends it
    write_program(&bench.bin, "claude", "#!/bin/sh\necho $$ > pid\nexec /bin/sleep 30\n");
    let agents = Arc::new(bench.starting_for_real());
    let cancel = CancellationToken::new();
    let pending = {
        let (agents, cancel) = (agents.clone(), cancel.clone());
        tokio::spawn(async move {
            let (callbacks, _) = watching();
            agents.send_message(hi().as_array().unwrap(), &json!({ "provider": "claude-code" }), &callbacks, &cancel).await
        })
    };
    let pid_file = bench.workspace().join("pid");
    let pid = loop {
        match std::fs::read_to_string(&pid_file) {
            Ok(pid) if pid.ends_with('\n') => break pid.trim().to_owned(),
            _ => tokio::time::sleep(Duration::from_millis(10)).await,
        }
    };
    let running = || std::process::Command::new("kill").args(["-0", &pid]).stderr(std::process::Stdio::null()).status().unwrap().success();
    assert!(running());
    cancel.cancel();
    assert_eq!(pending.await.unwrap(), Err(SendError::Stopped));
    // It was asked to end, and did (well within the grace period)
    let asked = std::time::Instant::now();
    while running() {
        assert!(asked.elapsed() < Duration::from_secs(2), "the program is still running");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    // A non-exec child process spawned inside the agent's process group is also terminated cleanly
    write_program(&bench.bin, "claude", "#!/bin/sh\n/bin/sleep 30 &\nchild=$!\necho $child > child_pid\nwait $child\n");
    let cancel_tree = CancellationToken::new();
    let pending_tree = {
        let (agents, cancel) = (agents.clone(), cancel_tree.clone());
        tokio::spawn(async move {
            let (callbacks, _) = watching();
            agents.send_message(hi().as_array().unwrap(), &json!({ "provider": "claude-code" }), &callbacks, &cancel).await
        })
    };
    let child_pid_file = bench.workspace().join("child_pid");
    let child_pid = loop {
        match std::fs::read_to_string(&child_pid_file) {
            Ok(pid) if pid.ends_with('\n') => break pid.trim().to_owned(),
            _ => tokio::time::sleep(Duration::from_millis(10)).await,
        }
    };
    let child_running = || {
        std::process::Command::new("kill").args(["-0", &child_pid]).stderr(std::process::Stdio::null()).status().unwrap().success()
    };
    assert!(child_running());
    cancel_tree.cancel();
    assert_eq!(pending_tree.await.unwrap(), Err(SendError::Stopped));
    let asked_tree = std::time::Instant::now();
    while child_running() {
        assert!(asked_tree.elapsed() < Duration::from_secs(2), "grandchild process was orphaned");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}
