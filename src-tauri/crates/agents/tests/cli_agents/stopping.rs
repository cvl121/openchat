//! Stopping: by the caller, by the wait a one-shot request is given, and when the app quits.
//!
//! Where a test's clock is paused (`start_paused`), time is the test's own: the seconds of
//! grace and the minutes of waiting pass at once.

use crate::support::{Bench, Heard, Script, claude_stream, failed, hi, started, text_delta, watching};
use openchat_agents::{KILL_GRACE, QUIET_TIMEOUT, SendError, Signal};
use openchat_core::{CancellationToken, ReplyCallbacks, t};
use serde_json::json;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

#[tokio::test]
async fn send_message_stopping_kills_the_program_and_is_not_a_failure_of_its_own() {
    let bench = Bench::on();
    bench.fake.script(Script::says(text_delta("partial")).hangs());
    let cancel = CancellationToken::new();
    let chunks = Heard::default();
    let (heard, stop) = (chunks.clone(), cancel.clone());
    // The request is stopped from inside the callback that is given the first piece
    let callbacks = ReplyCallbacks {
        on_chunk: Some(Arc::new(move |chunk: &str| {
            heard.lock().unwrap().push(chunk.to_owned());
            stop.cancel();
        })),
        ..Default::default()
    };
    let result = bench.agents.send_message(hi().as_array().unwrap(), &json!({ "provider": "claude-code" }), &callbacks, &cancel).await;
    assert_eq!(result, Err(SendError::Stopped));
    assert!(result.unwrap_err().is_stopped());
    assert_eq!(*chunks.lock().unwrap(), ["partial"]);
    assert!(bench.fake.calls()[0].child.killed());
}

#[tokio::test]
async fn send_message_a_request_that_was_stopped_before_it_began_starts_nothing() {
    let bench = Bench::on();
    let already = CancellationToken::new();
    already.cancel();
    let result = bench
        .agents
        .send_message(hi().as_array().unwrap(), &json!({ "provider": "claude-code" }), &ReplyCallbacks::default(), &already)
        .await;
    assert_eq!(result, Err(SendError::Stopped));
    assert_eq!(bench.fake.calls().len(), 0, "a request that was stopped before it began starts nothing");
}

#[tokio::test(start_paused = true)]
async fn send_message_a_stopped_request_is_over_at_once_even_when_the_program_does_not_exit() {
    let bench = Bench::on();
    bench.fake.script(Script::silent().hangs());
    bench.fake.deaf.store(true, Ordering::SeqCst); // deaf to being told to stop
    let (callbacks, chunks) = watching();
    let cancel = CancellationToken::new();
    let pending = {
        let (agents, cancel) = (bench.agents.clone(), cancel.clone());
        tokio::spawn(async move {
            agents.send_message(hi().as_array().unwrap(), &json!({ "provider": "claude-code" }), &callbacks, &cancel).await
        })
    };
    let call = started(&bench.fake, 1).await;
    cancel.cancel();
    assert_eq!(pending.await.unwrap(), Err(SendError::Stopped));
    assert_eq!(call.child.signals(), [Signal::Term]);
    // What it still says is nobody's reply
    call.child.write_stdout(claude_stream("too late"));
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert!(chunks.lock().unwrap().is_empty());
    // And it is not left running
    tokio::time::sleep(Duration::from_millis(3100)).await;
    assert_eq!(call.child.signals(), [Signal::Term, Signal::Kill]);
}

#[tokio::test(start_paused = true)]
async fn send_message_a_one_shot_request_that_produces_nothing_for_too_long_is_given_up() {
    let bench = Bench::on();
    bench.fake.script(Script::says(text_delta("so far")).hangs());
    let began = tokio::time::Instant::now();
    let message = failed(bench.ask(hi(), json!({ "provider": "claude-code" })).await);
    assert_eq!(message, format!("Claude Code: {}", t!("errors.agentTimeout")));
    assert_eq!(began.elapsed(), QUIET_TIMEOUT);
    assert!(bench.fake.calls()[0].child.killed());
}

#[tokio::test(start_paused = true)]
async fn send_message_a_watched_request_waits_for_as_long_as_its_caller_does() {
    let bench = Bench::on();
    bench.fake.script(Script::says(text_delta("so far")).hangs());
    // Somebody is watching: the wait is theirs to end
    let (callbacks, chunks) = watching();
    let cancel = CancellationToken::new();
    let pending = {
        let (agents, cancel) = (bench.agents.clone(), cancel.clone());
        tokio::spawn(async move {
            agents.send_message(hi().as_array().unwrap(), &json!({ "provider": "claude-code" }), &callbacks, &cancel).await
        })
    };
    tokio::time::sleep(QUIET_TIMEOUT * 10).await;
    assert!(!pending.is_finished());
    assert_eq!(*chunks.lock().unwrap(), ["so far"]);
    cancel.cancel();
    assert_eq!(pending.await.unwrap(), Err(SendError::Stopped));
}

#[tokio::test(start_paused = true)]
async fn kill_all_stops_every_running_program_and_ends_the_hard_way_what_does_not_listen() {
    let bench = Bench::on();
    bench.fake.script(Script::silent().hangs());
    let ask = |provider: &'static str| {
        let agents = bench.agents.clone();
        tokio::spawn(async move {
            let (callbacks, _) = watching();
            agents.send_message(hi().as_array().unwrap(), &json!({ "provider": provider }), &callbacks, &CancellationToken::new()).await
        })
    };
    let listening = ask("claude-code");
    let first = started(&bench.fake, 1).await;
    bench.fake.deaf.store(true, Ordering::SeqCst);
    let deaf = ask("codex-cli");
    let second = started(&bench.fake, 2).await;
    // Both have been handed the prompt and are "running"
    while first.stdin.lock().unwrap().is_none() || second.stdin.lock().unwrap().is_none() {
        tokio::task::yield_now().await;
    }

    bench.agents.kill_all();
    assert_eq!(first.child.signals(), [Signal::Term]);
    assert_eq!(second.child.signals(), [Signal::Term]);
    // The one that listened is over, and says how
    assert_eq!(failed(listening.await.unwrap()), "Claude Code: signal SIGTERM");
    tokio::time::sleep(KILL_GRACE + Duration::from_millis(100)).await;
    assert_eq!(second.child.signals(), [Signal::Term, Signal::Kill]);
    assert!(!deaf.is_finished());
    deaf.abort();
    // Nothing is left to stop
    bench.agents.kill_all();
    assert_eq!(second.child.signals(), [Signal::Term, Signal::Kill]);
}
