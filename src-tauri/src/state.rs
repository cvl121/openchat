//! What the commands share: the stores, the paths the user has picked, the
//! requests under way, and the few things the window and the menu remember.

use openchat_agents::{CliAgents, SwitchState, Switches};
use openchat_auth::OpenRouterAuth;
use openchat_core::data_folder::resolve_path;
use openchat_core::http::SharedFetch;
use openchat_core::secrets::SecretBox;
use openchat_core::{CancellationToken, DataFolder, Error, Result, t};
use openchat_llm::Llm;
use openchat_memory::Memory;
use openchat_store::{CliAgentsState, Store};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::Mutex;

/// The command-line agent switches live in the settings file, which only the
/// store writes: the agents read and change them through it.
struct StoredSwitches(Arc<Store>);

impl Switches for StoredSwitches {
    fn state(&self) -> SwitchState {
        let stored = self.0.cli_agents_state();
        SwitchState { enabled: stored.enabled, data_access: stored.data_access }
    }

    fn set(&self, next: SwitchState) -> Result<SwitchState> {
        let stored = self.0.set_cli_agents(CliAgentsState { enabled: next.enabled, data_access: next.data_access })?;
        Ok(SwitchState { enabled: stored.enabled, data_access: stored.data_access })
    }
}

pub struct AppState {
    pub data: DataFolder,
    pub store: Arc<Store>,
    pub llm: Arc<Llm>,
    pub memory: Arc<Memory>,
    pub agents: Arc<CliAgents>,
    pub auth: OpenRouterAuth,
    /// Every request the Rust side makes goes through this: it follows the system proxy.
    pub fetch: SharedFetch,
    /// The saved theme ("light", "dark", or the system's), for a window made later.
    pub theme: Mutex<Option<String>>,
    pub zoom: Mutex<f64>,
    /// The link a context menu was opened on, until its item is chosen.
    pub menu_link: Mutex<Option<String>>,
    /// Resolved when the page says it has written what it had pending (window.rs).
    pub page_flushed: Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
    /// An update that is downloaded and waits to be installed (auto_update.rs).
    pub downloaded_update: Mutex<Option<(tauri_plugin_updater::Update, Vec<u8>)>>,
    /// Requests to a model that are under way, so that llm_stop can end one.
    pub requests: Mutex<HashMap<String, CancellationToken>>,
    // Paths the user actually picked in a file dialog. Files and folders are
    // kept in separate exact-match sets: picking a folder for data-folder
    // import must never grant file-import commands access to what is inside it.
    minted_files: Mutex<HashSet<PathBuf>>,
    minted_dirs: Mutex<HashSet<PathBuf>>,
}

fn absolute(path: &Path) -> PathBuf {
    resolve_path(Path::new(""), path)
}

impl AppState {
    /// Everything on `data`. `secrets` encrypts the stored API keys; none means they are stored as they are.
    pub fn new(data: DataFolder, fetch: SharedFetch, secrets: Option<Arc<dyn SecretBox>>) -> Result<Self> {
        let store = Arc::new(Store::new(data.clone(), secrets)?);
        let zoom = read_zoom(&data).unwrap_or(1.0);
        Ok(Self {
            llm: Arc::new(Llm::new(fetch.clone())),
            memory: Arc::new(Memory::new(data.clone())),
            agents: Arc::new(CliAgents::new(data.clone(), Arc::new(StoredSwitches(store.clone())))),
            auth: OpenRouterAuth::new(),
            store,
            data,
            fetch,
            theme: Mutex::default(),
            zoom: Mutex::new(zoom),
            menu_link: Mutex::default(),
            page_flushed: Mutex::default(),
            downloaded_update: Mutex::default(),
            requests: Mutex::default(),
            minted_files: Mutex::default(),
            minted_dirs: Mutex::default(),
        })
    }

    /// End every request to a model that is under way: nobody is left to receive it.
    pub fn stop_all_requests(&self) {
        for cancel in self.requests.lock().unwrap().values() {
            cancel.cancel();
        }
    }

    pub fn mint_file(&self, path: &Path) {
        self.minted_files.lock().unwrap().insert(absolute(path));
    }

    pub fn mint_dir(&self, path: &Path) {
        self.minted_dirs.lock().unwrap().insert(absolute(path));
    }

    /// Accept a path as picked, as the file or the folder it is. (The
    /// end-to-end tests hand paths in this way; the app itself mints what a
    /// dialog returned.)
    #[cfg_attr(not(feature = "e2e"), allow(dead_code))]
    pub fn mint(&self, path: &Path) {
        match std::fs::metadata(path) {
            Ok(meta) if meta.is_file() => self.mint_file(path),
            Ok(meta) if meta.is_dir() => self.mint_dir(path),
            _ => {}
        }
    }

    /// A file path the page sent, if the user picked exactly that file.
    pub fn minted_file(&self, path: &str) -> Result<PathBuf> {
        let resolved = absolute(Path::new(path));
        if self.minted_files.lock().unwrap().contains(&resolved) { Ok(resolved) } else { Err(Error::new(t("errors.pathNotMinted"))) }
    }

    /// A folder path the page sent, if the user picked exactly that folder.
    pub fn minted_dir(&self, path: &str) -> Result<PathBuf> {
        let resolved = absolute(Path::new(path));
        if self.minted_dirs.lock().unwrap().contains(&resolved) { Ok(resolved) } else { Err(Error::new(t("errors.pathNotMinted"))) }
    }

    /// Remember the zoom for the next launch (user/window.json).
    pub fn save_zoom(&self, zoom: f64) {
        let file = window_file(&self.data);
        let written = std::fs::create_dir_all(file.parent().expect("user/")).and_then(|()| {
            openchat_core::data_folder::write_file_atomic(&file, serde_json::json!({ "zoom": zoom }).to_string().as_bytes())
        });
        if let Err(err) = written {
            eprintln!("[window] could not save the zoom: {err}");
        }
    }
}

fn window_file(data: &DataFolder) -> PathBuf {
    data.root().join("user").join("window.json")
}

fn read_zoom(data: &DataFolder) -> Option<f64> {
    let text = std::fs::read_to_string(window_file(data)).ok()?;
    let zoom = serde_json::from_str::<serde_json::Value>(&text).ok()?.get("zoom")?.as_f64()?;
    (0.5..=3.0).contains(&zoom).then_some(zoom)
}

#[cfg(test)]
mod tests {
    use super::*;
    use openchat_core::http::{FetchError, Request, Response, fetch_fn};

    fn state(dir: &Path) -> AppState {
        let fetch = fetch_fn(|_: Request| async { Err::<Response, _>(FetchError::Network("no network in tests".into())) });
        AppState::new(DataFolder::new(dir), fetch, None).unwrap()
    }

    #[test]
    fn only_a_picked_path_is_accepted_and_a_folder_grants_nothing_inside_it() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("picked");
        std::fs::create_dir_all(&folder).unwrap();
        let inside = folder.join("inside.txt");
        let file = dir.path().join("file.txt");
        std::fs::write(&inside, "x").unwrap();
        std::fs::write(&file, "x").unwrap();
        let state = state(dir.path());

        assert!(state.minted_file(file.to_str().unwrap()).is_err());
        state.mint(&file);
        state.mint(&folder);
        state.mint(&dir.path().join("missing"));
        assert_eq!(state.minted_file(file.to_str().unwrap()).unwrap(), absolute(&file));
        assert_eq!(state.minted_dir(folder.to_str().unwrap()).unwrap(), absolute(&folder));
        // A picked folder is not a picked file, and neither covers what is inside
        assert!(state.minted_file(folder.to_str().unwrap()).is_err());
        assert!(state.minted_dir(file.to_str().unwrap()).is_err());
        assert!(state.minted_file(inside.to_str().unwrap()).is_err());
        assert!(state.minted_dir(dir.path().join("missing").to_str().unwrap()).is_err());
        // The same file by another spelling is the same file
        let roundabout = folder.join("..").join("file.txt");
        assert!(state.minted_file(roundabout.to_str().unwrap()).is_ok());
    }

    #[test]
    fn zoom_is_remembered_within_bounds() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(*state(dir.path()).zoom.lock().unwrap(), 1.0);
        state(dir.path()).save_zoom(1.21);
        assert_eq!(*state(dir.path()).zoom.lock().unwrap(), 1.21);
        std::fs::write(window_file(&DataFolder::new(dir.path())), r#"{"zoom": 40}"#).unwrap();
        assert_eq!(*state(dir.path()).zoom.lock().unwrap(), 1.0);
    }
}
