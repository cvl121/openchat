//! Commands about recall: the local index over conversations and the document library
//! (`openchat-memory`). The index trails the files by design; a search brings it up to date
//! first (`Memory::recall`), so that it never works on a message the user has deleted.

use super::{CommandResult, blocking};
use crate::state::AppState;
use openchat_memory::{DocumentInfo, Hit, SearchOptions, Status};
use serde::Serialize;
use serde_json::Value;
use tauri::State;

/// Bring the index up to date and search it for passages relevant to the query in `options`.
#[tauri::command]
pub async fn memory_search(state: State<'_, AppState>, options: Option<Value>) -> CommandResult<Vec<Hit>> {
    let memory = state.memory.clone();
    let options = SearchOptions::from_json(&options.unwrap_or(Value::Null));
    blocking(move || memory.recall(&options)).await
}

/// Counts and state of the recall index.
#[tauri::command]
pub async fn memory_status(state: State<'_, AppState>) -> CommandResult<Status> {
    let memory = state.memory.clone();
    blocking(move || memory.status()).await
}

/// Catch the recall index up with files on disk and return the updated status.
#[tauri::command]
pub async fn memory_sync(state: State<'_, AppState>) -> CommandResult<Status> {
    let memory = state.memory.clone();
    blocking(move || {
        memory.sync_index()?;
        memory.status()
    })
    .await
}

/// Drop and rebuild the recall index from scratch.
#[tauri::command]
pub async fn memory_rebuild(state: State<'_, AppState>) -> CommandResult<Status> {
    let memory = state.memory.clone();
    blocking(move || memory.rebuild_index()).await
}

/// List every document currently in the library.
#[tauri::command]
pub async fn memory_list_documents(state: State<'_, AppState>) -> CommandResult<Vec<DocumentInfo>> {
    let memory = state.memory.clone();
    blocking(move || memory.list_documents()).await
}

/// File extensions accepted when adding documents to the library.
#[tauri::command]
pub fn memory_document_extensions() -> Vec<String> {
    openchat_memory::document_extensions()
}

/// Which of the picked files were taken into the library, and why the others were not.
#[derive(Serialize)]
pub struct AddedDocuments {
    added: Vec<String>,
    failed: Vec<String>,
}

/// Copy user-picked files into the document library and index them. Every path must have been
/// minted by a file dialog.
#[tauri::command]
pub async fn memory_add_documents(state: State<'_, AppState>, paths: Option<Value>) -> CommandResult<AddedDocuments> {
    // Each path is one the user picked, or it is refused
    let picked: Vec<_> = paths
        .as_ref()
        .and_then(Value::as_array)
        .map(|paths| paths.iter().map(|path| state.picked.minted_file(path.as_str().unwrap_or_default())).collect())
        .unwrap_or_default();
    let memory = state.memory.clone();
    blocking(move || {
        let mut result = AddedDocuments { added: Vec::new(), failed: Vec::new() };
        for path in picked {
            match path.and_then(|path| memory.add_document(&path)) {
                Ok(document) => result.added.push(document.file),
                Err(err) => result.failed.push(err.to_string()),
            }
        }
        Ok::<_, openchat_core::Error>(result)
    })
    .await
}

/// Remove a document from the library and forget its passages from the index.
#[tauri::command]
pub async fn memory_remove_document(state: State<'_, AppState>, file: String) -> CommandResult<bool> {
    let memory = state.memory.clone();
    blocking(move || memory.remove_document(&file)).await
}
