//! Commands about the app itself: UI language, opening links, clipboard, data folder path,
//! app version, the link context menu, and signalling that the page is ready to close.

use super::CommandResult;
use crate::menu;
use crate::state::AppState;
use openchat_core::i18n::set_locale;
use openchat_core::{Error, t};
use tauri::{AppHandle, State};

/// Parse `url` as a plain `http://` or `https://` web address with a host, rejecting any other
/// scheme, leading/trailing whitespace, control characters, or raw quotes. Returning the parsed
/// [`tauri::Url`] ensures any special characters in the path or query are percent-encoded before
/// reaching the operating system's URL opener.
fn parse_web_address(url: &str) -> Option<tauri::Url> {
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return None;
    }
    if url.chars().any(|c| c.is_control() || c.is_whitespace() || c == '"') {
        return None;
    }
    let parsed = tauri::Url::parse(url).ok()?;
    (matches!(parsed.scheme(), "http" | "https") && parsed.has_host()).then_some(parsed)
}

/// The page resolves the UI language (the setting, else the system's) at startup and whenever
/// the setting changes; the menu and this side's messages follow it.
#[tauri::command]
pub fn i18n_set_locale(app: AppHandle, code: String) {
    set_locale(&code);
    menu::install(&app);
}

/// Open a web address in the user's default browser. Refuses any other scheme (`file:`,
/// `javascript:`, etc.) and any malformed or unencoded address.
#[tauri::command]
pub fn misc_open_external(url: String) -> CommandResult<()> {
    let Some(parsed) = parse_web_address(&url) else {
        return Err(Error::new(t("errors.httpOnly")).into());
    };
    Ok(open::that_detached(parsed.as_str())?)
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
pub fn misc_copy_text(state: State<'_, AppState>, text: String) -> CommandResult<()> {
    state.copy_text(text)?;
    Ok(())
}

/// A right-click on a link in the page: show its menu (Copy Link).
#[tauri::command]
pub fn context_menu_link(app: AppHandle, url: String) -> CommandResult<()> {
    if let Some(parsed) = parse_web_address(&url) {
        menu::popup_link_menu(&app, String::from(parsed))?;
    }
    Ok(())
}

/// The page has written what it had pending: the window may close (`window.rs`).
#[tauri::command]
pub fn app_ready_to_close(state: State<'_, AppState>) {
    for done in state.page_flushed.lock().unwrap().drain(..) {
        let _ = done.send(());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_web_addresses_are_opened() {
        assert_eq!(parse_web_address("https://example.com/a").map(String::from), Some("https://example.com/a".to_owned()));
        assert_eq!(parse_web_address("http://example.com").map(String::from), Some("http://example.com/".to_owned()));
        for refused in [
            "file:///etc/passwd",
            "javascript:alert(1)",
            "ftp://x",
            "HTTPS://example.com",
            " https://x",
            "https://",
            "https://example.com/\"&calc.exe&\"",
            "https://example.com/\nfoo",
            "",
            "tavern://data/x",
            "x-apple.systempreferences:",
        ] {
            assert!(parse_web_address(refused).is_none(), "{refused}");
        }
    }
}
