//! The paths the user has picked in a file dialog, and the check every path from the page has
//! to pass.
//!
//! The page is not trusted, and it names files by path: "import this conversation", "add these
//! documents", "import that data folder". If a command read whatever path it was sent, script
//! running in the page could have any file of the user's read. So a path from the page counts
//! only if the user picked exactly that path in a native dialog, which the page can neither
//! draw nor click.
//!
//! The word used for it in this code is **mint**. To mint a path is to record that the user
//! picked it; a minted path is one on record. The two dialog commands
//! (`commands/dialogs.rs`) are the only place in a shipped build where a path is minted: they
//! mint what the dialog returned before they hand it to the page. A command that is later sent
//! a path asks [`PickedPaths::minted_file`] or [`PickedPaths::minted_dir`], and works on the
//! path it gets back, never on the page's text. A path that is not on record fails with the
//! message of `errors.pathNotMinted`.
//!
//! Where a file is saved is not covered here because it never comes from the page: a command
//! that writes outside the data folder asks for the place in a save dialog of its own
//! (`commands::dialogs::save_dialog`).
//!
//! The record lasts as long as the app runs and is never written to disk.

use openchat_core::data_folder::resolve_path;
use openchat_core::{Error, Result, t};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// The record of what the user picked. Files and folders are kept in separate sets, and both
/// are matched exactly: picking a folder (for a data-folder import) must never let a command
/// that takes a file read what is inside it.
#[derive(Default)]
pub struct PickedPaths {
    /// The files, each as [`absolute`] gives it.
    files: Mutex<HashSet<PathBuf>>,
    /// The folders, likewise.
    dirs: Mutex<HashSet<PathBuf>>,
}

/// `path` made absolute, with every `.` and `..` worked out by name alone (nothing on disk is
/// looked at). Paths are recorded and compared in this form, so the same file by another
/// spelling is the same file.
fn absolute(path: &Path) -> PathBuf {
    resolve_path(Path::new(""), path)
}

impl PickedPaths {
    /// Record a file the user picked in a dialog.
    pub fn mint_file(&self, path: &Path) {
        self.files.lock().unwrap().insert(absolute(path));
    }

    /// Record a folder the user picked in a dialog.
    pub fn mint_dir(&self, path: &Path) {
        self.dirs.lock().unwrap().insert(absolute(path));
    }

    /// Record a path as picked, as the file or the folder it is on disk; a path that does not
    /// exist is not recorded. Only the end-to-end tests come this way (`e2e.rs`): they cannot
    /// drive a native dialog, so they say which path the user "picked". The app itself mints
    /// what a dialog returned, with the two functions above.
    #[cfg_attr(not(feature = "e2e"), allow(dead_code))]
    pub fn mint(&self, path: &Path) {
        match std::fs::metadata(path) {
            Ok(meta) if meta.is_file() => self.mint_file(path),
            Ok(meta) if meta.is_dir() => self.mint_dir(path),
            _ => {}
        }
    }

    /// The file a path from the page names, if the user picked exactly that file. The result is
    /// the path to work on. Fails with the user-facing message when it was not picked.
    pub fn minted_file(&self, path: &str) -> Result<PathBuf> {
        let resolved = absolute(Path::new(path));
        if self.files.lock().unwrap().contains(&resolved) { Ok(resolved) } else { Err(Error::new(t("errors.pathNotMinted"))) }
    }

    /// The folder a path from the page names, if the user picked exactly that folder. Fails
    /// with the user-facing message when it was not picked.
    pub fn minted_dir(&self, path: &str) -> Result<PathBuf> {
        let resolved = absolute(Path::new(path));
        if self.dirs.lock().unwrap().contains(&resolved) { Ok(resolved) } else { Err(Error::new(t("errors.pathNotMinted"))) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_picked_path_is_accepted_and_a_folder_grants_nothing_inside_it() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("picked");
        std::fs::create_dir_all(&folder).unwrap();
        let inside = folder.join("inside.txt");
        let file = dir.path().join("file.txt");
        std::fs::write(&inside, "x").unwrap();
        std::fs::write(&file, "x").unwrap();
        let picked = PickedPaths::default();

        assert!(picked.minted_file(file.to_str().unwrap()).is_err());
        picked.mint(&file);
        picked.mint(&folder);
        picked.mint(&dir.path().join("missing"));
        assert_eq!(picked.minted_file(file.to_str().unwrap()).unwrap(), absolute(&file));
        assert_eq!(picked.minted_dir(folder.to_str().unwrap()).unwrap(), absolute(&folder));
        // A picked folder is not a picked file, and neither covers what is inside
        assert!(picked.minted_file(folder.to_str().unwrap()).is_err());
        assert!(picked.minted_dir(file.to_str().unwrap()).is_err());
        assert!(picked.minted_file(inside.to_str().unwrap()).is_err());
        assert!(picked.minted_dir(dir.path().join("missing").to_str().unwrap()).is_err());
        // The same file by another spelling is the same file
        let roundabout = folder.join("..").join("file.txt");
        assert!(picked.minted_file(roundabout.to_str().unwrap()).is_ok());
    }
}
