//! The two kinds of source the index holds: conversations and documents.

use openchat_core::DataFolder;
use rusqlite::types::{FromSql, FromSqlError, FromSqlResult, ValueRef};
use std::path::PathBuf;

/// What a source is. The interface says "conversation" and "document"; the index and the page
/// say `"chat"` and `"doc"` (see `as_str`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    /// A conversation: a `.jsonl` file under `chats/Assistant/`.
    Chat,
    /// A document of the library: a text file under `documents/`.
    Doc,
}

impl Kind {
    /// The kind's name in the index (`sources.kind`) and in what the page receives
    /// (`Hit::kind`). Both are formats: the strings cannot change without a new schema version
    /// and a change to the page.
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Chat => "chat",
            Kind::Doc => "doc",
        }
    }

    /// The folder the files of this kind are in.
    pub fn dir(self, data: &DataFolder) -> PathBuf {
        match self {
            Kind::Chat => data.assistant_chats_dir(),
            Kind::Doc => data.documents_dir(),
        }
    }
}

/// A kind read from `sources.kind`. (It is written as `as_str()`.)
impl FromSql for Kind {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        match value.as_str()? {
            "chat" => Ok(Kind::Chat),
            "doc" => Ok(Kind::Doc),
            _ => Err(FromSqlError::InvalidType),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_kind_is_stored_under_its_name_and_read_back_from_it() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        for kind in [Kind::Chat, Kind::Doc] {
            let (stored, read): (String, Kind) =
                conn.query_row("SELECT ?1, ?1", [kind.as_str()], |row| Ok((row.get(0)?, row.get(1)?))).unwrap();
            assert_eq!((stored.as_str(), read), (kind.as_str(), kind));
        }
        assert_eq!((Kind::Chat.as_str(), Kind::Doc.as_str()), ("chat", "doc"));
        assert!(conn.query_row("SELECT 'other'", [], |row| row.get::<_, Kind>(0)).is_err());
    }
}
