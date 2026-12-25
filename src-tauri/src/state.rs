//! What the commands share: one [`AppState`], made at startup (`lib.rs`) and handed to Tauri,
//! which gives it to every command that asks for `State<'_, AppState>`.
//!
//! It holds the app's parts, each built over the same data folder (the settings and
//! conversations, the providers, recall, the command-line agents, the sign-in), the paths the
//! user has picked, the requests that are under way, and the few things the window, the menu
//! and the updater remember between two calls.

use crate::picked_paths::PickedPaths;
use openchat_agents::{CliAgents, SwitchState, Switches};
use openchat_auth::OpenRouterAuth;
use openchat_core::http::SharedFetch;
use openchat_core::secrets::SecretBox;
use openchat_core::{CancellationToken, DataFolder, Result};
use openchat_llm::Llm;
use openchat_memory::Memory;
use openchat_store::{CliAgentsState, Store};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::Mutex;

/// The command-line agent switches, as `openchat-agents` reads and changes them
/// ([`Switches`]), kept where they are stored: in the settings file, which only the store
/// writes. The two crates do not know each other, so the app joins them here. Going through
/// the store's `set_cli_agents` is what keeps the rule that a save from the page never changes
/// a switch.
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

/// Everything the commands, the window and the menu share. There is one for the life of the
/// app; each field that changes is behind its own lock.
pub struct AppState {
    /// The data folder: where each of its folders is, and the delete that goes to the trash.
    pub data: DataFolder,
    /// What is kept on disk for the user: settings and API keys, conversations, presets,
    /// uploads (`openchat-store`).
    pub store: Arc<Store>,
    /// Requests to the providers reached over an API (`openchat-llm`).
    pub llm: Arc<Llm>,
    /// Recall: the index over conversations and documents, and the document library
    /// (`openchat-memory`).
    pub memory: Arc<Memory>,
    /// The command-line agents the user installed (`openchat-agents`).
    pub agents: Arc<CliAgents>,
    /// The OpenRouter browser sign-in, and the one that is in progress (`openchat-auth`).
    pub auth: OpenRouterAuth,
    /// Every request the Rust side makes goes through this: it follows the system proxy.
    pub fetch: SharedFetch,
    /// The paths the user picked in a file dialog: the only paths from the page that a command
    /// accepts (`picked_paths.rs`).
    pub picked: PickedPaths,
    /// The saved theme ("light", "dark", or the system's), for a window made later.
    pub theme: Mutex<Option<String>>,
    /// The window's zoom factor (1 is no zoom), changed from the View menu and remembered
    /// between launches (`window.rs`).
    pub zoom: Mutex<f64>,
    /// The link a context menu was opened on, until its item is chosen.
    pub menu_link: Mutex<Option<String>>,
    /// Kept alive across calls so Linux X11/Wayland clipboard selection ownership persists.
    pub clipboard: Mutex<Option<arboard::Clipboard>>,
    /// Resolved when the page says it has written what it had pending (window.rs).
    pub page_flushed: Mutex<Vec<tokio::sync::oneshot::Sender<()>>>,
    /// An update that is downloaded and waits to be installed (updates.rs).
    pub downloaded_update: Mutex<Option<(tauri_plugin_updater::Update, Vec<u8>)>>,
    /// Requests to a model that are under way, by request id, so that llm_stop can end one.
    pub requests: Mutex<HashMap<String, CancellationToken>>,
}

impl AppState {
    /// Everything on `data`. `secrets` encrypts the stored API keys; none means they are stored as they are.
    /// Fails when the store cannot create what is missing in the data folder.
    pub fn new(data: DataFolder, fetch: SharedFetch, secrets: Option<Arc<dyn SecretBox>>) -> Result<Self> {
        let store = Arc::new(Store::new(data.clone(), secrets)?);
        let zoom = crate::window::saved_zoom(&data);
        Ok(Self {
            llm: Arc::new(Llm::new(fetch.clone())),
            memory: Arc::new(Memory::new(data.clone())),
            agents: Arc::new(CliAgents::new(data.clone(), Arc::new(StoredSwitches(store.clone())))),
            auth: OpenRouterAuth::new(),
            store,
            data,
            fetch,
            picked: PickedPaths::default(),
            theme: Mutex::default(),
            zoom: Mutex::new(zoom),
            menu_link: Mutex::default(),
            clipboard: Mutex::default(),
            page_flushed: Mutex::default(),
            downloaded_update: Mutex::default(),
            requests: Mutex::default(),
        })
    }

    /// End every request to a model that is under way: nobody is left to receive it.
    pub fn stop_all_requests(&self) {
        for cancel in self.requests.lock().unwrap().values() {
            cancel.cancel();
        }
    }

    /// Put `text` on the system clipboard, keeping the handle alive so selection-based Linux
    /// clipboards continue serving paste requests after the command returns.
    pub fn copy_text(&self, text: String) -> std::result::Result<(), arboard::Error> {
        let mut slot = self.clipboard.lock().unwrap();
        if let Some(clipboard) = slot.as_mut() {
            if clipboard.set_text(text.clone()).is_ok() {
                return Ok(());
            }
            *slot = None;
        }
        let mut clipboard = arboard::Clipboard::new()?;
        clipboard.set_text(text)?;
        *slot = Some(clipboard);
        Ok(())
    }
}
