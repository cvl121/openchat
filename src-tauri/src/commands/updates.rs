//! Commands about in-app updates: thin wrappers over [`crate::updates`].

use super::CommandResult;
use crate::state::AppState;
use crate::updates;
use openchat_core::updates::{Update, check_for_update};
use openchat_core::{Error, t};
use tauri::{AppHandle, State};

/// Manual update check (Settings → General). Deliberately ignores the skipped version: an
/// explicit check always reports what is newest.
#[tauri::command]
pub async fn updates_check(app: AppHandle, state: State<'_, AppState>) -> CommandResult<Option<Update>> {
    let version = app.package_info().version.to_string();
    Ok(check_for_update(state.fetch.as_ref(), &version, "").await?)
}

/// Whether this build can install an update itself (`false` when running unpackaged or from a
/// `.deb`: the banner links to the release page instead).
#[tauri::command]
pub fn updates_supported() -> bool {
    updates::is_supported()
}

/// Download the latest release's update, emitting `updates:progress` as bytes arrive.
#[tauri::command]
pub async fn updates_download(app: AppHandle) -> CommandResult<()> {
    Ok(updates::download(&app).await?)
}

/// Put the downloaded update in place and restart into the new version.
#[tauri::command]
pub async fn updates_install(app: AppHandle, state: State<'_, AppState>) -> CommandResult<()> {
    if state.downloaded_update.lock().unwrap().is_none() {
        return Err(Error::new(t("errors.noUpdatePending")).into());
    }
    // Neither `update.install` on Windows nor `app.restart()` runs `RunEvent::Exit`, so flush
    // pending settings and conversation writes and stop agents/memory before applying.
    crate::window::flush_page(&app).await;
    let store = state.store.clone();
    let _ = tauri::async_runtime::spawn_blocking(move || store.flush_chat_writes(openchat_store::QUIT_FLUSH)).await;
    state.agents.kill_all();
    state.memory.close();
    if !updates::apply_downloaded(&app)? {
        return Err(Error::new(t("errors.noUpdatePending")).into());
    }
    app.restart()
}
