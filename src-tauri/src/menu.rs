//! The application menu, the small menu a right-click on a link gets, and
//! what choosing an item does.

use crate::state::AppState;
use crate::window::{create_window, main_window};
use openchat_core::{APP_NAME, t};
use tauri::menu::{AboutMetadata, Menu, MenuBuilder, MenuEvent, MenuItem, PredefinedMenuItem, SubmenuBuilder};
use tauri::{AppHandle, Emitter, Manager, Wry};

const ZOOM_STEP: f64 = 1.1;
const ZOOM_MIN: f64 = 0.5;
const ZOOM_MAX: f64 = 3.0;

fn item(app: &AppHandle, id: &str, label: impl AsRef<str>, accelerator: Option<&str>) -> tauri::Result<MenuItem<Wry>> {
    MenuItem::with_id(app, id, label, true, accelerator)
}

/// Build the menu in the current UI language. Called again when the language changes.
pub fn build(app: &AppHandle) -> tauri::Result<Menu<Wry>> {
    let is_mac = cfg!(target_os = "macos");
    let settings = || item(app, "settings", t("menu.settings"), Some("CmdOrCtrl+,"));
    // Not the predefined item: quitting first lets the page write what it has pending
    let quit = || item(app, "quit", if is_mac { format!("Quit {APP_NAME}") } else { "Quit".to_owned() }, Some("CmdOrCtrl+Q"));
    let mut menu = MenuBuilder::new(app);

    if is_mac {
        let about =
            AboutMetadata { name: Some(APP_NAME.to_owned()), version: Some(app.package_info().version.to_string()), ..Default::default() };
        let app_menu = SubmenuBuilder::new(app, APP_NAME)
            .item(&PredefinedMenuItem::about(app, None, Some(about))?)
            .separator()
            .item(&settings()?)
            .separator()
            .item(&PredefinedMenuItem::hide(app, None)?)
            .item(&quit()?)
            .build()?;
        menu = menu.item(&app_menu);
    }

    let mut file =
        SubmenuBuilder::new(app, t("menu.file")).item(&item(app, "newChat", t("menu.newChat"), Some("CmdOrCtrl+N"))?).separator();
    file = if is_mac { file.item(&PredefinedMenuItem::close_window(app, None)?) } else { file.item(&settings()?).item(&quit()?) };

    let edit = SubmenuBuilder::new(app, "Edit")
        .item(&PredefinedMenuItem::undo(app, None)?)
        .item(&PredefinedMenuItem::redo(app, None)?)
        .separator()
        .item(&PredefinedMenuItem::cut(app, None)?)
        .item(&PredefinedMenuItem::copy(app, None)?)
        .item(&PredefinedMenuItem::paste(app, None)?)
        .item(&PredefinedMenuItem::select_all(app, None)?)
        .build()?;

    let chat = SubmenuBuilder::new(app, t("menu.chat"))
        .item(&item(app, "search", t("menu.search"), Some("CmdOrCtrl+F"))?)
        .item(&item(app, "history", t("menu.history"), Some("CmdOrCtrl+Shift+H"))?)
        .item(&item(app, "regenerate", t("menu.regenerate"), Some("CmdOrCtrl+R"))?)
        .build()?;

    let mut view = SubmenuBuilder::new(app, t("menu.view"));
    view = if is_mac {
        view.item(&PredefinedMenuItem::fullscreen(app, None)?)
    } else {
        view.item(&item(app, "fullscreen", "Toggle Full Screen", Some("F11"))?)
    };
    let view = view
        .item(&item(app, "zoomReset", "Actual Size", Some("CmdOrCtrl+0"))?)
        .item(&item(app, "zoomIn", "Zoom In", Some("CmdOrCtrl+="))?)
        .item(&item(app, "zoomOut", "Zoom Out", Some("CmdOrCtrl+-"))?)
        .separator()
        .item(&item(app, "devtools", "Toggle Developer Tools", Some(if is_mac { "Alt+Cmd+I" } else { "Ctrl+Shift+I" }))?)
        .build()?;

    let mut window = SubmenuBuilder::new(app, "Window")
        .item(&PredefinedMenuItem::minimize(app, None)?)
        .item(&PredefinedMenuItem::maximize(app, if is_mac { Some("Zoom") } else { None })?);
    window = if is_mac {
        window.separator().item(&PredefinedMenuItem::bring_all_to_front(app, None)?)
    } else {
        window.item(&PredefinedMenuItem::close_window(app, None)?)
    };
    let window = window.build()?;
    #[cfg(target_os = "macos")]
    window.set_as_windows_menu_for_nsapp()?;

    menu.item(&file.build()?).item(&edit).item(&chat).item(&view).item(&window).build()
}

/// Put the menu (again) on the app, in the current UI language.
pub fn install(app: &AppHandle) {
    match build(app) {
        Ok(menu) => {
            if let Err(err) = app.set_menu(menu) {
                eprintln!("[menu] could not set the menu: {err}");
            }
        }
        Err(err) => eprintln!("[menu] could not build the menu: {err}"),
    }
}

/// An item the page acts on. macOS keeps the app (and this menu) alive with
/// every window closed: an item chosen then brings a window back instead of
/// doing nothing.
fn send(app: &AppHandle, channel: &str) {
    match main_window(app) {
        Some(window) => {
            let _ = window.emit(channel, ());
        }
        None => {
            if let Err(err) = create_window(app) {
                eprintln!("[window] could not open the window: {err}");
            }
        }
    }
}

fn zoom(app: &AppHandle, change: impl Fn(f64) -> f64) {
    let state = app.state::<AppState>();
    let factor = {
        let mut zoom = state.zoom.lock().unwrap();
        *zoom = change(*zoom).clamp(ZOOM_MIN, ZOOM_MAX);
        *zoom
    };
    if let Some(window) = main_window(app) {
        let _ = window.set_zoom(factor);
    }
    state.save_zoom(factor);
}

pub fn on_event(app: &AppHandle, event: MenuEvent) {
    match event.id().as_ref() {
        "settings" => send(app, "menu:settings"),
        "newChat" => send(app, "menu:newChat"),
        "search" => send(app, "menu:search"),
        "history" => send(app, "menu:history"),
        "regenerate" => send(app, "menu:regenerate"),
        "quit" => crate::quit(app),
        "zoomReset" => zoom(app, |_| 1.0),
        "zoomIn" => zoom(app, |z| z * ZOOM_STEP),
        "zoomOut" => zoom(app, |z| z / ZOOM_STEP),
        "fullscreen" => {
            if let Some(window) = main_window(app) {
                let _ = window.set_fullscreen(!window.is_fullscreen().unwrap_or(false));
            }
        }
        "devtools" => {
            if let Some(window) = main_window(app) {
                if window.is_devtools_open() { window.close_devtools() } else { window.open_devtools() }
            }
        }
        "link:copy" => {
            // The link the menu was opened on (ipc: context_menu_link)
            if let Some(url) = app.state::<AppState>().menu_link.lock().unwrap().take()
                && let Err(err) = arboard::Clipboard::new().and_then(|mut clipboard| clipboard.set_text(url))
            {
                eprintln!("[menu] could not copy the link: {err}");
            }
        }
        _ => {}
    }
}

/// The menu a right-click on a link gets: Copy Link, and nothing else. (Text
/// fields and selected text keep the webview's own menu, with the system's
/// clipboard, spelling and look-up items; everywhere else there is none.)
pub fn popup_link_menu(app: &AppHandle, url: String) -> tauri::Result<()> {
    let Some(window) = main_window(app) else { return Ok(()) };
    *app.state::<AppState>().menu_link.lock().unwrap() = Some(url);
    let menu = MenuBuilder::new(app).item(&item(app, "link:copy", t("menu.copyLink"), None)?).build()?;
    window.popup_menu(&menu)
}
