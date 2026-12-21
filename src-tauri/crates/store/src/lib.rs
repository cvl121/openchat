//! The app's store: settings (settings.rs), conversations (chats.rs), uploads
//! (uploads.rs), presets (presets.rs) and the import of another data folder
//! (import.rs), all of it in one `Store` that is built over a data folder
//! (`openchat_core::DataFolder`, which also knows where the trash is).
//!
//! Free of Tauri, so the tests run it alone: build a `Store` over a temporary
//! folder. Nothing here is global: two stores over two folders do not know of
//! each other.
//!
//! Every call blocks until its file work is done; the app calls from threads
//! that may block. Documents whose shape the page owns (the settings, a
//! conversation's header and messages, a preset) are JSON values here, so a
//! field this code has never heard of survives being read and written back.

mod chats;
mod import;
mod js;
mod presets;
mod settings;
mod uploads;

pub use chats::{ChatListEntry, ImportedChat, LoadedChat, NewChat, QUIT_FLUSH, SearchHit};
pub use import::ImportCounts;
pub use presets::{Preset, map_st_preset};
pub use settings::{CliAgentsState, default_generation_params, default_settings};
pub use uploads::{UploadData, UploadInfo};

/// Make a name safe to use as a file or directory name (the store's callers need it too).
pub use openchat_core::filenames::sanitize_filename;

use openchat_core::data_folder::safe_child;
use openchat_core::secrets::SecretBox;
use openchat_core::{DataFolder, Result};
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

const SUBDIRS: [&str; 4] = ["chats", "user", "presets", "uploads"];

/// The store over one data folder. Shared as `Arc<Store>`; every method takes `&self`.
pub struct Store {
    data: DataFolder,
    /// Encryption of the API keys with a key the operating system keeps.
    /// `None` = the keys are stored in plain text.
    secrets: Option<Arc<dyn SecretBox>>,
    settings: Mutex<settings::SettingsState>,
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
    pub fn new(data: DataFolder, secrets: Option<Arc<dyn SecretBox>>) -> Result<Self> {
        fs::create_dir_all(data.root())?;
        for sub in SUBDIRS {
            fs::create_dir_all(data.root().join(sub))?;
        }
        let store = Self { data, secrets, settings: Mutex::default(), chats: chats::ChatState::default() };
        // Startup must never fail over a cosmetic rename
        if let Err(err) = store.migrate_legacy_names() {
            eprintln!("[storage] legacy name migration failed: {err}");
        }
        Ok(store)
    }

    /// The data folder this store is over.
    pub fn data_folder(&self) -> &DataFolder {
        &self.data
    }

    fn presets_dir(&self) -> PathBuf {
        self.data.root().join("presets")
    }

    /// One-time rename of preset files created under an older, looser
    /// `sanitize_filename` (trailing dots, Windows device names): lookups go
    /// through today's sanitizer, so a file still called "Dr..json" would
    /// never be found again. Runs at every startup and does nothing once the
    /// names agree. Never overwrites: a preset whose target is taken stays
    /// where it is.
    pub fn migrate_legacy_names(&self) -> Result<()> {
        let dir = self.presets_dir();
        for file in file_names(&dir)? {
            if !has_extension(&file, ".json") {
                continue;
            }
            let wanted = format!("{}.json", sanitize_filename(&file[..file.len() - ".json".len()]));
            if wanted == file {
                continue;
            }
            let renamed = safe_child(&dir, &wanted).and_then(|dest| {
                if dest.exists() {
                    eprintln!("[storage] preset \"{file}\" not renamed: \"{wanted}\" already exists");
                    return Ok(());
                }
                Ok(fs::rename(dir.join(&file), dest)?)
            });
            if let Err(err) = renamed {
                eprintln!("[storage] could not migrate preset \"{file}\": {err}");
            }
        }
        Ok(())
    }
}

/// A lock that a panic elsewhere has not made useless: what it guards is
/// small bookkeeping, and every change to it is complete before the next
/// thing that could fail.
pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The names in a folder, in the order the system gives them.
pub(crate) fn file_names(dir: &std::path::Path) -> std::io::Result<Vec<String>> {
    fs::read_dir(dir)?.map(|entry| Ok(entry?.file_name().to_string_lossy().into_owned())).collect()
}

/// Whether `name` ends in `extension` (given in lower case, with its dot), in any case.
pub(crate) fn has_extension(name: &str, extension: &str) -> bool {
    name.len() >= extension.len()
        && name.is_char_boundary(name.len() - extension.len())
        && name[name.len() - extension.len()..].eq_ignore_ascii_case(extension)
}

/// Eight random hexadecimal digits: what tells apart two files made in the same second.
pub(crate) fn short_id() -> String {
    let mut id = uuid::Uuid::new_v4().simple().to_string();
    id.truncate(8);
    id
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_store_is_shared_between_threads() {
        fn shared<T: Send + Sync>() {}
        shared::<Store>();
    }

    #[test]
    fn extensions_match_in_any_case_and_never_inside_a_character() {
        assert!(has_extension("a.json", ".json"));
        assert!(has_extension("UPPER.JSON", ".json"));
        assert!(has_extension(".json", ".json"));
        assert!(!has_extension("json", ".json"));
        assert!(!has_extension("a.jsonl", ".json"));
        assert!(!has_extension("日本語", ".json"));
        assert!(!has_extension("éjson", ".json"));
    }

    #[test]
    fn short_ids_are_eight_hex_digits() {
        let id = short_id();
        assert_eq!(id.len(), 8);
        assert!(id.bytes().all(|b| b.is_ascii_hexdigit()));
    }
}
