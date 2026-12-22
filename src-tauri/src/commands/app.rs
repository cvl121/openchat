//! Commands about the app itself: UI language, opening links, clipboard, data folder path,
//! app version, the link context menu, and signalling that the page is ready to close.

use super::CommandResult;
use crate::menu;
use crate::state::AppState;
use openchat_core::i18n::set_locale;
use openchat_core::{Error, t};
use tauri::{AppHandle, State};

/// Whether `url` is a plain `http://` or `https://` address. Only web addresses may be opened
/// externally or offered in the link context menu.
fn is_web_address(url: &str) -> bool {
    url.starts_with("http://") || url.starts_with("https://")
}

/// The page resolves the UI language (the setting, else the system's) at startup and whenever
/// the setting changes; the menu and this side's messages follow it.
#[tauri::command]
pub fn i18n_set_locale(app: AppHandle, code: String) {
    set_locale(&code);
    menu::install(&app);
}

/// Open a web address in the user's default browser. Refuses any other scheme (`file:`,
/// `javascript:`, etc.).
#[tauri::command]
pub fn misc_open_external(url: String) -> CommandResult<()> {
    if !is_web_address(&url) {
        return Err(Error::new(t("errors.httpOnly")).into());
    }
    Ok(open::that_detached(&url)?)
}

/// The path of the active data folder, as text, for Settings → Data.
#[tauri::command]
pub fn misc_data_dir(state: State<'_, AppState>) -> String {
    state.data.root().to_string_lossy().into_owned()
}

/// The running app's version string, from `package.json` via `tauri.conf.json`.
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

/// A right-click on a link in the page: show its menu (Copy Link).
#[tauri::command]
pub fn context_menu_link(app: AppHandle, url: String) -> CommandResult<()> {
    if is_web_address(&url) {
        menu::popup_link_menu(&app, url)?;
    }
    Ok(())
}

/// The page has written what it had pending: the window may close (`window.rs`).
#[tauri::command]
pub fn app_ready_to_close(state: State<'_, AppState>) {
    if let Some(done) = state.page_flushed.lock().unwrap().take() {
        let _ = done.send(());
    }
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
}
