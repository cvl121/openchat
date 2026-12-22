//! Which folder the app keeps its data in, and that one process at a time has it.
//!
//! The folder is the user's own ([`default_dir`]) unless the command line names another
//! ([`from_arguments`]). What is inside it, and the safe ways to build a path into it, is
//! `openchat_core::data_folder`; this module only decides where it is.

use openchat_core::APP_NAME;
use std::path::{Path, PathBuf};
use tauri::Manager;

/// The folder named on the command line, if one is: `--user-data-dir=<folder>`, or
/// `--user-data-dir <folder>`. The flag names the data folder. With it the app runs on that
/// folder and leaves the user's own alone, which is how the end-to-end tests start the app on
/// a throwaway one, and how a developer tries something without touching real conversations
/// (`npm start -- -- --user-data-dir=<folder>`).
pub fn from_arguments() -> Option<PathBuf> {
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

/// The user's data folder: the system's configuration directory, plus the app's name.
///
/// - macOS: `~/Library/Application Support/OpenChat`
/// - Windows: `%APPDATA%\OpenChat`
/// - Linux: `$XDG_CONFIG_HOME/OpenChat` (`~/.config/OpenChat`)
///
/// It must not move. Data folders in the field are in this place, and a new version has to
/// find every conversation where the last one left it. It is deliberately not the directory
/// Tauri offers for an app's data, which is named after the bundle identifier
/// (`com.openchat.app`) and is somewhere else.
pub fn default_dir(app: &tauri::AppHandle) -> tauri::Result<PathBuf> {
    Ok(app.path().config_dir()?.join(APP_NAME))
}

/// Take the lock on a data folder named on the command line. False when another process holds
/// it: the caller then exits.
///
/// One process per data folder is a rule the storage depends on. A second process would hold
/// its own copy of the settings and write the whole file back on every change, silently
/// undoing whatever the first one saved in between, and both would append to the same
/// conversation files.
///
/// The user's own folder is guarded another way, by the single-instance plugin (`lib.rs`),
/// which also brings the running app's window to the front. That plugin knows one instance of
/// the app, not one per folder, so a folder named on the command line gets this lock instead:
/// a file `.instance.lock` in it, locked for as long as the process lives.
///
/// A folder in which the lock file cannot be made or opened counts as free. The lock is there
/// to keep a second process out, not to judge whether the folder can be written.
pub fn lock(dir: &Path) -> bool {
    let Ok(()) = std::fs::create_dir_all(dir) else { return true };
    let Ok(file) = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(dir.join(".instance.lock")) else {
        return true;
    };
    let locked = file.try_lock().is_ok();
    // Kept open for as long as the process lives
    std::mem::forget(file);
    locked
}
