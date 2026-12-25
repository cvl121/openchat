//! The data folder: where it is, the folders inside it, and the three file operations everything
//! else is built on (a child path that cannot leave its folder, an atomic write, a delete that
//! goes to the trash).
//!
//! The layout, with the accessor of [`DataFolder`] that names each folder:
//!
//! ```text
//! <data folder>/                                                      root
//!   chats/            the conversation folders                        chats_root
//!     Assistant/      conversations, one .jsonl file each             assistant_chats_dir
//!   user/             settings.json (with the API keys), window.json  user_dir
//!   presets/          generation presets, one .json file each         presets_dir
//!   uploads/          attachments and generated images                uploads_dir
//!   documents/        the document library                            documents_dir
//!   index/            memory.db: the recall index, derived data       index_dir
//!   agent-workspace/  where command-line agents are started           agent_workspace_dir
//! ```
//!
//! `openchat-store` owns `chats/`, `user/`, `presets/` and `uploads/` (the app itself writes
//! `user/window.json`); `openchat-memory` owns `documents/` and `index/`; `openchat-agents` owns
//! `agent-workspace/`. A folder is made by the crate that owns it: an accessor here only says
//! where it is.
//!
//! A data folder that an older version of the app made may also hold `characters/`, `worlds/`,
//! `User Avatars/`, `user/personas.json` and other folders under `chats/`. Nothing in this app
//! reads, writes, moves or deletes any of them.

use crate::error::{Error, Result};
use crate::filenames::sanitize_filename;
use crate::shared::names::ASSISTANT_NAME;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

/// Moves a file to the operating system's trash. The app hands one in
/// ([`DataFolder::with_trash`]); this crate has none of its own.
pub type TrashFn = Arc<dyn Fn(&Path) -> io::Result<()> + Send + Sync>;

/// The data folder. Cheap to clone; every store is given one.
#[derive(Clone)]
pub struct DataFolder {
    root: PathBuf,
    trash: Option<TrashFn>,
}

impl std::fmt::Debug for DataFolder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DataFolder").field("root", &self.root).field("trash", &self.trash.is_some()).finish()
    }
}

impl DataFolder {
    /// The data folder at `root`. Deleted files are removed for good until
    /// `with_trash` says how they are moved to the trash instead.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: absolute(&root.into()), trash: None }
    }

    /// Deletions go to the operating system's trash, so a misclick can be undone.
    pub fn with_trash(mut self, trash: TrashFn) -> Self {
        self.trash = Some(trash);
        self
    }

    /// The data folder itself, as an absolute path without `.` or `..` in it (see
    /// [`resolve_path`]), whatever form the path given to [`DataFolder::new`] had. Every other
    /// path of the folder starts with it, which is what [`DataFolder::resolve`] compares.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// `chats/`: the parent of the conversation folders. This app keeps every conversation in
    /// one of them ([`DataFolder::assistant_chats_dir`]) and leaves the others alone.
    pub fn chats_root(&self) -> PathBuf {
        self.root.join("chats")
    }

    /// `chats/Assistant/`: where the conversations are. Every one of them is with the built-in
    /// assistant, whose name is the folder's.
    pub fn assistant_chats_dir(&self) -> PathBuf {
        self.chats_root().join(ASSISTANT_NAME)
    }

    /// `user/`: where the settings (`settings.json`, which holds the API keys) and the window's
    /// zoom (`window.json`) are. No command-line agent is ever allowed to read it.
    pub fn user_dir(&self) -> PathBuf {
        self.root.join("user")
    }

    /// `presets/`: where the generation presets are.
    pub fn presets_dir(&self) -> PathBuf {
        self.root.join("presets")
    }

    /// `uploads/`: where message attachments and generated images are.
    pub fn uploads_dir(&self) -> PathBuf {
        self.root.join("uploads")
    }

    /// `documents/`: where the document library is.
    pub fn documents_dir(&self) -> PathBuf {
        self.root.join("documents")
    }

    /// `index/`: where the recall index (`memory.db`) is. Everything in it is derived from the
    /// conversations and the documents and can be built again from them.
    pub fn index_dir(&self) -> PathBuf {
        self.root.join("index")
    }

    /// `agent-workspace/`: the working directory a command-line agent is started in. It is an
    /// empty folder of the app's own, so that a program starts among none of the user's files.
    pub fn agent_workspace_dir(&self) -> PathBuf {
        self.root.join("agent-workspace")
    }

    /// A path given relative to the data folder, as an absolute one. Fails if it would leave
    /// the folder, or is the folder itself.
    pub fn resolve(&self, relative: &str) -> Result<PathBuf> {
        let resolved = resolve_path(&self.root, Path::new(relative));
        if resolved == self.root || !resolved.starts_with(&self.root) {
            return Err(Error::new("Path escapes data directory"));
        }
        Ok(resolved)
    }

    /// Move a file to the trash (or delete it where there is none, or the trash refuses it). A
    /// file that is not there is not an error.
    ///
    /// `full` is the file's whole path, and the caller has already made sure it is the file that
    /// is meant: this function does not check that the path is inside the data folder. Build it
    /// with [`safe_child`], [`listed_child`] or [`DataFolder::resolve`]. It is for a file: a
    /// folder would go to the trash where there is one, and fail to be deleted where there is
    /// none.
    pub fn remove_file(&self, full: &Path) -> io::Result<()> {
        let meta = match fs::symlink_metadata(full) {
            Ok(meta) => meta,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(err) => return Err(err),
        };
        if meta.is_dir() {
            return Err(io::Error::other("refusing to remove a directory"));
        }
        if let Some(trash) = &self.trash {
            // e.g. no trash on this filesystem: delete instead
            if trash(full).is_ok() {
                return Ok(());
            }
        }
        match fs::remove_file(full) {
            Err(err) if err.kind() != io::ErrorKind::NotFound => Err(err),
            _ => Ok(()),
        }
    }
}

/// `base` joined with `path`, made absolute, with every `.` and `..` worked out by name alone.
/// An absolute `path` stands on its own, and a relative `base` starts at the current directory.
///
/// Nothing on disk is looked at: the path need not exist, and no symbolic link is followed.
/// That is the point. The result is what two paths are compared by ("is this one inside that
/// one"), a file that is about to be written has to be judged before it exists, and the same
/// text must always give the same path.
pub fn resolve_path(base: &Path, path: &Path) -> PathBuf {
    let joined = base.join(path);
    let absolute = if joined.is_absolute() { joined } else { std::path::absolute(&joined).unwrap_or(joined) };
    let mut out = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                // ".." at the root stays at the root
                if matches!(out.components().next_back(), Some(Component::Normal(_))) {
                    out.pop();
                }
            }
            other => out.push(other),
        }
    }
    out
}

/// `path` as [`resolve_path`] gives it when there is no base: absolute (from the current
/// directory if it was relative) and without `.` or `..`. Two paths that went through here name
/// the same place exactly when they are equal, links aside.
fn absolute(path: &Path) -> PathBuf {
    resolve_path(Path::new(""), path)
}

/// Join `name` onto `parent` and make sure the result is strictly inside it.
/// Every path built from a name a caller supplied (a conversation, a preset,
/// an upload, a document) goes through here, so a name that survives
/// `sanitize_filename` but still leads elsewhere ("..", an absolute path)
/// fails instead of touching the wrong file.
pub fn safe_child(parent: &Path, name: &str) -> Result<PathBuf> {
    let root = absolute(parent);
    let full = resolve_path(&root, Path::new(name));
    if full == root || !full.starts_with(&root) {
        return Err(Error::new("Path escapes its directory"));
    }
    Ok(full)
}

/// Whether `name` holds a character no file name can have, or one that would make it a path.
fn not_a_name(name: &str) -> bool {
    if cfg!(windows) { name.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|']) } else { name.contains('/') }
}

/// The path of a file in `parent`, given the name the folder's own listing has
/// for it. Such a name is used as it is: a file that came from elsewhere (an
/// import, a copy by hand) may be called something `sanitize_filename` would
/// change ("Is it 2:1?.jsonl"), and changing it would name a file that is not
/// there. Only a name no file can have goes through the sanitizer. Either way
/// the result is inside `parent`, or this fails.
pub fn listed_child(parent: &Path, name: &str) -> Result<PathBuf> {
    if not_a_name(name) { safe_child(parent, &sanitize_filename(name)) } else { safe_child(parent, name) }
}

/// Rename over the target. On Windows the move fails for a moment while
/// another handle (recall indexing, antivirus) holds either file: try again.
fn rename_replacing(tmp: &Path, dest: &Path) -> io::Result<()> {
    if !cfg!(windows) {
        return fs::rename(tmp, dest);
    }
    let mut attempt: u32 = 0;
    loop {
        match fs::rename(tmp, dest) {
            Ok(()) => return Ok(()),
            // ERROR_ACCESS_DENIED, ERROR_SHARING_VIOLATION, ERROR_LOCK_VIOLATION
            Err(err) if attempt < 5 && matches!(err.raw_os_error(), Some(5 | 32 | 33)) => {
                attempt += 1;
                std::thread::sleep(std::time::Duration::from_millis(15 * u64::from(attempt)));
            }
            Err(err) => return Err(err),
        }
    }
}

/// Write a file atomically: write a temporary sibling, then rename it over the
/// target. A reader (or a crash) never sees a half-written file: the
/// destination holds either the old contents or the new ones.
pub fn write_file_atomic(path: &Path, data: &[u8]) -> io::Result<()> {
    let suffix = uuid::Uuid::new_v4().simple().to_string();
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(format!(".{}.tmp", &suffix[..8]));
    let tmp = PathBuf::from(tmp);
    let written = (|| {
        let mut file = File::create(&tmp)?;
        // All of it or an error: a disk that fills up must not leave a
        // cut-off file to be renamed into place
        file.write_all(data)?;
        // Before the rename: without it a power loss can leave the rename
        // done and the data not
        file.sync_all()?;
        drop(file);
        rename_replacing(&tmp, path)
    })();
    if written.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    written
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn names_the_folders() {
        let dir = tempfile::tempdir().unwrap();
        let data = DataFolder::new(dir.path());
        assert_eq!(data.chats_root(), data.root().join("chats"));
        assert_eq!(data.assistant_chats_dir(), data.root().join("chats").join("Assistant"));
        assert_eq!(data.user_dir(), data.root().join("user"));
        assert_eq!(data.presets_dir(), data.root().join("presets"));
        assert_eq!(data.uploads_dir(), data.root().join("uploads"));
        assert_eq!(data.documents_dir(), data.root().join("documents"));
        assert_eq!(data.index_dir(), data.root().join("index"));
        assert_eq!(data.agent_workspace_dir(), data.root().join("agent-workspace"));
    }

    #[test]
    fn resolve_stays_inside_the_data_folder() {
        let dir = tempfile::tempdir().unwrap();
        let data = DataFolder::new(dir.path());
        assert_eq!(data.resolve("uploads/a.png").unwrap(), data.root().join("uploads").join("a.png"));
        assert_eq!(data.resolve("uploads/../uploads/a.png").unwrap(), data.root().join("uploads").join("a.png"));
        for bad in ["..", "../other", "uploads/../../x", "", "."] {
            assert!(data.resolve(bad).is_err(), "{bad:?}");
        }
        let outside = std::env::temp_dir().join("elsewhere.txt");
        assert!(data.resolve(outside.to_str().unwrap()).is_err());
    }

    #[test]
    fn safe_child_refuses_what_leaves_the_folder() {
        let dir = tempfile::tempdir().unwrap();
        let parent = dir.path();
        assert_eq!(safe_child(parent, "a.txt").unwrap(), absolute(parent).join("a.txt"));
        assert_eq!(safe_child(parent, "sub/../b.txt").unwrap(), absolute(parent).join("b.txt"));
        for bad in ["", ".", "..", "../x", "a/../..", "a/../../x"] {
            assert_eq!(safe_child(parent, bad).unwrap_err().message(), "Path escapes its directory", "{bad:?}");
        }
        let absolute = std::env::temp_dir().join("x");
        assert!(safe_child(parent, absolute.to_str().unwrap()).is_err());
    }

    #[test]
    fn listed_child_keeps_a_name_a_file_can_have() {
        let dir = tempfile::tempdir().unwrap();
        let parent = absolute(dir.path());
        assert_eq!(listed_child(&parent, "plain.jsonl").unwrap(), parent.join("plain.jsonl"));
        if cfg!(windows) {
            assert_eq!(listed_child(&parent, "Is it 2:1?.jsonl").unwrap(), parent.join("Is it 2_1_.jsonl"));
        } else {
            assert_eq!(listed_child(&parent, "Is it 2:1?.jsonl").unwrap(), parent.join("Is it 2:1?.jsonl"));
        }
        // A separator makes it a path: sanitized into one name
        assert_eq!(listed_child(&parent, "a/b.jsonl").unwrap(), parent.join("a_b.jsonl"));
        assert_eq!(listed_child(&parent, "../x.jsonl").unwrap(), parent.join(".._x.jsonl"));
        assert!(listed_child(&parent, "..").is_err());
    }

    #[test]
    fn atomic_write_replaces_and_leaves_no_temporary_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.json");
        write_file_atomic(&file, b"one").unwrap();
        write_file_atomic(&file, b"two").unwrap();
        assert_eq!(fs::read(&file).unwrap(), b"two");
        let names: Vec<_> = fs::read_dir(dir.path()).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(names, ["settings.json"]);
        // A folder that is not there: an error, and nothing left behind
        assert!(write_file_atomic(&dir.path().join("missing").join("f"), b"x").is_err());
    }

    #[test]
    fn remove_file_uses_the_trash_and_falls_back_to_deleting() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.txt");

        let plain = DataFolder::new(dir.path());
        plain.remove_file(&file).unwrap(); // not there: fine
        fs::write(&file, "x").unwrap();
        plain.remove_file(&file).unwrap();
        assert!(!file.exists());

        let calls = Arc::new(AtomicUsize::new(0));
        let counted = calls.clone();
        let trashing = DataFolder::new(dir.path()).with_trash(Arc::new(move |path: &Path| {
            counted.fetch_add(1, Ordering::SeqCst);
            fs::remove_file(path)
        }));
        fs::write(&file, "x").unwrap();
        trashing.remove_file(&file).unwrap();
        assert!(!file.exists());
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        let refusing = DataFolder::new(dir.path()).with_trash(Arc::new(|_: &Path| Err(io::Error::other("no trash here"))));
        fs::write(&file, "x").unwrap();
        refusing.remove_file(&file).unwrap();
        assert!(!file.exists());

        // A folder is never moved to the trash or deleted
        let sub = dir.path().join("folder");
        fs::create_dir_all(&sub).unwrap();
        assert!(trashing.remove_file(&sub).is_err());
        assert!(sub.is_dir());
    }
}
