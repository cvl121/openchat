//! OpenChat's Rust side: the window and its menus, the tavern:// protocol
//! (serves uploads/ and nothing else), and startup, which wires the rest
//! together (storage, language, theme, commands, update checks, recall).

mod auto_update;
#[cfg(feature = "e2e")]
mod e2e;
mod ipc;
mod menu;
mod paths;
mod secrets;
mod state;
mod uploads;
mod window;

use openchat_core::http::{SharedFetch, SystemFetch};
use openchat_core::i18n::{resolve_locale, set_locale};
use openchat_core::secrets::SecretBox;
use openchat_core::updates::check_for_update;
use openchat_core::{APP_NAME, DataFolder};
use state::AppState;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, RunEvent};

/// Deletions go to the system's trash, so a misclick can be undone.
fn move_to_trash(path: &Path) -> std::io::Result<()> {
    #[cfg(target_os = "macos")]
    let moved = {
        use trash::macos::{DeleteMethod, TrashContextExtMacos};
        // Not through Finder: that asks for permission to control it, and makes its sound
        let mut context = trash::TrashContext::default();
        context.set_delete_method(DeleteMethod::NsFileManager);
        context.delete(path)
    };
    #[cfg(not(target_os = "macos"))]
    let moved = trash::delete(path);
    moved.map_err(std::io::Error::other)
}

/// One instance per data folder. A second process would hold its own copy of
/// the settings and write the whole file back on every change, silently
/// undoing whatever the first one saved in between (and both would append to
/// the same chat files). The user's own folder is guarded by the
/// single-instance plugin, which also brings the running app's window to the
/// front; a folder named on the command line by this lock, held until exit.
fn lock_data_folder(dir: &Path) -> bool {
    let Ok(()) = std::fs::create_dir_all(dir) else { return true };
    let Ok(file) = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(dir.join(".instance.lock")) else {
        return true;
    };
    let locked = file.try_lock().is_ok();
    // Kept open for as long as the process lives
    std::mem::forget(file);
    locked
}

/// Leave the app: the page first writes what it has pending.
pub(crate) fn quit(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        window::flush_page(&app).await;
        app.exit(0);
    });
}

/// Daily update check against GitHub Releases; tells the page of a newer
/// version (`updates:available`). Silent on failure (offline, rate-limited):
/// the user can always check from Settings → General.
fn start_update_checks(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_secs(10)).await;
        loop {
            let state = app.state::<AppState>();
            let store = state.store.clone();
            let settings = tauri::async_runtime::spawn_blocking(move || store.load_settings()).await.unwrap_or_default();
            if settings.get("updateCheck") != Some(&serde_json::Value::Bool(false)) {
                let skipped = settings.get("skippedUpdateVersion").and_then(|v| v.as_str()).unwrap_or_default();
                let version = app.package_info().version.to_string();
                // A failure: try again at the next interval
                if let Ok(Some(update)) = check_for_update(state.fetch.as_ref(), &version, skipped).await {
                    let _ = app.emit("updates:available", update);
                }
            }
            tokio::time::sleep(Duration::from_secs(24 * 60 * 60)).await;
        }
    });
}

fn startup(app: &AppHandle, custom_dir: Option<std::path::PathBuf>) -> Result<(), Box<dyn std::error::Error>> {
    let data_dir = match custom_dir {
        Some(dir) => dir,
        None => paths::default_data_dir(app)?,
    };
    let version = app.package_info().version.to_string();
    // Provider requests, the update check and the sign-in follow the system proxy
    let fetch: SharedFetch = Arc::new(SystemFetch::new(&format!("{APP_NAME}/{version}"))?);
    // Deletions go to the system's trash so misclicks are recoverable
    let data = DataFolder::new(&data_dir).with_trash(Arc::new(move_to_trash));
    // API keys are encrypted at rest with a key the system's key store keeps
    // (stored as they are where there is no key store, e.g. Linux without a
    // secret service; and in a build for the end-to-end tests, which must not
    // ask the user's keychain for anything)
    let keychain = secrets::KeychainBox::new(&data_dir);
    let secrets: Option<Arc<dyn SecretBox>> =
        (!cfg!(feature = "e2e") && keychain.available()).then(|| Arc::new(keychain) as Arc<dyn SecretBox>);
    let state = AppState::new(data, fetch, secrets)?;

    // Menu labels and this side's error messages follow the UI language. The
    // page resolves the language again at startup and when the setting
    // changes; the menu follows it then (ipc: i18n_set_locale)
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
    start_update_checks(app);
    #[cfg(feature = "e2e")]
    e2e::start(app);
    Ok(())
}

macro_rules! commands {
    ($($extra:path),*) => {
        tauri::generate_handler![
            ipc::storage::settings_load,
            ipc::storage::settings_save,
            ipc::storage::settings_discard_stored_keys,
            ipc::storage::chats_list,
            ipc::storage::chats_create,
            ipc::storage::chats_load,
            ipc::storage::chats_append,
            ipc::storage::chats_rewrite,
            ipc::storage::chats_delete,
            ipc::storage::chats_search,
            ipc::storage::chats_import,
            ipc::storage::chats_export,
            ipc::storage::presets_list,
            ipc::storage::presets_save,
            ipc::storage::presets_delete,
            ipc::storage::presets_import,
            ipc::storage::presets_export,
            ipc::storage::files_import_upload,
            ipc::storage::files_save_upload,
            ipc::storage::files_read_upload,
            ipc::storage::files_export_upload,
            ipc::storage::misc_import_data_folder,
            ipc::models::llm_send,
            ipc::models::llm_stop,
            ipc::models::llm_complete,
            ipc::models::llm_models,
            ipc::models::llm_test,
            ipc::models::llm_credits,
            ipc::models::agents_status,
            ipc::models::agents_configure,
            ipc::signin::openrouter_sign_in,
            ipc::signin::openrouter_cancel_sign_in,
            ipc::recall::memory_search,
            ipc::recall::memory_status,
            ipc::recall::memory_sync,
            ipc::recall::memory_rebuild,
            ipc::recall::memory_list_documents,
            ipc::recall::memory_document_extensions,
            ipc::recall::memory_add_documents,
            ipc::recall::memory_remove_document,
            ipc::shell::i18n_set_locale,
            ipc::shell::dialog_open_file,
            ipc::shell::dialog_open_directory,
            ipc::shell::misc_open_external,
            ipc::shell::misc_copy_text,
            ipc::shell::misc_data_dir,
            ipc::shell::misc_app_version,
            ipc::shell::context_menu_link,
            ipc::shell::app_ready_to_close,
            ipc::shell::updates_check,
            ipc::shell::updates_supported,
            ipc::shell::updates_download,
            ipc::shell::updates_install,
            $($extra),*
        ]
    };
}

pub fn run() {
    let custom_dir = paths::data_dir_argument();
    if let Some(dir) = &custom_dir
        && !lock_data_folder(dir)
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
    let builder = builder.invoke_handler(commands![e2e::e2e_result]);
    #[cfg(not(feature = "e2e"))]
    let builder = builder.invoke_handler(commands![]);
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
    // An update that was downloaded but not restarted into is still applied
    if let Err(err) = auto_update::apply_downloaded(app) {
        eprintln!("[updates] could not install the downloaded update: {err}");
    }
}
