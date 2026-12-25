//! Which folder the app keeps its data in, and that one process at a time has it.
//!
//! The folder is the user's own ([`default_dir`]) unless the command line names another
//! ([`from_arguments`]). What is inside it, and the safe ways to build a path into it, is
//! `openchat_core::data_folder`; this module only decides where it is.

use openchat_core::APP_NAME;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use tauri::Manager;

/// Extract `--user-data-dir=<folder>` or `--user-data-dir <folder>` from an argument iterator,
/// operating on raw OS strings so non-UTF-8 arguments elsewhere on the command line cannot
/// panic startup, and ignoring empty values (`""`) so they never resolve to the working
/// directory.
fn parse_arguments<I: IntoIterator<Item = OsString>>(args: I) -> Option<PathBuf> {
    let mut args = args.into_iter().skip(1);
    let prefix = "--user-data-dir=";
    while let Some(arg) = args.next() {
        if arg == OsStr::new("--user-data-dir") {
            return args.next().filter(|dir| !dir.is_empty()).map(PathBuf::from);
        }
        let raw = arg.as_encoded_bytes();
        if let Some(rest) = raw.strip_prefix(prefix.as_bytes()) {
            // SAFETY: `prefix` is ASCII (`--user-data-dir=`), which is a valid boundary in
            // OsStr's platform-specific encoding.
            let dir = unsafe { OsStr::from_encoded_bytes_unchecked(rest) };
            return (!dir.is_empty()).then(|| PathBuf::from(dir));
        }
    }
    None
}

/// The folder named on the command line, if one is: `--user-data-dir=<folder>`, or
/// `--user-data-dir <folder>`. The flag names the data folder. With it the app runs on that
/// folder and leaves the user's own alone, which is how the end-to-end tests start the app on
/// a throwaway one, and how a developer tries something without touching real conversations
/// (`npm start -- -- --user-data-dir=<folder>`).
pub fn from_arguments() -> Option<PathBuf> {
    parse_arguments(std::env::args_os())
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
    if locked {
        // Kept open for as long as the process lives
        std::mem::forget(file);
    }
    locked
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_custom_data_dir_without_panicking_or_accepting_empty_paths() {
        let parse = |items: &[&str]| parse_arguments(items.iter().map(OsString::from));
        assert_eq!(parse(&["openchat"]), None);
        assert_eq!(parse(&["openchat", "--user-data-dir=/tmp/oc"]), Some(PathBuf::from("/tmp/oc")));
        assert_eq!(parse(&["openchat", "--user-data-dir", "/tmp/oc"]), Some(PathBuf::from("/tmp/oc")));
        assert_eq!(parse(&["openchat", "--user-data-dir="]), None);
        assert_eq!(parse(&["openchat", "--user-data-dir", ""]), None);
        assert_eq!(parse(&["openchat", "--user-data-dir"]), None);
    }
}
