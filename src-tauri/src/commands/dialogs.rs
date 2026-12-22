//! Native file and folder dialogs. The two open commands here are the only place in a shipped
//! build where a path is minted (`picked_paths.rs`), and [`save_dialog`] is where commands
//! that write outside the data folder get their destination.

use super::CommandResult;
use crate::state::AppState;
use crate::window::main_window;
use serde::Deserialize;
use std::path::PathBuf;
use tauri::{AppHandle, State};
use tauri_plugin_dialog::{DialogExt, FileDialogBuilder, FilePath};

/// One entry in a file dialog's type filter list.
#[derive(Deserialize)]
pub struct FileFilter {
    /// Human-readable label shown for the filter.
    #[serde(default)]
    name: String,
    /// File extensions without leading dots (e.g. `["json"]`).
    #[serde(default)]
    extensions: Vec<String>,
}

/// Options accepted by [`dialog_open_file`].
#[derive(Deserialize, Default)]
pub struct OpenFileOptions {
    /// Whether the user may select more than one file.
    #[serde(default)]
    multi: bool,
    /// Allowed file types.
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

/// Let the user pick one or more files, minting every returned path so follow-up commands may
/// read it.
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
        state.picked.mint_file(path);
    }
    Ok(paths.iter().map(|p| text(p)).collect())
}

/// Let the user pick a folder, minting the returned path so a data-folder import may read it.
#[tauri::command]
pub async fn dialog_open_directory(app: AppHandle, state: State<'_, AppState>) -> CommandResult<Option<String>> {
    let (done, answer) = tokio::sync::oneshot::channel();
    file_dialog(&app, &[]).pick_folder(move |path| {
        let _ = done.send(path);
    });
    let Some(folder) = answer.await.ok().flatten().and_then(picked) else { return Ok(None) };
    state.picked.mint_dir(&folder);
    Ok(Some(text(&folder)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_save_dialog_filter_is_the_files_extension() {
        assert!(extension_filter("").is_empty());
        let filters = extension_filter("jsonl");
        assert_eq!((filters[0].name.as_str(), filters[0].extensions.as_slice()), ("JSONL", ["jsonl".to_owned()].as_slice()));
    }
}
