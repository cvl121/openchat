//! Commands for the command-line agents (Claude Code, Codex CLI): inspecting which programs
//! are installed and changing the two switches.
//!
//! The page can ask for the switches to be turned on; the answer comes from the user, in a
//! native confirmation dialog the page cannot draw or click.

use super::CommandResult;
use crate::state::AppState;
use crate::window::main_window;
use openchat_agents::Question;
use openchat_core::t;
use serde_json::Value;
use tauri::{AppHandle, State};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};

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

/// Current switch states and which supported command-line agent programs were found on disk.
#[tauri::command]
pub async fn agents_status(state: State<'_, AppState>) -> CommandResult<openchat_agents::Status> {
    Ok(state.agents.status().await)
}

/// Apply a requested change to the command-line agent switches, prompting the user natively
/// before turning either switch on.
#[tauri::command]
pub async fn agents_configure(app: AppHandle, state: State<'_, AppState>, next: Value) -> CommandResult<openchat_agents::SwitchState> {
    let data_dir = state.data.root().to_string_lossy().into_owned();
    Ok(state.agents.configure(&next, |question| confirm(app.clone(), question, data_dir.clone())).await?)
}
