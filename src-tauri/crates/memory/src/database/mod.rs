//! The index file (`index/memory.db`, SQLite): where it is, its schema, opening it, and every
//! statement that is run against it.
//!
//! No other module of the crate writes SQL. Each statement is behind a function named for what
//! it asks or does:
//!
//! - this file: the schema, opening the file (and starting over when it cannot be used),
//!   deleting it, a transaction.
//! - `sources`: the rows of `sources` (which conversations and documents are indexed, and the
//!   state of each file when it was).
//! - `passages`: the rows of `chunks` and their entries in the full-text index.
//! - `search_queries`: what a search asks of the full-text index.
//!
//! Everything in the file is derived from the conversations and the documents. Nothing is
//! stored only here, so the answer to any doubt about the file is to delete it.

mod passages;
mod search_queries;
mod sources;

pub(crate) use passages::{OwnText, Passage, count_passages, delete_chunks, insert_passages, passage_text};
pub(crate) use search_queries::{Candidate, Carried, HoldersAmong, candidates, count_passages_in, count_passages_with};
pub(crate) use sources::{
    Source, add_source, count_sources, forget, passages_per_document, record_chat, record_document, source_names, source_row,
};

use crate::error::{IndexError, IndexResult};
use openchat_core::DataFolder;
use rusqlite::{Connection, OptionalExtension};
use std::fs;
use std::io;
use std::path::PathBuf;
use std::time::Duration;

/// The version of what is stored, kept in `meta` under the key `schema`. A file with another
/// version is deleted and built again from the conversations and documents (`open_database`).
///
/// Version "1" (before 0.10) split scripts without spaces into dictionary words rather than
/// characters; version "2" kept only a 64-byte trailing `tail` and did not NFC-normalize
/// indexed text. Version "3" stores the SHA-256 digest of the indexed prefix in `sources.tail`
/// and NFC-normalizes `chunks.body`.
pub(crate) const SCHEMA_VERSION: &str = "3";

/// The index file of a data folder: `index/memory.db`. SQLite keeps two more files beside it
/// while it is open (`memory.db-wal`, `memory.db-shm`).
pub(crate) fn db_path(data: &DataFolder) -> PathBuf {
    data.index_dir().join("memory.db")
}

/// The tables. The text of each `CREATE` statement is stored in the file, so a change to this
/// string (a comment or a space included) changes what is written to disk; that is why the
/// columns are described here and not inside it. A change to a table needs a new
/// [`SCHEMA_VERSION`], because `IF NOT EXISTS` leaves an existing table as it is.
///
/// # `meta`
///
/// One row: `('schema', SCHEMA_VERSION)`.
///
/// # `sources`: one row for each conversation or document that is indexed
///
/// - `id`: the row's number. Passages point at it (`chunks.source_id`).
/// - `kind`: `'chat'` or `'doc'` (`Kind::as_str`).
/// - `ref`: the file's name in its folder (`chats/Assistant/` or `documents/`). Unique within
///   a kind.
/// - `title`: a conversation's title from its header line, or the start of its first question
///   when it has none; a document's file name.
/// - `size`: the file's size in bytes when it was indexed. For a conversation: how many bytes
///   of it the index has read, which can be less than the file while a line is still being
///   written.
/// - `mtime`: the file's modification time when it was indexed (`files::Stat::mtime`), or 0
///   to have the next pass look at the file again.
/// - `tail`: the SHA-256 digest of the indexed bytes `[0 .. size]`, in hex. With `size` it
///   tells a file that is unchanged (or a conversation that has only grown) from one whose
///   indexed part was edited or rewritten (`files::verify_grown_prefix`).
/// - `next_seq`: conversations only. The `seq` the next message of the file will have.
///
/// # `chunks`: one row for each passage
///
/// - `id`: the row's number, and the `rowid` of the passage in `fts`.
/// - `source_id`: the source it is from (`sources.id`).
/// - `seq`: in a conversation, the message's index among the messages of the file, the number
///   the page knows the message by. In a document, the number of the piece (of `CHUNK_CHARS`
///   characters at most) the text was cut into.
/// - `part`: which chunk of that message this is, from 0. A message longer than `CHUNK_CHARS`
///   characters is several passages with the same `seq`. Always 0 in a document.
/// - `role`: `'user'` or `'assistant'`; empty for a document.
/// - `date`: the message's `send_date` as the file has it; empty for a document.
/// - `body`: the text as it is indexed. For a reply that is the question it answers
///   (shortened, on one line), a blank line, and the passage's own text; for anything else
///   the passage's own text. All of it in the form `text::index_text` gives it.
/// - `raw`: the same text as it was written, or NULL when the indexed form is no different
///   (there is no script without spaces in it).
/// - `lead`: where the passage's own text starts in that text, after the question: an offset
///   in UTF-16 code units, 0 when there is no question.
///
/// # `chunks_source`
///
/// The index that finds the passages of a source, and one message among them.
///
/// # `fts`
///
/// The full-text index over `chunks.body`. It is FTS5 with external content: it holds the
/// words, not the text, so a row is taken out by handing it the text that was indexed
/// (`passages::delete_chunks`). Its tokenizer lower-cases, removes accents and stems English
/// words; it also splits a search phrase, so both sides agree on what a word is.
const SCHEMA: &str = "
    PRAGMA synchronous = NORMAL;
    CREATE TABLE IF NOT EXISTS meta(key TEXT PRIMARY KEY, value TEXT);
    CREATE TABLE IF NOT EXISTS sources(
      id INTEGER PRIMARY KEY,
      kind TEXT NOT NULL,
      ref TEXT NOT NULL,
      title TEXT NOT NULL DEFAULT '',
      size INTEGER NOT NULL DEFAULT 0,
      mtime REAL NOT NULL DEFAULT 0,
      tail TEXT NOT NULL DEFAULT '',
      next_seq INTEGER NOT NULL DEFAULT 0,
      UNIQUE(kind, ref)
    );
    CREATE TABLE IF NOT EXISTS chunks(
      id INTEGER PRIMARY KEY,
      source_id INTEGER NOT NULL,
      seq INTEGER NOT NULL,
      part INTEGER NOT NULL,
      role TEXT NOT NULL DEFAULT '',
      date TEXT NOT NULL DEFAULT '',
      body TEXT NOT NULL,
      raw TEXT,
      lead INTEGER NOT NULL DEFAULT 0
    );
    CREATE INDEX IF NOT EXISTS chunks_source ON chunks(source_id, seq, part);
    CREATE VIRTUAL TABLE IF NOT EXISTS fts USING fts5(
      body, content='chunks', content_rowid='id', tokenize='porter unicode61 remove_diacritics 2'
    );
";

/// Open the index file, making the tables it lacks. Fails when the file is damaged, and also
/// when it holds another schema version: `open_database` answers both by starting over.
fn open(data: &DataFolder) -> IndexResult<Connection> {
    // When anything below fails the handle is dropped, which closes it: the
    // file is let go of before it is replaced. Windows will not delete a file
    // that is open.
    let handle = Connection::open(db_path(data))?;
    handle.query_row("PRAGMA journal_mode = WAL", [], |_| Ok(()))?;
    handle.execute_batch(SCHEMA)?;
    let version: Option<String> =
        handle.query_row("SELECT value FROM meta WHERE key = 'schema'", [], |row| row.get(0)).optional()?.flatten();
    if version.is_some_and(|version| !version.is_empty() && version != SCHEMA_VERSION) {
        return Err(IndexError::new("schema changed"));
    }
    handle.execute("INSERT OR REPLACE INTO meta(key, value) VALUES ('schema', ?1)", [SCHEMA_VERSION])?;
    Ok(handle)
}

/// The index of a data folder, opened; made when there is none. A file that cannot be opened
/// as an index of this version is deleted and an empty one made in its place: the next pass
/// over the files fills it.
pub(crate) fn open_database(data: &DataFolder) -> IndexResult<Connection> {
    fs::create_dir_all(data.index_dir())?;
    match open(data) {
        Ok(handle) => Ok(handle),
        Err(_) => {
            // Damaged, or written by another version: it is derived data, start over
            remove_database_files(data)?;
            open(data)
        }
    }
}

/// Delete the index file and the two files SQLite keeps beside it. The caller has closed the
/// connection first. Files that are not there are not an error.
pub(crate) fn remove_database_files(data: &DataFolder) -> IndexResult<()> {
    for suffix in ["", "-wal", "-shm"] {
        let mut path = db_path(data).into_os_string();
        path.push(suffix);
        // Retried: on Windows a file just closed can stay locked for a moment (a virus
        // scanner, the indexer)
        let mut attempt: u32 = 0;
        loop {
            match fs::remove_file(&path) {
                Ok(()) => break,
                Err(err) if err.kind() == io::ErrorKind::NotFound => break,
                Err(_) if attempt < 5 => {
                    attempt += 1;
                    std::thread::sleep(Duration::from_millis(100));
                }
                Err(err) => return Err(err.into()),
            }
        }
    }
    Ok(())
}

/// Run `work` as one transaction: all of what it writes is kept, or, when it fails, none of it.
/// A source and its passages always change together this way.
pub(crate) fn transaction<T>(conn: &Connection, work: impl FnOnce(&Connection) -> IndexResult<T>) -> IndexResult<T> {
    conn.execute_batch("BEGIN")?;
    let done = work(conn).and_then(|result| {
        conn.execute_batch("COMMIT")?;
        Ok(result)
    });
    if done.is_err() {
        let _ = conn.execute_batch("ROLLBACK");
    }
    done
}

#[cfg(test)]
mod tests {
    use rusqlite::{Connection, params};

    #[test]
    fn the_bundled_sqlite_has_fts5() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE chunks(id INTEGER PRIMARY KEY, body TEXT NOT NULL);
             CREATE VIRTUAL TABLE fts USING fts5(body, content='chunks', content_rowid='id', tokenize='porter unicode61 remove_diacritics 2');",
        )
        .unwrap();
        for (id, body) in [(1, "Database migrations run with Flyway"), (2, "La contraseña del módem"), (3, "東 京 都 の 予 算 ")] {
            conn.execute("INSERT INTO chunks(id, body) VALUES (?1, ?2)", params![id, body]).unwrap();
            conn.execute("INSERT INTO fts(rowid, body) VALUES (?1, ?2)", params![id, body]).unwrap();
        }
        let find = |query: &str| -> Vec<i64> {
            conn.prepare("SELECT rowid FROM fts WHERE fts MATCH ?1 ORDER BY bm25(fts)")
                .unwrap()
                .query_map([query], |row| row.get(0))
                .unwrap()
                .collect::<rusqlite::Result<_>>()
                .unwrap()
        };
        // Stemmed, and folded for case and accents
        assert_eq!(find("\"migration\""), [1]);
        assert_eq!(find("\"CONTRASENA\" OR \"modem\""), [2]);
        // A phrase of single characters finds them only side by side
        assert_eq!(find("\"予 算 \""), [3]);
        assert_eq!(find("\"算 予 \""), Vec::<i64>::new());
        // A phrase with no word in it matches nothing, and is no error
        assert_eq!(find("\"\u{3099}\" OR \"flyway\""), [1]);
        assert_eq!(find("\"\""), Vec::<i64>::new());
        // The external-content delete takes the words out again
        conn.execute("INSERT INTO fts(fts, rowid, body) VALUES ('delete', 1, 'Database migrations run with Flyway')", []).unwrap();
        assert_eq!(find("\"flyway\""), Vec::<i64>::new());
    }
}
