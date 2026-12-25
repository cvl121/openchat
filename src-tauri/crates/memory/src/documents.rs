//! The document library: the text files under `documents/` that recall searches besides the
//! conversations.
//!
//! A document gets there in one of two ways: the user picks a file in the settings and the
//! app copies it in ([`Inner::add_document`]), or a file is put into the folder by hand and
//! the next sync finds it. Either way the folder is the truth and the index follows it. Which
//! files count as documents is `openchat_core::document_types`' rule (plain-text formats, by
//! extension), shared with the data-folder import.

use crate::database::passages_per_document;
use crate::files::{decode_document_bytes, list_files};
use crate::indexing::index_document;
use crate::kind::Kind;
use crate::state::Inner;
use openchat_core::data_folder::{listed_child, safe_child};
use openchat_core::document_types::{DOCUMENT_EXTENSIONS, is_document_file};
use openchat_core::filenames::sanitize_filename;
use openchat_core::text::fold_text;
use openchat_core::{Result, t};
use serde::Serialize;
use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::Path;

/// The largest file `add_document` takes, in bytes (5 MB).
const MAX_DOCUMENT_BYTES: u64 = 5 * 1024 * 1024;

/// The file extensions the document library takes, without the dot: the filter of the file
/// dialog the user picks documents in.
pub fn document_extensions() -> Vec<String> {
    DOCUMENT_EXTENSIONS.iter().map(|extension| (*extension).to_owned()).collect()
}

/// A document of the library.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DocumentInfo {
    /// The file's name in `documents/`.
    pub file: String,
    /// The file's size in bytes.
    pub size: i64,
    /// Milliseconds since 1970.
    pub mtime: f64,
    /// How many passages of it are indexed.
    pub passages: i64,
}

/// What `add_document` made: the name the document has in the library.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AddedDocument {
    /// The file's name in `documents/`. Not always the name of the file that was picked: see
    /// `Memory::add_document`.
    pub file: String,
}

/// A name not yet taken in the documents folder: "notes.md", "notes (2).md", …
fn free_document_name(documents: &Path, name: &str) -> String {
    let (stem, ext) = name.rfind('.').map_or((name, ""), |dot| name.split_at(dot));
    let mut candidate = name.to_owned();
    let mut n = 2;
    while documents.join(&candidate).exists() {
        candidate = format!("{stem} ({n}){ext}");
        n += 1;
    }
    candidate
}

impl Inner {
    /// See `Memory::list_documents`.
    pub(crate) fn list_documents(&self) -> Result<Vec<DocumentInfo>> {
        let mut indexed: HashMap<String, i64> = HashMap::new();
        {
            let mut db = self.lock_db();
            if self.has_index(&db) {
                let conn = self.database(&mut db)?;
                indexed.extend(passages_per_document(conn)?);
            }
        }
        let mut documents: Vec<DocumentInfo> = list_files(&self.data.documents_dir(), is_document_file)
            .into_iter()
            .map(|listed| DocumentInfo {
                passages: indexed.get(&listed.file).copied().unwrap_or(0),
                file: listed.file,
                size: listed.stat.size,
                mtime: listed.stat.mtime,
            })
            .collect();
        // Without regard to case or accents. That is not a full collation
        // (punctuation and digits sort by their code points), and names that
        // differ only in case or accents keep a fixed order among themselves.
        documents.sort_by(|a, b| fold_text(&a.file).cmp(&fold_text(&b.file)).then_with(|| a.file.cmp(&b.file)));
        Ok(documents)
    }

    /// See `Memory::add_document`.
    pub(crate) fn add_document(&self, source: &Path) -> Result<AddedDocument> {
        let data = &self.data;
        // Leading dots are skipped by list_files() (so .DS_Store / AppleDouble stay
        // hidden), so normalize dotfile documents like .eslintrc.json before storing.
        let base = source.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        let sanitized = sanitize_filename(&base);
        let name = if sanitized.starts_with('.') { format!("_{}", sanitized.trim_start_matches('.')) } else { sanitized };
        let unsupported = || openchat_core::Error::new(t!("errors.documentUnsupported", name = name));
        if !is_document_file(&name) {
            return Err(unsupported());
        }
        let meta = fs::metadata(source)?;
        if !meta.is_file() {
            return Err(unsupported());
        }
        if meta.len() > MAX_DOCUMENT_BYTES {
            return Err(t!("errors.documentTooLarge", name = name, mb = MAX_DOCUMENT_BYTES / 1024 / 1024).into());
        }
        let buffer = fs::read(source)?;
        if buffer.len() as u64 > MAX_DOCUMENT_BYTES {
            return Err(t!("errors.documentTooLarge", name = name, mb = MAX_DOCUMENT_BYTES / 1024 / 1024).into());
        }
        // A NUL byte in a non-UTF-16 file means this is not text, whatever the extension says
        if decode_document_bytes(&buffer).is_none() {
            return Err(unsupported());
        }
        let documents = data.documents_dir();
        fs::create_dir_all(&documents)?;
        // The file and its entry in the index are made in one step: a sync
        // that comes in between would take the file for one it does not know
        // and index it a second time
        let mut db = self.lock_db();
        let file = free_document_name(&documents, &name);
        let dest = safe_child(&documents, &file)?;
        let written = fs::OpenOptions::new().write(true).create_new(true).open(&dest).and_then(|mut out| {
            out.write_all(&buffer)?;
            out.sync_all()
        });
        if let Err(err) = written {
            let _ = fs::remove_file(&dest);
            return Err(err.into());
        }
        let conn = self.database(&mut db)?;
        index_document(conn, data, &file)?;
        Ok(AddedDocument { file })
    }

    /// See `Memory::remove_document`.
    pub(crate) fn remove_document(&self, file: &str) -> Result<bool> {
        let full = listed_child(&self.data.documents_dir(), file)?;
        if full.exists() {
            self.data.remove_file(&full)?;
        }
        let name = full.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        self.forget(Kind::Doc, &name)?;
        Ok(true)
    }
}
