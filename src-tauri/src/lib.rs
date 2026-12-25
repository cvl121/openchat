//! OpenChat's Rust side: the window and its menus, the `tavern://` protocol (serves `uploads/`
//! and nothing else), the commands the page calls (`commands/`), and startup, which wires the
//! rest together (storage, language, theme, commands, update checks, recall).

mod commands;
mod data_dir;
#[cfg(feature = "e2e")]
mod e2e;
mod events;
mod menu;
mod picked_paths;
mod secrets;
mod state;
mod trash;
mod updates;
mod uploads;
mod window;

use openchat_core::http::{SharedFetch, SystemFetch};
use openchat_core::i18n::{resolve_locale, set_locale};
use openchat_core::secrets::SecretBox;
use openchat_core::{APP_NAME, DataFolder};
use state::AppState;
use std::sync::Arc;
use std::time::Duration;
use tauri::{AppHandle, Manager, RunEvent};

/// Leave the app: the page first writes what it has pending.
pub(crate) fn quit(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        window::flush_page(&app).await;
        app.exit(0);
    });
}

fn startup(app: &AppHandle, custom_dir: Option<std::path::PathBuf>) -> Result<(), Box<dyn std::error::Error>> {
    let data_dir = match custom_dir {
        Some(dir) => dir,
        None => {
            let dir = data_dir::default_dir(app)?;
            // Also lock `.instance.lock` on the default folder so a second process started
            // with `--user-data-dir=<default_dir>` cannot share it with this one.
            if !data_dir::lock(&dir) {
                return Err("the data folder is already open in another OpenChat process".into());
            }
            dir
        }
    };
    let version = app.package_info().version.to_string();
    // Provider requests, the update check and the sign-in follow the system proxy
    let fetch: SharedFetch = Arc::new(SystemFetch::new(&format!("{APP_NAME}/{version}"))?);
    // Deletions go to the system's trash so misclicks are recoverable
    let data = DataFolder::new(&data_dir).with_trash(Arc::new(trash::move_to_trash));
    // API keys are encrypted at rest with a key the system's key store keeps
    // (stored as they are where there is no key store, e.g. Linux without a
    // secret service; and in a build for the end-to-end tests, which must not
    // ask the user's keychain for anything)
    let keychain = secrets::KeychainBox::new(&data_dir);
    let has_keystore = !cfg!(feature = "e2e") && keychain.available();
    if !cfg!(feature = "e2e") && cfg!(target_os = "linux") && !has_keystore {
        secrets::migrate_unkeyed_linux(&data_dir);
    }
    let secrets: Option<Arc<dyn SecretBox>> = has_keystore.then(|| Arc::new(keychain) as Arc<dyn SecretBox>);
    let state = AppState::new(data, fetch, secrets)?;

    // Menu labels and this side's error messages follow the UI language. The
    // page resolves the language again at startup and when the setting
    // changes; the menu follows it then (command: i18n_set_locale)
    let settings = state.store.load_settings();
    let text = |key: &str| settings.get(key).and_then(|value| value.as_str());
    let system = sys_locale::get_locale().unwrap_or_default();
    set_locale(resolve_locale(text("language"), &system));
    let theme = text("theme").map(str::to_owned);
    // Recall, where the user has turned it on: catch the index up with what
    // changed since the last run, once the window has had time to settle
    if settings.get("memory").and_then(|memory| memory.get("enabled")) == Some(&serde_json::Value::Bool(true)) {
        state.memory.schedule_sync(Duration::from_secs(4));
    }
    app.manage(state);

    window::apply_theme(app, theme.as_deref()); // before the window is made
    menu::install(app);
    window::create_window(app)?;
    if !cfg!(feature = "e2e") {
        updates::start_daily_checks(app);
    }
    #[cfg(feature = "e2e")]
    e2e::start(app);
    Ok(())
}

macro_rules! register_commands {
    ($($extra:path),*) => {
        tauri::generate_handler![
            commands::storage::settings_load,
            commands::storage::settings_save,
            commands::storage::settings_discard_stored_keys,
            commands::storage::chats_list,
            commands::storage::chats_create,
            commands::storage::chats_load,
            commands::storage::chats_append,
            commands::storage::chats_rewrite,
            commands::storage::chats_delete,
            commands::storage::chats_search,
            commands::storage::chats_import,
            commands::storage::chats_export,
            commands::storage::presets_list,
            commands::storage::presets_save,
            commands::storage::presets_delete,
            commands::storage::presets_import,
            commands::storage::presets_export,
            commands::storage::files_import_upload,
            commands::storage::files_save_upload,
            commands::storage::files_read_upload,
            commands::storage::files_export_upload,
            commands::storage::misc_import_data_folder,
            commands::llm::llm_send,
            commands::llm::llm_stop,
            commands::llm::llm_complete,
            commands::llm::llm_models,
            commands::llm::llm_test,
            commands::llm::llm_credits,
            commands::agents::agents_status,
            commands::agents::agents_configure,
            commands::signin::openrouter_sign_in,
            commands::signin::openrouter_cancel_sign_in,
            commands::recall::memory_search,
            commands::recall::memory_status,
            commands::recall::memory_sync,
            commands::recall::memory_rebuild,
            commands::recall::memory_list_documents,
            commands::recall::memory_document_extensions,
            commands::recall::memory_add_documents,
            commands::recall::memory_remove_document,
            commands::app::i18n_set_locale,
            commands::dialogs::dialog_open_file,
            commands::dialogs::dialog_open_directory,
            commands::app::misc_open_external,
            commands::app::misc_copy_text,
            commands::app::misc_data_dir,
            commands::app::misc_app_version,
            commands::app::context_menu_link,
            commands::app::app_ready_to_close,
            commands::updates::updates_check,
            commands::updates::updates_supported,
            commands::updates::updates_download,
            commands::updates::updates_install,
            $($extra),*
        ]
    };
}

/// Start the OpenChat desktop application and run its event loop until exit.
pub fn run() {
    let custom_dir = data_dir::from_arguments();
    if let Some(dir) = &custom_dir
        && !data_dir::lock(dir)
    {
        return;
    }
    let mut builder = tauri::Builder::default();
    if custom_dir.is_none() {
        builder = builder.plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            // macOS can be running with every window closed
            window::show_or_create(app);
        }));
    }
    #[cfg(feature = "e2e")]
    let builder = builder.invoke_handler(register_commands![e2e::e2e_result]);
    #[cfg(not(feature = "e2e"))]
    let builder = builder.invoke_handler(register_commands![]);
    let app = builder
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .register_asynchronous_uri_scheme_protocol("tavern", uploads::handle)
        .on_menu_event(menu::on_event)
        .setup(move |app| startup(app.handle(), custom_dir.clone()))
        .build(tauri::generate_context!())
        .expect("the app could not start");

    app.run(|app, event| match event {
        // Every window is closed. macOS keeps the app in the Dock; elsewhere that is the end.
        RunEvent::ExitRequested { api, code, .. } => {
            if code.is_none() && cfg!(target_os = "macos") {
                api.prevent_exit();
            }
        }
        // macOS: the Dock icon was clicked with every window closed
        #[cfg(target_os = "macos")]
        RunEvent::Reopen { has_visible_windows, .. } => {
            if !has_visible_windows {
                window::show_or_create(app);
            }
        }
        RunEvent::Exit => shutdown(app),
        _ => {}
    });
}

/// The last thing the app does, whichever way it was asked to leave.
fn shutdown(app: &AppHandle) {
    let Some(state) = app.try_state::<AppState>() else { return };
    // A write to a conversation that is under way lands first: once, and for
    // a bounded time, so a stuck write can never keep the app from exiting
    if state.store.has_pending_chat_writes() {
        state.store.flush_chat_writes(openchat_store::QUIT_FLUSH);
    }
    state.agents.kill_all();
    state.memory.close();
    // On macOS and Linux AppImage, an update that was downloaded but not restarted into is
    // quietly put in place for the next start. On Windows, `update.install` spawns the NSIS
    // installer UI and relaunches the app, so Windows updates install only on "Restart now".
    if !cfg!(windows)
        && let Err(err) = updates::apply_downloaded(app)
    {
        eprintln!("[updates] could not install the downloaded update: {err}");
    }
}
