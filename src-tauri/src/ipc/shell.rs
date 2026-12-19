//! Commands about the app itself: language, dialogs, links, updates, closing.

use super::CommandResult;
use crate::state::AppState;
use crate::window::main_window;
use crate::{auto_update, menu};
use openchat_core::i18n::set_locale;
use openchat_core::updates::{Update, check_for_update};
use openchat_core::{Error, t};
use serde::Deserialize;
use std::path::PathBuf;
use tauri::{AppHandle, State};
use tauri_plugin_dialog::{DialogExt, FileDialogBuilder, FilePath};

// -------------------------------------------------------------- language

/// The page resolves the UI language (the setting, else the system's) at
/// startup and whenever the setting changes; the menu and this side's
/// messages follow it.
#[tauri::command]
pub fn i18n_set_locale(app: AppHandle, code: String) {
    set_locale(&code);
    menu::install(&app);
}

// --------------------------------------------------------------- dialogs

#[derive(Deserialize)]
pub struct FileFilter {
    #[serde(default)]
    name: String,
    #[serde(default)]
    extensions: Vec<String>,
}

#[derive(Deserialize, Default)]
pub struct OpenFileOptions {
    #[serde(default)]
    multi: bool,
    #[serde(default)]
    filters: Vec<FileFilter>,
}

/// A file dialog over the app's window, with the page's filters.
pub fn file_dialog(app: &AppHandle, filters: &[FileFilter]) -> FileDialogBuilder<tauri::Wry> {
    let mut dialog = app.dialog().file();
    if let Some(window) = main_window(app) {
        dialog = dialog.set_parent(&window);
    }
    // macOS has one list of allowed types, not a choice of filters: "all
    // files" among them means no restriction
    let any = |filter: &FileFilter| filter.extensions.iter().any(|e| e == "*");
    if cfg!(target_os = "macos") && filters.iter().any(any) {
        return dialog;
    }
    for filter in filters.iter().filter(|f| !f.extensions.is_empty()) {
        let extensions: Vec<&str> = filter.extensions.iter().map(String::as_str).collect();
        dialog = dialog.add_filter(&filter.name, &extensions);
    }
    dialog
}

fn picked(path: FilePath) -> Option<PathBuf> {
    path.into_path().ok()
}

fn text(path: &std::path::Path) -> String {
    path.to_string_lossy().into_owned()
}

/// Ask where to save a file. `None` when the user cancels.
pub async fn save_dialog(app: &AppHandle, default_name: &str, directory: Option<PathBuf>, filters: &[FileFilter]) -> Option<PathBuf> {
    let mut dialog = file_dialog(app, filters).set_file_name(default_name);
    if let Some(directory) = directory {
        dialog = dialog.set_directory(directory);
    }
    let (done, answer) = tokio::sync::oneshot::channel();
    dialog.save_file(move |path| {
        let _ = done.send(path);
    });
    answer.await.ok().flatten().and_then(picked)
}

/// One filter for a save dialog: files of this extension.
pub fn extension_filter(extension: &str) -> Vec<FileFilter> {
    if extension.is_empty() {
        return Vec::new();
    }
    vec![FileFilter { name: extension.to_uppercase(), extensions: vec![extension.to_owned()] }]
}

#[tauri::command]
pub async fn dialog_open_file(app: AppHandle, state: State<'_, AppState>, options: Option<OpenFileOptions>) -> CommandResult<Vec<String>> {
    let options = options.unwrap_or_default();
    let dialog = file_dialog(&app, &options.filters);
    let (done, answer) = tokio::sync::oneshot::channel();
    if options.multi {
        dialog.pick_files(move |paths| {
            let _ = done.send(paths.unwrap_or_default());
        });
    } else {
        dialog.pick_file(move |path| {
            let _ = done.send(path.into_iter().collect());
        });
    }
    let paths: Vec<PathBuf> = answer.await.unwrap_or_default().into_iter().filter_map(picked).collect();
    for path in &paths {
        state.mint_file(path);
    }
    Ok(paths.iter().map(|p| text(p)).collect())
}

#[tauri::command]
pub async fn dialog_open_directory(app: AppHandle, state: State<'_, AppState>) -> CommandResult<Option<String>> {
    let (done, answer) = tokio::sync::oneshot::channel();
    file_dialog(&app, &[]).pick_folder(move |path| {
        let _ = done.send(path);
    });
    let Some(folder) = answer.await.ok().flatten().and_then(picked) else { return Ok(None) };
    state.mint_dir(&folder);
    Ok(Some(text(&folder)))
}

// ------------------------------------------------------------------ misc

fn is_web_address(url: &str) -> bool {
    url.starts_with("http://") || url.starts_with("https://")
}

#[tauri::command]
pub fn misc_open_external(url: String) -> CommandResult<()> {
    if !is_web_address(&url) {
        return Err(Error::new(t("errors.httpOnly")).into());
    }
    Ok(open::that_detached(&url)?)
}

#[tauri::command]
pub fn misc_data_dir(state: State<'_, AppState>) -> String {
    text(state.data.root())
}

#[tauri::command]
pub fn misc_app_version(app: AppHandle) -> String {
    app.package_info().version.to_string()
}

/// Put text on the clipboard (a message, a code block, a conversation as text).
#[tauri::command]
pub fn misc_copy_text(text: String) -> CommandResult<()> {
    arboard::Clipboard::new()?.set_text(text)?;
    Ok(())
}

/// A right-click on a link in the page: its menu (Copy Link).
#[tauri::command]
pub fn context_menu_link(app: AppHandle, url: String) -> CommandResult<()> {
    if is_web_address(&url) {
        menu::popup_link_menu(&app, url)?;
    }
    Ok(())
}

/// The page has written what it had pending: the window may close (window.rs).
#[tauri::command]
pub fn app_ready_to_close(state: State<'_, AppState>) {
    if let Some(done) = state.page_flushed.lock().unwrap().take() {
        let _ = done.send(());
    }
}

// --------------------------------------------------------------- updates

/// Manual update check (Settings → General). Deliberately ignores the
/// skipped version: an explicit check always reports what is newest.
#[tauri::command]
pub async fn updates_check(app: AppHandle, state: State<'_, AppState>) -> CommandResult<Option<Update>> {
    let version = app.package_info().version.to_string();
    Ok(check_for_update(state.fetch.as_ref(), &version, "").await?)
}

/// False when running unpackaged or from a .deb: the banner links to the release page instead.
#[tauri::command]
pub fn updates_supported() -> bool {
    auto_update::is_supported()
}

#[tauri::command]
pub async fn updates_download(app: AppHandle) -> CommandResult<()> {
    Ok(auto_update::download(&app).await?)
}

/// Put the downloaded update in place and start the new version.
#[tauri::command]
pub async fn updates_install(app: AppHandle, state: State<'_, AppState>) -> CommandResult<()> {
    // The app is about to be replaced: what is being written lands first
    // (for a bounded time, so a stuck write cannot block the update)
    let store = state.store.clone();
    let _ = tauri::async_runtime::spawn_blocking(move || store.flush_chat_writes(openchat_store::QUIT_FLUSH)).await;
    if !auto_update::apply_downloaded(&app)? {
        return Err(Error::new(t("errors.noUpdatePending")).into());
    }
    app.restart()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_web_addresses_are_opened() {
        assert!(is_web_address("https://example.com/a"));
        assert!(is_web_address("http://example.com"));
        for refused in [
            "file:///etc/passwd",
            "javascript:alert(1)",
            "ftp://x",
            "HTTPS://example.com",
            " https://x",
            "",
            "tavern://data/x",
            "x-apple.systempreferences:",
        ] {
            assert!(!is_web_address(refused), "{refused}");
        }
    }

    #[test]
    fn a_save_dialog_filter_is_the_files_extension() {
        assert!(extension_filter("").is_empty());
        let filters = extension_filter("jsonl");
        assert_eq!((filters[0].name.as_str(), filters[0].extensions.as_slice()), ("JSONL", ["jsonl".to_owned()].as_slice()));
    }
}
