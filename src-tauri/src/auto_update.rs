//! In-app update, fed by the same GitHub Releases the check in
//! openchat_core::updates reads. Finding out that there is an update stays
//! with that lightweight check (it respects the skipped version); this takes
//! over once the user says yes in the banner: download with progress, then
//! install and restart.
//!
//! Not supported when running unpackaged (a development build) or from a
//! package the updater cannot replace (the Linux .deb): the page links to
//! the release page instead.

use crate::state::AppState;
use openchat_core::{Error, Result, t};
use std::sync::atomic::{AtomicU64, Ordering};
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_updater::UpdaterExt;

pub fn is_supported() -> bool {
    if cfg!(debug_assertions) {
        return false;
    }
    // An AppImage replaces itself (it is started with this variable set); a
    // .deb install has nothing the updater may write to
    if cfg!(target_os = "linux") {
        return std::env::var_os("APPIMAGE").is_some();
    }
    true
}

fn failed(err: impl std::fmt::Display) -> Error {
    Error::new(err.to_string())
}

/// Download the latest release's update. Resolves when it is fully
/// downloaded and its signature checked; `install` then applies it. The page
/// gets `updates:progress` with whole percentages as the bytes arrive.
pub async fn download(app: &AppHandle) -> Result<()> {
    let update = app.updater().map_err(failed)?.check().await.map_err(failed)?;
    let Some(update) = update else { return Err(Error::new(t("errors.noUpdatePending"))) };
    let received = AtomicU64::new(0);
    let last = AtomicU64::new(u64::MAX);
    let handle = app.clone();
    let bytes = update
        .download(
            move |chunk, total| {
                let so_far = received.fetch_add(chunk as u64, Ordering::Relaxed) + chunk as u64;
                let Some(total) = total.filter(|total| *total > 0) else { return };
                let percent = (so_far * 100 / total).min(100);
                if last.swap(percent, Ordering::Relaxed) != percent {
                    let _ = handle.emit("updates:progress", percent);
                }
            },
            || {},
        )
        .await
        .map_err(failed)?;
    *app.state::<AppState>().downloaded_update.lock().unwrap() = Some((update, bytes));
    Ok(())
}

/// Put the downloaded update in place. False when there is none.
pub fn apply_downloaded(app: &AppHandle) -> Result<bool> {
    let Some((update, bytes)) = app.state::<AppState>().downloaded_update.lock().unwrap().take() else { return Ok(false) };
    update.install(bytes).map_err(failed)?;
    Ok(true)
}
