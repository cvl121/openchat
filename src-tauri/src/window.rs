//! The app's one window: how it is made, what it may load, its zoom, and what happens when the
//! user closes it.
//!
//! The window is made here in code ([`create_window`]), not declared in `tauri.conf.json`
//! (whose `app.windows` list is empty for that reason): it has to be made again when the user
//! comes back to an app whose window is closed (macOS), and it is made hidden and shown once
//! its background has the page's colour.
//!
//! # Closing: the page is asked first
//!
//! The page saves a changed setting a moment after the change, not at once. So before the
//! window closes or the app quits, the page gets the chance to write what is still waiting.
//! The exchange, in full:
//!
//! 1. The user closes the window (`CloseRequested`, below), or quits (the menu's Quit, which
//!    is `crate::quit`). Either way [`flush_page`] runs.
//! 2. [`flush_page`] puts the sending end of a one-shot channel in `AppState::page_flushed`
//!    and emits the event `app:beforeClose` to the window.
//! 3. The page writes what it has pending and calls the command `app_ready_to_close`
//!    (`commands/app.rs`), which fires that sender.
//! 4. [`flush_page`] returns when the sender fires, or after [`CLOSE_FLUSH`] whichever comes
//!    first: a page that is stuck or gone must never keep the window open. The window is then
//!    destroyed, or the app exits.
//!
//! This covers the page's pending settings only. Writes to conversation files that are under
//! way on the Rust side are waited for separately, when the app exits (`lib.rs`, `shutdown`).
//! An exit that does not come through here (the system shutting down) gets no such exchange;
//! the page also writes what is pending whenever the window loses focus.

use crate::events;
use crate::state::AppState;
use openchat_core::data_folder::write_file_atomic;
use openchat_core::{APP_NAME, DataFolder};
use std::path::PathBuf;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, Theme, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent};

/// The window's label, by which Tauri finds it. `capabilities/main.json` names the same label
/// under `windows`: what the page may ask of Tauri is granted to this window and no other.
pub const MAIN: &str = "main";

/// How long the page gets to write what it has pending before the window closes anyway.
const CLOSE_FLUSH: Duration = Duration::from_millis(1500);

/// The smallest zoom the menu goes down to, and the smallest a saved zoom may be.
const ZOOM_MIN: f64 = 0.5;

/// The largest zoom the menu goes up to, and the largest a saved zoom may be.
const ZOOM_MAX: f64 = 3.0;

/// The app's window (none on macOS with every window closed).
pub fn main_window(app: &AppHandle) -> Option<WebviewWindow> {
    app.get_webview_window(MAIN)
}

/// Bring the app's window to the front. False when there is none.
pub fn show_main_window(app: &AppHandle) -> bool {
    let Some(window) = main_window(app) else { return false };
    if window.is_minimized().unwrap_or(false) {
        let _ = window.unminimize();
    }
    let _ = window.show();
    let _ = window.set_focus();
    true
}

/// The window, brought to the front, or made if there is none.
pub fn show_or_create(app: &AppHandle) {
    if !show_main_window(app)
        && let Err(err) = create_window(app)
    {
        eprintln!("[window] could not open the window: {err}");
    }
}

/// The theme a value of the `theme` setting stands for: `Some` for "light" and "dark", `None`
/// (follow the system) for anything else.
fn theme_for(setting: Option<&str>) -> Option<Theme> {
    match setting {
        Some("light") => Some(Theme::Light),
        Some("dark") => Some(Theme::Dark),
        _ => None,
    }
}

/// Point the app's colour preference at the saved theme ("light", "dark",
/// anything else: the system's). The page's stylesheet follows that
/// preference until its script has loaded the settings, so a light-theme user
/// gets no dark window at launch, and native menus and dialogs match the app.
/// The setting is also remembered in `AppState::theme`, for a window made later.
pub fn apply_theme(app: &AppHandle, setting: Option<&str>) {
    *app.state::<AppState>().theme.lock().unwrap() = setting.map(str::to_owned);
    app.set_theme(theme_for(setting));
}

/// Whether `url` is the app's own page: `tauri://localhost` (`http://tauri.localhost` on
/// Windows). The window loads nothing else.
fn is_app_page(url: &tauri::Url) -> bool {
    match url.scheme() {
        "tauri" => url.host_str() == Some("localhost"),
        "http" | "https" => url.host_str() == Some("tauri.localhost"),
        _ => false,
    }
}

/// Make the window and show it. The page it loads is `renderer/index.html` of the folder
/// `tauri.conf.json` names as `frontendDist` (`src/`), which is compiled into the program.
///
/// What is decided here: the window refuses to navigate anywhere but to the app's own page;
/// files dropped on it reach the page as ordinary drop events; it appears only once its
/// background is the page's, at the saved zoom; and closing it goes through the exchange
/// described at the top of this file.
pub fn create_window(app: &AppHandle) -> tauri::Result<WebviewWindow> {
    let state = app.state::<AppState>();
    let theme = theme_for(state.theme.lock().unwrap().as_deref());
    let builder = WebviewWindowBuilder::new(app, MAIN, WebviewUrl::App("renderer/index.html".into()))
        .title(APP_NAME)
        .inner_size(1200.0, 750.0)
        .min_inner_size(860.0, 540.0)
        .theme(theme)
        // Shown once its background is the page's own (below)
        .visible(false)
        // Files dropped on the window reach the page as ordinary drop events
        .disable_drag_drop_handler()
        // The window only ever shows the local app page: no navigation away from it
        .on_navigation(is_app_page);
    #[cfg(target_os = "macos")]
    let builder = builder
        .title_bar_style(tauri::TitleBarStyle::Overlay)
        .hidden_title(true)
        // Centred in the page's 38px title strip (styles.css #titlebar, windowChrome.js)
        .traffic_light_position(tauri::LogicalPosition::new(12.0, 20.5));
    #[cfg(feature = "e2e")]
    let builder = builder.initialization_script(crate::e2e::PAGE_SCRIPT);
    let window = builder.build()?;

    // The page's own background (styles.css --bg), so the window never
    // flashes another colour before the page paints
    let dark = window.theme().map(|theme| theme == Theme::Dark).unwrap_or(false);
    let background = if dark { tauri::window::Color(0x17, 0x17, 0x1c, 0xff) } else { tauri::window::Color(0xff, 0xff, 0xff, 0xff) };
    let _ = window.set_background_color(Some(background));
    let zoom = *state.zoom.lock().unwrap();
    if (zoom - 1.0).abs() > f64::EPSILON {
        let _ = window.set_zoom(zoom);
    }
    window.show()?;

    let handle = app.clone();
    window.on_window_event(move |event| {
        match event {
            WindowEvent::CloseRequested { api, .. } => {
                // The page may hold a change to the settings it has not
                // written yet: let it, then close
                api.prevent_close();
                let handle = handle.clone();
                tauri::async_runtime::spawn(async move {
                    flush_page(&handle).await;
                    if let Some(window) = main_window(&handle) {
                        let _ = window.destroy();
                    }
                });
            }
            // A reply or browser sign-in still under way has nobody left to receive it
            WindowEvent::Destroyed => {
                let state = handle.state::<AppState>();
                state.stop_all_requests();
                state.auth.cancel_sign_in();
            }
            _ => {}
        }
    });
    Ok(window)
}

/// Ask the page to write what it has pending (a settings change waiting on
/// its timer) and wait for it to say it has, for a bounded time ([`CLOSE_FLUSH`]). Nothing to
/// wait for where there is no window. Steps 2 to 4 of the exchange described at the top of
/// this file.
pub async fn flush_page(app: &AppHandle) {
    let Some(window) = main_window(app) else { return };
    let (done, wait) = tokio::sync::oneshot::channel();
    app.state::<AppState>().page_flushed.lock().unwrap().push(done);
    if window.emit(events::APP_BEFORE_CLOSE, ()).is_ok() {
        let _ = tokio::time::timeout(CLOSE_FLUSH, wait).await;
    }
}

// ------------------------------------------------------------------------ zoom

// The zoom is the webview's own (the whole page scales). It is changed from the View menu
// (`menu.rs`), kept in `AppState::zoom` while the app runs, and written to `user/window.json`
// so that the next launch starts with it.

/// The file the zoom is remembered in: `user/window.json`, as `{"zoom":1.1}`.
fn zoom_file(data: &DataFolder) -> PathBuf {
    data.user_dir().join("window.json")
}

/// The zoom the last run left, if the file holds one within the bounds.
fn read_zoom(data: &DataFolder) -> Option<f64> {
    let text = std::fs::read_to_string(zoom_file(data)).ok()?;
    let zoom = serde_json::from_str::<serde_json::Value>(&text).ok()?.get("zoom")?.as_f64()?;
    (ZOOM_MIN..=ZOOM_MAX).contains(&zoom).then_some(zoom)
}

/// The zoom to start with: what the last run left, or 1 (no zoom) where nothing usable is
/// stored.
pub fn saved_zoom(data: &DataFolder) -> f64 {
    read_zoom(data).unwrap_or(1.0)
}

/// Remember the zoom for the next launch (user/window.json). A failure is logged and
/// otherwise ignored: the zoom still applies to the window that is open.
fn save_zoom(data: &DataFolder, zoom: f64) {
    let file = zoom_file(data);
    let written = std::fs::create_dir_all(data.user_dir())
        .and_then(|()| write_file_atomic(&file, serde_json::json!({ "zoom": zoom }).to_string().as_bytes()));
    if let Err(err) = written {
        eprintln!("[window] could not save the zoom: {err}");
    }
}

/// Change the zoom: `change` is given the current factor and returns the new one, which is
/// kept within the bounds, applied to the window if there is one, and remembered.
pub fn change_zoom(app: &AppHandle, change: impl Fn(f64) -> f64) {
    let state = app.state::<AppState>();
    let factor = {
        let mut zoom = state.zoom.lock().unwrap();
        *zoom = change(*zoom).clamp(ZOOM_MIN, ZOOM_MAX);
        *zoom
    };
    if let Some(window) = main_window(app) {
        let _ = window.set_zoom(factor);
    }
    save_zoom(&state.data, factor);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_app_page_may_be_loaded() {
        let url = |s: &str| tauri::Url::parse(s).unwrap();
        assert!(is_app_page(&url("tauri://localhost/renderer/index.html")));
        assert!(is_app_page(&url("http://tauri.localhost/renderer/index.html")));
        assert!(is_app_page(&url("https://tauri.localhost/renderer/index.html")));
        for refused in [
            "https://example.com/",
            "http://localhost/renderer/index.html",
            "tauri://example.com/",
            "file:///etc/passwd",
            "tavern://localhost/uploads/a.png",
            "javascript:alert(1)",
            "data:text/html,hi",
            "http://tauri.localhost.example.com/",
        ] {
            assert!(!is_app_page(&url(refused)), "{refused}");
        }
    }

    #[test]
    fn theme_setting_maps_to_a_theme_or_the_systems() {
        assert_eq!(theme_for(Some("light")), Some(Theme::Light));
        assert_eq!(theme_for(Some("dark")), Some(Theme::Dark));
        assert_eq!(theme_for(Some("system")), None);
        assert_eq!(theme_for(None), None);
    }

    #[test]
    fn zoom_is_remembered_within_bounds() {
        let dir = tempfile::tempdir().unwrap();
        let data = DataFolder::new(dir.path());
        assert_eq!(saved_zoom(&data), 1.0);
        save_zoom(&data, 1.21);
        assert_eq!(saved_zoom(&data), 1.21);
        std::fs::write(zoom_file(&data), r#"{"zoom": 40}"#).unwrap();
        assert_eq!(saved_zoom(&data), 1.0);
    }
}
