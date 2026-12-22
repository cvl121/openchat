//! Commands about what is on disk: settings, conversations, presets, uploads, and taking in
//! another data folder.

use super::dialogs::{extension_filter, save_dialog};
use super::{CommandResult, blocking};
use crate::state::AppState;
use crate::window;
use openchat_core::ASSISTANT_NAME;
use openchat_core::filenames::sanitize_filename;
use openchat_store::{ChatListEntry, ImportCounts, ImportedChat, LoadedChat, NewChat, Preset, SearchHit, UploadData, UploadInfo};
use serde_json::{Map, Value};
use std::path::Path;
use std::time::Duration;
use tauri::{AppHandle, Manager, State};

type Object = Map<String, Value>;

/// The last part of a path the page sent, whichever separator it used.
fn base_name(file: &str) -> &str {
    file.rsplit(['/', '\\']).next().unwrap_or(file)
}

/// What follows the last dot of a file name, without the dot (`""` where there is none).
fn extension(file: &str) -> &str {
    let name = base_name(file);
    match name.rfind('.') {
        Some(dot) if dot > 0 => &name[dot + 1..],
        _ => "",
    }
}

/// `name.jsonl` (in any case) as `name.<extension>`.
fn with_extension(file: &str, extension: &str) -> String {
    let name = base_name(file);
    let cut = name.len().checked_sub(".jsonl".len()).filter(|at| name.get(*at..).is_some_and(|tail| tail.eq_ignore_ascii_case(".jsonl")));
    let stem = cut.map_or(name, |at| &name[..at]);
    format!("{stem}.{extension}")
}

// ---------------------------------------------------------------- settings

/// Load the user's settings over the defaults.
#[tauri::command]
pub async fn settings_load(state: State<'_, AppState>) -> CommandResult<Object> {
    let store = state.store.clone();
    blocking(move || Ok::<_, openchat_core::Error>(store.load_settings())).await
}

/// Save the user's settings and apply the chosen window theme.
#[tauri::command]
pub async fn settings_save(app: AppHandle, state: State<'_, AppState>, settings: Object) -> CommandResult<bool> {
    let store = state.store.clone();
    let theme = settings.get("theme").and_then(Value::as_str).map(str::to_owned);
    let saved = blocking(move || store.save_settings(&settings)).await?;
    window::apply_theme(&app, theme.as_deref());
    Ok(saved)
}

/// Drop a key blob the key store can no longer decrypt (Settings offers this once
/// `apiKeysDecryptFailed` is set); resolves to the freshly loaded settings.
#[tauri::command]
pub async fn settings_discard_stored_keys(state: State<'_, AppState>) -> CommandResult<Object> {
    let store = state.store.clone();
    blocking(move || store.discard_stored_keys()).await
}

// ----------------------------------------------------------- conversations

// Every conversation is in chats/Assistant/. The folder is named here and
// nowhere on the page's side, so no request can read, write or search any
// other folder under chats/ (an older install may hold character chats
// there, and they are not this app's to touch).

/// List every conversation in `chats/Assistant/`.
#[tauri::command]
pub async fn chats_list(state: State<'_, AppState>) -> CommandResult<Vec<ChatListEntry>> {
    let store = state.store.clone();
    blocking(move || store.list_chats(ASSISTANT_NAME)).await
}

/// Create a new empty conversation in `chats/Assistant/`.
#[tauri::command]
pub async fn chats_create(state: State<'_, AppState>, user_name: Option<String>) -> CommandResult<NewChat> {
    let store = state.store.clone();
    blocking(move || store.create_chat(ASSISTANT_NAME, user_name.as_deref())).await
}

/// Load a conversation's header and messages.
#[tauri::command]
pub async fn chats_load(state: State<'_, AppState>, file: String) -> CommandResult<LoadedChat> {
    let store = state.store.clone();
    blocking(move || store.load_chat(ASSISTANT_NAME, &file)).await
}

/// Append one message line to a conversation file.
#[tauri::command]
pub async fn chats_append(state: State<'_, AppState>, file: String, message: Value) -> CommandResult<bool> {
    let store = state.store.clone();
    blocking(move || store.append_message(ASSISTANT_NAME, &file, &message)).await
}

/// Rewrite a conversation file with the given header and messages.
#[tauri::command]
pub async fn chats_rewrite(
    state: State<'_, AppState>,
    file: String,
    metadata: Option<Object>,
    messages: Vec<Value>,
) -> CommandResult<bool> {
    let store = state.store.clone();
    blocking(move || store.rewrite_chat(ASSISTANT_NAME, &file, &metadata.unwrap_or_default(), &messages)).await
}

/// Delete a conversation (to the system trash) and remove it from the recall index.
#[tauri::command]
pub async fn chats_delete(state: State<'_, AppState>, file: String) -> CommandResult<bool> {
    let store = state.store.clone();
    let memory = state.memory.clone();
    blocking(move || {
        let deleted = store.delete_chat(ASSISTANT_NAME, &file)?;
        // A deleted conversation must not be recalled again, not even once
        if let Err(err) = memory.forget_chat(&file) {
            eprintln!("[memory] could not forget {file}: {err}");
        }
        Ok::<_, openchat_core::Error>(deleted)
    })
    .await
}

/// Search messages across all conversations in `chats/Assistant/`.
#[tauri::command]
pub async fn chats_search(state: State<'_, AppState>, query: String) -> CommandResult<Vec<SearchHit>> {
    let store = state.store.clone();
    blocking(move || store.search_chats(&query, Some(ASSISTANT_NAME))).await
}

/// Import a conversation JSONL file picked by the user.
#[tauri::command]
pub async fn chats_import(state: State<'_, AppState>, source_path: String) -> CommandResult<ImportedChat> {
    let source = state.picked.minted_file(&source_path)?;
    let store = state.store.clone();
    blocking(move || store.import_chat_jsonl(ASSISTANT_NAME, &source)).await
}

/// Save a conversation somewhere the user picks, as Markdown or as the JSONL it is stored in.
#[tauri::command]
pub async fn chats_export(app: AppHandle, state: State<'_, AppState>, file: String, format: Option<String>) -> CommandResult<bool> {
    let markdown = format.as_deref() == Some("markdown");
    let extension = if markdown { "md" } else { "jsonl" };
    let Some(dest) = save_dialog(&app, &with_extension(&file, extension), None, &extension_filter(extension)).await else {
        return Ok(false);
    };
    let store = state.store.clone();
    blocking(move || {
        if markdown {
            store.export_chat_markdown(ASSISTANT_NAME, &file, &dest)
        } else {
            store.export_chat_jsonl(ASSISTANT_NAME, &file, &dest)
        }
    })
    .await
}

// ----------------------------------------------------------------- presets

/// List all saved generation-parameter presets.
#[tauri::command]
pub async fn presets_list(state: State<'_, AppState>) -> CommandResult<Vec<Preset>> {
    let store = state.store.clone();
    blocking(move || store.list_presets()).await
}

/// Save or overwrite a generation-parameter preset.
#[tauri::command]
pub async fn presets_save(state: State<'_, AppState>, preset: Object) -> CommandResult<bool> {
    let store = state.store.clone();
    blocking(move || store.save_preset(&preset)).await
}

/// Delete a saved preset by name.
#[tauri::command]
pub async fn presets_delete(state: State<'_, AppState>, name: String) -> CommandResult<bool> {
    let store = state.store.clone();
    blocking(move || store.delete_preset(&name)).await
}

/// Import a preset JSON file picked by the user.
#[tauri::command]
pub async fn presets_import(state: State<'_, AppState>, file_path: String) -> CommandResult<Preset> {
    let source = state.picked.minted_file(&file_path)?;
    let store = state.store.clone();
    blocking(move || store.import_preset(&source)).await
}

/// Export a preset to a JSON file chosen in a save dialog.
#[tauri::command]
pub async fn presets_export(app: AppHandle, state: State<'_, AppState>, name: String) -> CommandResult<bool> {
    let default_name = format!("{}.json", sanitize_filename(&name));
    let Some(dest) = save_dialog(&app, &default_name, None, &extension_filter("json")).await else { return Ok(false) };
    let store = state.store.clone();
    blocking(move || store.export_preset(&name, &dest)).await
}

// ----------------------------------------------------------------- uploads

// Uploads: what the user attached to a message, and images a model made

/// Copy a user-picked file into `uploads/`.
#[tauri::command]
pub async fn files_import_upload(state: State<'_, AppState>, source_path: String) -> CommandResult<UploadInfo> {
    let source = state.picked.minted_file(&source_path)?;
    let store = state.store.clone();
    blocking(move || store.import_upload(&source)).await
}

/// Decode a `data:` URL (pasted file or model-generated image) and save it in `uploads/`.
#[tauri::command]
pub async fn files_save_upload(state: State<'_, AppState>, name: String, data_url: String) -> CommandResult<UploadInfo> {
    let store = state.store.clone();
    blocking(move || store.save_upload_data(&name, &data_url)).await
}

/// Read an uploaded file back as text or base64 data for inclusion in a prompt.
#[tauri::command]
pub async fn files_read_upload(state: State<'_, AppState>, file: String) -> CommandResult<UploadData> {
    let store = state.store.clone();
    blocking(move || store.read_upload_data(&file)).await
}

/// Save an upload somewhere the user picks. The destination always comes from the save dialog,
/// never from the page, which would let a compromised one write anywhere on disk. Resolves to
/// where it went (nothing when the user cancels).
#[tauri::command]
pub async fn files_export_upload(app: AppHandle, state: State<'_, AppState>, file: String) -> CommandResult<Option<String>> {
    let downloads = app.path().download_dir().ok();
    let Some(dest) = save_dialog(&app, base_name(&file), downloads, &extension_filter(extension(&file))).await else { return Ok(None) };
    let store = state.store.clone();
    let written = dest.clone();
    blocking(move || store.export_upload(&file, &written)).await?;
    Ok(Some(Path::to_string_lossy(&dest).into_owned()))
}

// -------------------------------------------------------- another data folder

/// Import conversations, presets, uploads, and documents from another data folder picked by
/// the user.
#[tauri::command]
pub async fn misc_import_data_folder(state: State<'_, AppState>, dir: String) -> CommandResult<ImportCounts> {
    let source = state.picked.minted_dir(&dir)?;
    let store = state.store.clone();
    let memory = state.memory.clone();
    blocking(move || {
        let copied = store.import_data_folder(&source)?;
        // What came in is recalled from the next message on. Only where recall is
        // on: otherwise there is no index to bring up to date, and none is made.
        if store.load_settings().get("memory").and_then(|m| m.get("enabled")).and_then(Value::as_bool) == Some(true) {
            memory.schedule_sync(Duration::ZERO);
        }
        Ok::<_, openchat_core::Error>(copied)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_for_save_dialogs_come_from_the_file_name_alone() {
        assert_eq!(base_name("a/b/c.png"), "c.png");
        assert_eq!(base_name(r"a\b\c.png"), "c.png");
        assert_eq!(base_name("c.png"), "c.png");
        assert_eq!(extension("a/b.tar.GZ"), "GZ");
        assert_eq!(extension("noext"), "");
        assert_eq!(extension(".hidden"), "");
        assert_eq!(with_extension("2026-01-01 Chat.jsonl", "md"), "2026-01-01 Chat.md");
        assert_eq!(with_extension("Chat.JSONL", "jsonl"), "Chat.jsonl");
        assert_eq!(with_extension("../../etc/passwd", "md"), "passwd.md");
        assert_eq!(with_extension("日本.jsonl", "md"), "日本.md");
    }
}
