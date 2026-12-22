//! Updates: finding out that there is a newer version, and installing it. Everything the app
//! does about updates starts here; the commands the page calls (`commands/updates.rs`) are thin
//! wrappers over this module.
//!
//! The two halves use two different mechanisms, on purpose:
//!
//! - **Finding out** is `openchat_core::updates::check_for_update`: one request to GitHub's API
//!   for the latest release, compared with the running version. It is cheap, knows the version
//!   the user chose to skip, and works in every build. [`start_daily_checks`] runs it once a
//!   day and tells the page with the event `updates:available`; the page shows a banner. The
//!   command `updates_check` runs it when the user asks.
//! - **Downloading and installing** is Tauri's updater plugin, once the user says yes in the
//!   banner: [`download`], then [`apply_downloaded`]. The plugin reads `latest.json` from the
//!   latest published release (the address is in `tauri.conf.json`), downloads the update for
//!   this platform, and accepts it only if its signature matches the public key in
//!   `tauri.conf.json`.
//!
//! Installing is not possible in every build ([`is_supported`]). Where it is not, the banner
//! links to the release's page instead.
//!
//! An update that was downloaded but not restarted into is still put in place when the app
//! exits (`lib.rs`, `shutdown`), so the next start is the new version.

use crate::events;
use crate::state::AppState;
use openchat_core::updates::check_for_update;
use openchat_core::{Error, Result, t};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_updater::UpdaterExt;

/// How long after startup the first check runs: the window is up and the first conversation
/// shown before the app makes a request of its own.
const FIRST_CHECK_AFTER: Duration = Duration::from_secs(10);

/// The time between two checks.
const CHECK_EVERY: Duration = Duration::from_secs(24 * 60 * 60);

/// Check for a newer release shortly after startup and then once a day, for as long as the app
/// runs, and tell the page of one (`updates:available`).
///
/// Each round reads the settings afresh: the check is skipped while `updateCheck` is off, and a
/// release the user chose to skip (`skippedUpdateVersion`) is not reported. A check that fails
/// (offline, rate-limited) says nothing; the next round tries again, and the user can always
/// check from Settings → General.
pub fn start_daily_checks(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(FIRST_CHECK_AFTER).await;
        loop {
            let state = app.state::<AppState>();
            let store = state.store.clone();
            let settings = tauri::async_runtime::spawn_blocking(move || store.load_settings()).await.unwrap_or_default();
            if settings.get("updateCheck") != Some(&serde_json::Value::Bool(false)) {
                let skipped = settings.get("skippedUpdateVersion").and_then(|v| v.as_str()).unwrap_or_default();
                let version = app.package_info().version.to_string();
                // A failure: try again at the next interval
                if let Ok(Some(update)) = check_for_update(state.fetch.as_ref(), &version, skipped).await {
                    let _ = app.emit(events::UPDATES_AVAILABLE, update);
                }
            }
            tokio::time::sleep(CHECK_EVERY).await;
        }
    });
}

/// Whether this build can install an update itself. Not a development build (it is not
/// packaged: there is nothing to replace), and on Linux only an AppImage, which replaces its
/// own file; a `.deb` install is owned by the package manager.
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

/// An updater failure as the app's error, with the updater's own text.
fn failed(err: impl std::fmt::Display) -> Error {
    Error::new(err.to_string())
}

/// Download the latest release's update for this platform. Returns when it is fully
/// downloaded and its signature checked; it is then kept in `AppState::downloaded_update`
/// until [`apply_downloaded`] puts it in place. While the bytes arrive the page gets
/// `updates:progress` with whole percentages.
///
/// Fails with the message of `errors.noUpdatePending` when the updater finds nothing newer,
/// and with the updater's own text when the download or the signature check fails.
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
                    let _ = handle.emit(events::UPDATES_PROGRESS, percent);
                }
            },
            || {},
        )
        .await
        .map_err(failed)?;
    *app.state::<AppState>().downloaded_update.lock().unwrap() = Some((update, bytes));
    Ok(())
}

/// Put the downloaded update in place: the next start is the new version. `Ok(false)` when
/// nothing has been downloaded. The caller restarts the app, or is on its way out anyway.
pub fn apply_downloaded(app: &AppHandle) -> Result<bool> {
    let Some((update, bytes)) = app.state::<AppState>().downloaded_update.lock().unwrap().take() else { return Ok(false) };
    update.install(bytes).map_err(failed)?;
    Ok(true)
}
