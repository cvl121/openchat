//! Where the data folder is.

use openchat_core::APP_NAME;
use std::path::PathBuf;
use tauri::Manager;

/// `--user-data-dir=<folder>` (or the folder as the next argument): a data
/// folder other than the user's own. The end-to-end tests start the app on a
/// throwaway one this way.
pub fn data_dir_argument() -> Option<PathBuf> {
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if let Some(dir) = arg.strip_prefix("--user-data-dir=") {
            return (!dir.is_empty()).then(|| PathBuf::from(dir));
        }
        if arg == "--user-data-dir" {
            return args.next().map(PathBuf::from);
        }
    }
    None
}

/// The user's data folder: the one the Electron versions of the app used
/// (Electron's userData), so that an update finds every conversation where
/// it was. macOS: ~/Library/Application Support/OpenChat; Windows:
/// %APPDATA%\OpenChat; Linux: $XDG_CONFIG_HOME/OpenChat (~/.config/OpenChat).
pub fn default_data_dir(app: &tauri::AppHandle) -> tauri::Result<PathBuf> {
    Ok(app.path().config_dir()?.join(APP_NAME))
}
