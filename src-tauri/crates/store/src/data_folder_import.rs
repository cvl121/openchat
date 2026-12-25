//! Data folder import: conversations, presets, library documents and the
//! uploads the conversations point at, copied from another data folder of the
//! same layout (a backup, or the folder of another install).
//!
//! The rule of the whole module is that an import only adds. A file is copied to a place where
//! there is none, and a file that is already here is never replaced, merged or looked into: the
//! local one may be newer. Nothing is ever written to the source.
//!
//! What is read from the source is as narrow as what this app owns in a data folder:
//! `chats/Assistant/*.jsonl`, `presets/*.json`, the library's kinds of file in `documents/`,
//! and the files in `uploads/` that those conversations name. The settings (with the API keys)
//! are not imported, the recall index is derived data and is built again here, and every
//! other folder a data folder may hold is left unread.
//!
//! The other imports are with what they import: one conversation file in `chats::transfer`,
//! one preset file in `presets`, one upload in `uploads`.

use crate::Store;
use crate::chats::is_chat_file;
use crate::file_names::{basename, has_extension};
use openchat_core::data_folder::safe_child;
use openchat_core::document_types::is_document_file;
use openchat_core::js_compat::parse_json;
use openchat_core::{ASSISTANT_NAME, DataFolder, Result};
use serde::Serialize;
use std::collections::BTreeSet;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::Path;

/// How many files an import copied, and how many conversations, presets and
/// documents it left alone because they were already here.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct ImportCounts {
    /// Conversations copied.
    pub chats: u32,
    /// Presets copied.
    pub presets: u32,
    /// Uploads copied. An upload that was already here is not counted anywhere.
    pub uploads: u32,
    /// Library documents copied.
    pub documents: u32,
    /// Conversations, presets and documents that were left alone because a file of the same
    /// name was already here.
    pub skipped: u32,
}

/// Copy a file to a place where there is none yet. `Ok(false)` when there is
/// one: it is left as it is. The copy has the original's modification time
/// (the conversation list is ordered by it) and permissions, as far as the
/// system lets them be set.
fn copy_new(from: &Path, to: &Path) -> io::Result<bool> {
    let mut source = File::open(from)?;
    let mut target = match OpenOptions::new().write(true).create_new(true).open(to) {
        Ok(target) => target,
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => return Ok(false),
        Err(err) => return Err(err),
    };
    if let Err(err) = io::copy(&mut source, &mut target) {
        // Half a file must not stay behind to be taken for a whole one
        drop(target);
        let _ = fs::remove_file(to);
        return Err(err);
    }
    // The time is set once the writing handle is closed (a system may stamp
    // the file again when it closes). Read-only permissions from backup media
    // are deliberately not copied: imported conversations and presets in the
    // live data folder must remain writable and deletable.
    drop(target);
    if let Ok(meta) = source.metadata()
        && let (Ok(modified), Ok(copy)) = (meta.modified(), File::options().write(true).open(to))
    {
        let _ = copy.set_modified(modified);
    }
    Ok(true)
}

/// The names in a folder that are files (not folders, not links) and not
/// hidden (.DS_Store and friends).
fn plain_files(dir: &Path) -> io::Result<Vec<String>> {
    let mut names = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.starts_with('.') && entry.file_type().is_ok_and(|kind| kind.is_file()) {
            names.push(name);
        }
    }
    Ok(names)
}

/// Copy the files of `src` that `accept` takes into `dest`, and tell `each`
/// of every one whether it was copied (true) or already there (false). A
/// folder that is not in the source is nothing to copy.
fn copy_dir(src: &Path, dest: &Path, accept: &dyn Fn(&str) -> bool, each: &mut dyn FnMut(&str, bool) -> Result<()>) -> Result<()> {
    if !src.exists() {
        return Ok(());
    }
    fs::create_dir_all(dest)?;
    for name in plain_files(src)? {
        if accept(&name) {
            each(&name, copy_new(&src.join(&name), &dest.join(&name))?)?;
        }
    }
    Ok(())
}

/// Upload file names the conversations in `chat_dir` attach (`extra.attachments[].file`).
fn referenced_uploads(chat_dir: &Path) -> io::Result<BTreeSet<String>> {
    let mut names = BTreeSet::new();
    for file in plain_files(chat_dir)? {
        if !is_chat_file(&file) {
            continue;
        }
        let Ok(bytes) = fs::read(chat_dir.join(&file)) else { continue };
        for line in String::from_utf8_lossy(&bytes).split('\n') {
            if !line.contains("\"attachments\"") {
                continue; // most lines carry none
            }
            let Ok(message) = parse_json(line) else { continue };
            let attachments = message.get("extra").and_then(|extra| extra.get("attachments")).and_then(|list| list.as_array());
            for attachment in attachments.into_iter().flatten() {
                if let Some(name) = attachment.get("file").and_then(|name| name.as_str()).filter(|name| !name.is_empty()) {
                    names.insert(name.to_owned());
                }
            }
        }
    }
    Ok(names)
}

impl Store {
    /// Copy conversations, presets and library documents from another data
    /// folder with the same layout, along with the uploads (attachments,
    /// generated images) those conversations point at. Only
    /// chats/Assistant/*.jsonl, presets/*.json, the text files under
    /// documents/ and the named files under uploads/ are read; whatever else
    /// the folder holds is not this app's (its index/ is derived data and is
    /// rebuilt here, never copied). Files that already exist locally are left
    /// untouched (the local copy may be newer); conversations, presets and
    /// documents among them are counted in `skipped`.
    ///
    /// Fails when a folder of the source cannot be listed or a conversation, preset or
    /// document cannot be copied; what was copied until then stays. A second import of the
    /// same folder copies what is still missing.
    pub fn import_data_folder(&self, source_dir: &Path) -> Result<ImportCounts> {
        let mut copied = ImportCounts::default();
        // The source has the layout of a data folder, so its folders are named the same way
        let source = DataFolder::new(source_dir);
        let source_chats = source.assistant_chats_dir();
        let mut skipped = 0;

        let chats_dir = self.chats_dir_for(ASSISTANT_NAME)?;
        copy_dir(&source_chats, &chats_dir, &is_chat_file, &mut |name, new| {
            if !new {
                skipped += 1;
                return Ok(());
            }
            copied.chats += 1;
            // A conversation deleted earlier in this session and now brought back must take writes again
            self.chat_file_arrived(ASSISTANT_NAME, name)
        })?;
        copy_dir(&source.presets_dir(), &self.data.presets_dir(), &|name| has_extension(name, ".json"), &mut |_, new| {
            if new {
                copied.presets += 1
            } else {
                skipped += 1
            }
            Ok(())
        })?;
        // The document library (openchat-memory): the same kinds of file it accepts itself
        copy_dir(&source.documents_dir(), &self.data.documents_dir(), &is_document_file, &mut |_, new| {
            if new {
                copied.documents += 1
            } else {
                skipped += 1
            }
            Ok(())
        })?;
        copied.skipped = skipped;
        let _ = self.rename_preset_files_to_safe_names();

        // Uploads of every conversation in the source, including the ones skipped
        // above: an earlier import may have brought the conversation without its
        // files. Best effort: a missing or unreadable upload leaves a broken image
        // in one message, which is no reason to fail the import.
        let source_uploads = source.uploads_dir();
        if source_chats.exists() && source_uploads.exists() {
            for name in referenced_uploads(&source_chats)? {
                if name != basename(&name) {
                    continue; // uploads are a flat folder
                }
                let (Ok(from), Ok(to)) = (safe_child(&source_uploads, &name), safe_child(&self.data.uploads_dir(), &name)) else {
                    continue;
                };
                if fs::symlink_metadata(&from).is_ok_and(|meta| meta.is_file()) && copy_new(&from, &to).is_ok_and(|new| new) {
                    copied.uploads += 1;
                }
            }
        }
        Ok(copied)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_copy_never_replaces_a_file_and_keeps_the_time_of_the_original() {
        let dir = tempfile::tempdir().unwrap();
        let (from, to) = (dir.path().join("from.jsonl"), dir.path().join("to.jsonl"));
        fs::write(&from, "theirs").unwrap();
        let earlier = std::time::SystemTime::now() - std::time::Duration::from_secs(86_400);
        File::options().write(true).open(&from).unwrap().set_modified(earlier).unwrap();
        let earlier = fs::metadata(&from).unwrap().modified().unwrap(); // as the filesystem keeps it

        assert!(copy_new(&from, &to).unwrap());
        assert_eq!(fs::read_to_string(&to).unwrap(), "theirs");
        assert_eq!(fs::metadata(&to).unwrap().modified().unwrap(), earlier);

        fs::write(&to, "mine").unwrap();
        assert!(!copy_new(&from, &to).unwrap());
        assert_eq!(fs::read_to_string(&to).unwrap(), "mine");
        // Nothing to copy: an error, and nothing left where it would have gone
        let nowhere = dir.path().join("nowhere.jsonl");
        assert!(copy_new(&dir.path().join("missing.jsonl"), &nowhere).is_err());
        assert!(!nowhere.exists());
    }
}
