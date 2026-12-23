//! The app's store: what OpenChat keeps on disk for the user, behind one [`Store`] that is
//! built over a data folder (`openchat_core::DataFolder`, which says where each folder is and
//! how a file goes to the trash).
//!
//! Free of Tauri, so the tests run it alone: build a `Store` over a temporary
//! folder. Nothing here is global: two stores over two folders do not know of
//! each other.
//!
//! Every call blocks until its file work is done; the app calls from threads
//! that may block. Documents whose shape the page owns (the settings, a
//! conversation's header and messages, a preset) are JSON values here, so a
//! field this code has never heard of survives being read and written back.
//!
//! # The modules
//!
//! All of them are private: the crate's interface is [`Store`], its methods, and the types
//! those return, exported below. Each module adds its methods to `Store` in an `impl` block of
//! its own.
//!
//! What is stored, one module for each folder of the data folder that this crate owns:
//! - `settings`: `user/settings.json`. Loading and saving, the API keys (encrypted where the
//!   system has a key store), the command-line agent switches; the list of settings with
//!   their defaults in its submodule `defaults`.
//! - `chats`: `chats/<folder>/*.jsonl`, the conversations. The file format, the order
//!   operations run in, list, create, load, append, rewrite, delete; search, export and import
//!   in its submodules.
//! - `presets`: `presets/*.json`, named sets of generation parameters.
//! - `uploads`: `uploads/`, the files attached to messages and the images models generate.
//! - `data_folder_import`: taking in the conversations, presets, documents and uploads of
//!   another data folder.
//!
//! What those are built on:
//! - `json_format`: how JSON is written to disk (the file-format invariant), and `Object`.
//! - `js_compat`: reading the page's loosely typed values the way the page reads them.
//! - `file_names`: a path's last part and extension, the names in a folder, random suffixes.
//!
//! # What a `true` result means
//!
//! Several methods return `Result<bool>` whose only success value is `true` (saving, deleting,
//! exporting). There is no `false` case to look for. The value is the one the page's command
//! resolves to, and the app passes it through as it is; failure is always the `Err`.
//!
//! # Tests
//!
//! Private helpers and the exact bytes of a file are tested next to the code, in each module.
//! What the store does through its public interface is tested in `tests/storage/`, one file
//! for each subject.

mod chats;
mod data_folder_import;
mod file_names;
mod js_compat;
mod json_format;
mod presets;
mod settings;
mod uploads;

pub use chats::{ChatListEntry, ImportedChat, LoadedChat, NewChat, QUIT_FLUSH, SearchHit};
pub use data_folder_import::ImportCounts;
pub use presets::Preset;
pub use settings::{CliAgentsState, default_settings};
pub use uploads::{UploadData, UploadInfo, UploadKind};

use openchat_core::secrets::SecretBox;
use openchat_core::{DataFolder, Result};
use std::fs;
use std::sync::{Arc, Mutex};

/// The store over one data folder. Shared as `Arc<Store>`; every method takes `&self`, and any
/// number of threads may call at once.
pub struct Store {
    /// Where the folders are, and how a deleted file goes to the trash.
    data: DataFolder,
    /// Encryption of the API keys with a key the operating system keeps.
    /// `None` = the keys are stored in plain text.
    secrets: Option<Arc<dyn SecretBox>>,
    /// What is remembered about the settings file between calls. The lock is also what makes
    /// reading and writing that file happen one at a time.
    settings: Mutex<settings::SettingsState>,
    /// The locks and the bookkeeping of the conversation files.
    chats: chats::ChatState,
}

impl std::fmt::Debug for Store {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Store").field("data", &self.data).field("secrets", &self.secrets.is_some()).finish()
    }
}

impl Store {
    /// Point a store at a data folder and create what is missing in it.
    /// `secrets` is the operating system's key store, handed in by the app;
    /// without it API keys are kept in plain text. Tests call this with a
    /// temporary folder.
    ///
    /// The folders made are the four this crate owns: `chats/`, `user/`, `presets/` and
    /// `uploads/` (`chats/Assistant/` follows with the first conversation). Nothing else in
    /// the data folder is created, read or changed here, with one exception: preset files
    /// whose name is not a safe one are renamed (see `presets`), and a failure of that is
    /// logged, not returned.
    ///
    /// Fails when a folder cannot be created.
    pub fn new(data: DataFolder, secrets: Option<Arc<dyn SecretBox>>) -> Result<Self> {
        fs::create_dir_all(data.root())?;
        for dir in [data.chats_root(), data.user_dir(), data.presets_dir(), data.uploads_dir()] {
            fs::create_dir_all(dir)?;
        }
        let store = Self { data, secrets, settings: Mutex::default(), chats: chats::ChatState::default() };
        // Startup must never fail over a cosmetic rename
        if let Err(err) = store.rename_preset_files_to_safe_names() {
            eprintln!("[storage] legacy name migration failed: {err}");
        }
        Ok(store)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_store_is_shared_between_threads() {
        fn shared<T: Send + Sync>() {}
        shared::<Store>();
    }
}
