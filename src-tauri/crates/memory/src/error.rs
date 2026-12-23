//! A failure inside the index, and whether it means the index file is damaged.
//!
//! Every module of this crate returns [`IndexResult`]. Only the public methods of
//! [`Memory`](crate::Memory) turn an [`IndexError`] into the app's `openchat_core::Error`, which
//! is what the page is shown. The index is derived data, so the one distinction that matters
//! here is "damaged or not": a damaged index is thrown away and built again from the files
//! (`sync_pass::run`, `Memory::recall_within`), any other failure is reported.
//!
//! The messages are English and are not translated: they come from SQLite and the file system,
//! plus the two this crate makes itself ("Memory was closed", "indexing stopped unexpectedly").

use std::io;

/// A failure inside the index: its message, and whether it says the index file is damaged.
#[derive(Debug, Clone)]
pub(crate) struct IndexError {
    /// What went wrong, as SQLite, the file system or this crate words it.
    pub message: String,
    /// The index file is damaged: delete it and index again.
    pub corrupt: bool,
}

impl IndexError {
    /// A failure with this message. It counts as damage when the message says so: SQLite reports
    /// some damage (a broken full-text index, for one) only in the text of an error whose code
    /// is a general one, so the text is read as well as the code (see `From<rusqlite::Error>`).
    pub fn new(message: impl Into<String>) -> Self {
        let message = message.into();
        let lower = message.to_lowercase();
        let corrupt = lower.contains("database disk image is malformed") || lower.contains("corrupt");
        Self { message, corrupt }
    }

    /// What a caller is told whose sync was cut short by `Memory::close`, and what a pass
    /// returns when it finds it has been told to stop.
    pub fn closed() -> Self {
        Self { message: "Memory was closed".to_owned(), corrupt: false }
    }
}

impl std::fmt::Display for IndexError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl From<rusqlite::Error> for IndexError {
    fn from(err: rusqlite::Error) -> Self {
        let mut fail = IndexError::new(err.to_string());
        if err.sqlite_error_code() == Some(rusqlite::ErrorCode::DatabaseCorrupt) {
            fail.corrupt = true;
        }
        fail
    }
}

impl From<io::Error> for IndexError {
    fn from(err: io::Error) -> Self {
        IndexError::new(err.to_string())
    }
}

impl From<openchat_core::Error> for IndexError {
    fn from(err: openchat_core::Error) -> Self {
        IndexError::new(err.0)
    }
}

impl From<IndexError> for openchat_core::Error {
    fn from(fail: IndexError) -> Self {
        openchat_core::Error::new(fail.message)
    }
}

/// The result of anything that reads or writes the index.
pub(crate) type IndexResult<T> = Result<T, IndexError>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corruption_is_told_from_other_failures() {
        assert!(IndexError::new("database disk image is malformed").corrupt);
        assert!(IndexError::new("fts5: Corrupt index").corrupt);
        assert!(!IndexError::new("no such table: chunks").corrupt);
        let err = rusqlite::Error::SqliteFailure(rusqlite::ffi::Error::new(11), None);
        assert!(IndexError::from(err).corrupt);
    }
}
