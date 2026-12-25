//! The application menu, the small menu a right-click on a link gets, and
//! what choosing an item does.
//!
//! An item is one of three kinds:
//! - Predefined by Tauri (`PredefinedMenuItem`: undo, copy, paste, minimize…): the system does
//!   the work, and nothing here hears of it.
//! - Acted on by the Rust side: quit, the zoom, full screen, the developer tools, Copy Link.
//! - Acted on by the page: New Chat, Settings, Search, Chat History, Regenerate. Choosing one
//!   emits a `menu:` event ([`crate::events`]), and the page does what its own button for it
//!   does.
//!
//! An item of the last two kinds has an id, given where the menu is built ([`build`]) and
//! matched where a choice arrives ([`on_event`]): the two lists have to agree.
//!
//! Labels: the File, Chat and View menus and the items the page acts on are in the UI language
//! (`t`, keys `menu.…`). The other labels written out below ("Edit", "Window", "Quit", the zoom
//! items, full screen, the developer tools) are English in every language: the dictionaries
//! have no key for them. A predefined item that is passed no text has the text Tauri gives it.

use crate::events;
use crate::state::AppState;
use crate::window::{change_zoom, main_window, show_or_create};
use openchat_core::{APP_NAME, t};
use tauri::menu::{AboutMetadata, Menu, MenuBuilder, MenuEvent, MenuItem, PredefinedMenuItem, SubmenuBuilder};
use tauri::{AppHandle, Emitter, Manager, Wry};

/// What one Zoom In multiplies the zoom by, and one Zoom Out divides it by. The bounds are with
/// the rest of the zoom, in `window.rs`.
const ZOOM_STEP: f64 = 1.1;

/// A menu item of the app's own: enabled, with the id [`on_event`] knows it by.
fn item(app: &AppHandle, id: &str, label: impl AsRef<str>, accelerator: Option<&str>) -> tauri::Result<MenuItem<Wry>> {
    MenuItem::with_id(app, id, label, true, accelerator)
}

/// Build the menu in the current UI language. Called again when the language changes.
///
/// macOS has the application menu (About, Settings, Hide, Quit) in front; on the other systems
/// Settings and Quit are in File. Quit is an item of the app's own everywhere, not the
/// predefined one: it has to go through `crate::quit`, which lets the page write what it has
/// pending first.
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

/// An item the page acts on: emit its event (no payload) to the window. macOS keeps the app
/// (and this menu) alive with every window closed: an item chosen then brings a window back
/// instead of doing nothing. The new window is not sent the event.
fn tell_page(app: &AppHandle, event: &str) {
    match main_window(app) {
        Some(window) => {
            let _ = window.emit(event, ());
        }
        None => show_or_create(app),
    }
}

/// What choosing an item does, by the item's id. The handler for every menu of the app
/// (`lib.rs` registers it): the application menu and the link menu arrive here alike.
/// Predefined items never do.
pub fn on_event(app: &AppHandle, event: MenuEvent) {
    match event.id().as_ref() {
        "settings" => tell_page(app, events::MENU_SETTINGS),
        "newChat" => tell_page(app, events::MENU_NEW_CHAT),
        "search" => tell_page(app, events::MENU_SEARCH),
        "history" => tell_page(app, events::MENU_HISTORY),
        "regenerate" => tell_page(app, events::MENU_REGENERATE),
        "quit" => crate::quit(app),
        "zoomReset" => change_zoom(app, |_| 1.0),
        "zoomIn" => change_zoom(app, |z| z * ZOOM_STEP),
        "zoomOut" => change_zoom(app, |z| z / ZOOM_STEP),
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
            // The link the menu was opened on (command context_menu_link, commands/app.rs)
            let state = app.state::<AppState>();
            let url = state.menu_link.lock().unwrap().take();
            if let Some(url) = url
                && let Err(err) = state.copy_text(url)
            {
                eprintln!("[menu] could not copy the link: {err}");
            }
        }
        _ => {}
    }
}

/// The menu a right-click on a link gets: Copy Link, and nothing else. (Text
/// fields and selected text keep the webview's own menu, with the system's
/// clipboard, spelling and look-up items; everywhere else there is none: the page decides
/// which, in `src/renderer/js/windowChrome.js`.) The link is kept in `AppState::menu_link`
/// until the item is chosen, because a choice arrives in [`on_event`] as an id alone.
pub fn popup_link_menu(app: &AppHandle, url: String) -> tauri::Result<()> {
    let Some(window) = main_window(app) else { return Ok(()) };
    *app.state::<AppState>().menu_link.lock().unwrap() = Some(url);
    let menu = MenuBuilder::new(app).item(&item(app, "link:copy", t("menu.copyLink"), None)?).build()?;
    window.popup_menu(&menu)
}
