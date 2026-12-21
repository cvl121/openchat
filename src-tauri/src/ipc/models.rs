//! Commands about models: asking for a reply (streamed, or in one piece),
//! stopping one, listing models, testing a connection; and the command-line
//! agents' switches.
//!
//! A reply comes from a provider's API (openchat-llm) or from a command-line
//! agent the user installed (openchat-agents). Both answer the same calls;
//! which one is asked goes by the provider id in the request's configuration.

use super::CommandResult;
use crate::state::AppState;
use crate::window::main_window;
use openchat_agents::Question;
use openchat_core::shared::is_cli_agent;
use openchat_core::{CancellationToken, ReplyCallbacks, t};
use serde::Serialize;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::{AppHandle, Emitter, State};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
use tokio::sync::Notify;

/// Tokens can arrive far faster than the page paints: they reach it in one
/// message per this long, not one per token.
const BATCH: Duration = Duration::from_millis(16);

fn for_agent(config: &Value) -> bool {
    config.get("provider").and_then(Value::as_str).is_some_and(is_cli_agent)
}

/// A reply from whichever backend the configuration names: the text, or the
/// message of what went wrong and whether it was the caller's own stop.
async fn reply(
    state: &AppState,
    messages: &[Value],
    config: &Value,
    callbacks: &ReplyCallbacks,
    cancel: &CancellationToken,
) -> Result<String, (String, bool)> {
    if for_agent(config) {
        state.agents.send_message(messages, config, callbacks, cancel).await.map_err(|err| (err.message().to_owned(), err.is_stopped()))
    } else {
        state.llm.send_message(messages, config, callbacks, cancel).await.map_err(|err| (err.to_string(), err.is_stopped()))
    }
}

/// A request under way, registered under its id so that `llm_stop` can end
/// it; the registration goes when this does.
struct Tracked<'a> {
    state: &'a AppState,
    id: String,
    cancel: CancellationToken,
}

impl Drop for Tracked<'_> {
    fn drop(&mut self) {
        self.state.requests.lock().unwrap().remove(&self.id);
    }
}

/// Register a request under `id`. Refuses an id that is already in use: a
/// second request under it would leave the first one unstoppable.
fn track<'a>(state: &'a AppState, id: Option<&str>, channel: &str) -> Result<Tracked<'a>, String> {
    let Some(id) = id.filter(|id| !id.is_empty()) else { return Err(format!("{channel} requires a string requestId")) };
    let mut requests = state.requests.lock().unwrap();
    if requests.contains_key(id) {
        return Err(format!("{channel}: request {id} is already active"));
    }
    let cancel = CancellationToken::new();
    requests.insert(id.to_owned(), cancel.clone());
    Ok(Tracked { state, id: id.to_owned(), cancel })
}

/// Text waiting to go to the page.
#[derive(Default)]
struct Pending {
    text: String,
    reasoning: String,
}

/// How `llm_send` ended. `streamed` says whether the request was taken on at
/// all: only then is an `llm:done` or `llm:error` event on its way to the
/// page (bridge.js waits for it). `ok` is true for a reply and for a request
/// the user stopped: that is a normal end, not a failure.
#[derive(Serialize)]
pub struct SendOutcome {
    streamed: bool,
    ok: bool,
    error: Option<String>,
}

/// A reply, streamed to the page as `llm:chunk` / `llm:reasoning` /
/// `llm:image` events and closed by `llm:done` or `llm:error`.
#[tauri::command]
pub async fn llm_send(
    app: AppHandle,
    state: State<'_, AppState>,
    request_id: Value,
    messages: Vec<Value>,
    config: Value,
) -> CommandResult<SendOutcome> {
    let tracked = match track(&state, request_id.as_str(), "llm:send") {
        Ok(tracked) => tracked,
        Err(error) => return Ok(SendOutcome { streamed: false, ok: false, error: Some(error) }),
    };
    let id = tracked.id.clone();

    let pending = Arc::new(Mutex::new(Pending::default()));
    let arrived = Arc::new(Notify::new());
    let flush = {
        let (app, id, pending) = (app.clone(), id.clone(), pending.clone());
        move || {
            let Pending { text, reasoning } = std::mem::take(&mut *pending.lock().unwrap());
            if !reasoning.is_empty() {
                let _ = app.emit("llm:reasoning", json!({ "requestId": id, "text": reasoning }));
            }
            if !text.is_empty() {
                let _ = app.emit("llm:chunk", json!({ "requestId": id, "text": text }));
            }
        }
    };
    let flusher = tauri::async_runtime::spawn({
        let (arrived, flush) = (arrived.clone(), flush.clone());
        async move {
            loop {
                arrived.notified().await;
                tokio::time::sleep(BATCH).await;
                flush();
            }
        }
    });

    let finish_reason = Arc::new(Mutex::new(None::<String>));
    let usage = Arc::new(Mutex::new(None::<Value>));
    let callbacks = ReplyCallbacks {
        on_chunk: Some(Arc::new({
            let (pending, arrived) = (pending.clone(), arrived.clone());
            move |text: &str| {
                pending.lock().unwrap().text.push_str(text);
                arrived.notify_one();
            }
        })),
        on_reasoning: Some(Arc::new({
            let (pending, arrived) = (pending.clone(), arrived.clone());
            move |text: &str| {
                pending.lock().unwrap().reasoning.push_str(text);
                arrived.notify_one();
            }
        })),
        on_image: Some(Arc::new({
            let (app, id) = (app.clone(), id.clone());
            move |data_url: &str| {
                let _ = app.emit("llm:image", json!({ "requestId": id, "dataURL": data_url }));
            }
        })),
        on_finish_reason: Some(Arc::new({
            let finish_reason = finish_reason.clone();
            move |reason: &str| *finish_reason.lock().unwrap() = Some(reason.to_owned())
        })),
        on_usage: Some(Arc::new({
            let usage = usage.clone();
            move |value: &Value| *usage.lock().unwrap() = Some(value.clone())
        })),
    };

    let result = reply(&state, &messages, &config, &callbacks, &tracked.cancel).await;

    // What is still waiting goes out before the closing event, and nothing after it
    flusher.abort();
    let _ = flusher.await;
    flush();
    match result {
        Ok(text) => {
            let finish_reason = finish_reason.lock().unwrap().take();
            let usage = usage.lock().unwrap().take();
            let _ = app.emit("llm:done", json!({ "requestId": id, "text": text, "finishReason": finish_reason, "usage": usage }));
            Ok(SendOutcome { streamed: true, ok: true, error: None })
        }
        Err((error, stopped)) => {
            let aborted = stopped || tracked.cancel.is_cancelled();
            let _ = app.emit("llm:error", json!({ "requestId": id, "error": error, "aborted": aborted }));
            // A stop by the user is a normal outcome, not a failure
            Ok(SendOutcome { streamed: true, ok: aborted, error: Some(error) })
        }
    }
}

#[tauri::command]
pub fn llm_stop(state: State<'_, AppState>, request_id: Value) -> bool {
    if let Some(cancel) = request_id.as_str().and_then(|id| state.requests.lock().unwrap().get(id).cloned()) {
        cancel.cancel();
    }
    true
}

/// A reply in one piece (a title, a summary, a background task); the backend
/// bounds how long it may take. The caller may pass its own requestId so
/// that llm_stop can cancel it like a stream; without one the request simply
/// runs to its end.
#[tauri::command]
pub async fn llm_complete(
    state: State<'_, AppState>,
    messages: Vec<Value>,
    config: Value,
    request_id: Option<String>,
) -> CommandResult<String> {
    let id = request_id.unwrap_or_else(|| format!("complete-{}", uuid::Uuid::new_v4()));
    let tracked = track(&state, Some(&id), "llm:complete")?;
    let mut config = config;
    if let Some(object) = config.as_object_mut() {
        let params = object.entry("params").or_insert_with(|| json!({}));
        if !params.is_object() {
            *params = json!({});
        }
        params["stream_response"] = Value::Bool(false);
    }
    reply(&state, &messages, &config, &ReplyCallbacks::default(), &tracked.cancel).await.map_err(|(error, _)| error.into())
}

#[tauri::command]
pub async fn llm_models(state: State<'_, AppState>, config: Value) -> CommandResult<Value> {
    if for_agent(&config) {
        return Ok(serde_json::to_value(state.agents.list_models(&config))?);
    }
    Ok(serde_json::to_value(state.llm.list_models(&config).await?)?)
}

#[tauri::command]
pub async fn llm_test(state: State<'_, AppState>, config: Value) -> CommandResult<Value> {
    if for_agent(&config) {
        return Ok(serde_json::to_value(state.agents.test_connection(&config).await?)?);
    }
    Ok(serde_json::to_value(state.llm.test_connection(&config).await?)?)
}

/// A command-line agent runs on the user's own account with its maker: no balance to ask for.
#[tauri::command]
pub async fn llm_credits(state: State<'_, AppState>, config: Value) -> CommandResult<Value> {
    if for_agent(&config) {
        return Ok(Value::Null);
    }
    Ok(state.llm.get_credits(&config).await?)
}

// ------------------------------------------------------ command-line agents

// The page can ask for the agents to be switched on; the answer comes from
// the user, in a dialog the page cannot draw or click.

async fn confirm(app: AppHandle, question: Question, data_dir: String) -> bool {
    let (title, detail) = match question {
        Question::Enable => (t("agents.confirmEnableTitle"), t!("agents.confirmEnableDetail", dir = data_dir)),
        Question::DataAccess => (t("agents.confirmDataTitle"), t!("agents.confirmDataDetail", dir = data_dir)),
    };
    let mut dialog = app
        .dialog()
        .message(detail)
        .title(title)
        .kind(MessageDialogKind::Warning)
        .buttons(MessageDialogButtons::OkCancelCustom(t("agents.confirmAllow"), t("common.cancel")));
    if let Some(window) = main_window(&app) {
        dialog = dialog.parent(&window);
    }
    let (done, answer) = tokio::sync::oneshot::channel();
    dialog.show(move |allowed| {
        let _ = done.send(allowed);
    });
    answer.await.unwrap_or(false)
}

#[tauri::command]
pub async fn agents_status(state: State<'_, AppState>) -> CommandResult<openchat_agents::Status> {
    Ok(state.agents.status().await)
}

#[tauri::command]
pub async fn agents_configure(app: AppHandle, state: State<'_, AppState>, next: Value) -> CommandResult<openchat_agents::SwitchState> {
    let data_dir = state.data.root().to_string_lossy().into_owned();
    Ok(state.agents.configure(&next, |question| confirm(app.clone(), question, data_dir.clone())).await?)
}
