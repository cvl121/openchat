//! Browser sign-in for OpenRouter: resolves to the API key it issues. The authorization
//! address is built on the Rust side (`openchat-auth`), never taken from the page.

use super::CommandResult;
use crate::state::AppState;
use crate::window::show_main_window;
use openchat_auth::SIGN_IN_TIMEOUT;
use tauri::{AppHandle, State};

/// Start an OpenRouter PKCE browser sign-in flow and return the issued API key.
#[tauri::command]
pub async fn openrouter_sign_in(app: AppHandle, state: State<'_, AppState>) -> CommandResult<String> {
    let open_external = |url: String| async move { open::that_detached(&url).map_err(openchat_core::Error::from) };
    let key = state.auth.sign_in(open_external, state.fetch.clone(), SIGN_IN_TIMEOUT).await?;
    // The user is in their browser at this point: bring the app back
    show_main_window(&app);
    Ok(key)
}

/// Cancel an in-progress OpenRouter sign-in flow, if one is waiting for the browser callback.
#[tauri::command]
pub fn openrouter_cancel_sign_in(state: State<'_, AppState>) {
    state.auth.cancel_sign_in();
}
