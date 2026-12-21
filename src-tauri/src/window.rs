//! The app's one window: how it is made, what it may load, and what happens
//! when the user closes it.

use crate::state::AppState;
use openchat_core::APP_NAME;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, Theme, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent};

pub const MAIN: &str = "main";

/// How long the page gets to write what it has pending before the window closes anyway.
const CLOSE_FLUSH: Duration = Duration::from_millis(1500);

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
pub fn apply_theme(app: &AppHandle, setting: Option<&str>) {
    *app.state::<AppState>().theme.lock().unwrap() = setting.map(str::to_owned);
    app.set_theme(theme_for(setting));
}

/// Only the app's own page: tauri://localhost (http://tauri.localhost on Windows).
fn is_app_page(url: &tauri::Url) -> bool {
    match url.scheme() {
        "tauri" => url.host_str() == Some("localhost"),
        "http" | "https" => url.host_str() == Some("tauri.localhost"),
        _ => false,
    }
}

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
        // Where the Electron versions had them: centred in the 38px title strip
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
            // A reply still being streamed has nobody left to receive it
            WindowEvent::Destroyed => handle.state::<AppState>().stop_all_requests(),
            _ => {}
        }
    });
    Ok(window)
}

/// Ask the page to write what it has pending (a settings change waiting on
/// its timer) and wait for it to say it has, for a bounded time. Nothing to
/// wait for where there is no window.
pub async fn flush_page(app: &AppHandle) {
    let Some(window) = main_window(app) else { return };
    let (done, wait) = tokio::sync::oneshot::channel();
    *app.state::<AppState>().page_flushed.lock().unwrap() = Some(done);
    if window.emit("app:beforeClose", ()).is_ok() {
        let _ = tokio::time::timeout(CLOSE_FLUSH, wait).await;
    }
    app.state::<AppState>().page_flushed.lock().unwrap().take();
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
}
