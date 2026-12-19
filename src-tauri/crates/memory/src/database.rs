//! The index file: opening it, its schema, and the passages in it.

use crate::text::{CHUNK_CHARS, chunk_text, index_text, on_one_line};
use openchat_core::DataFolder;
use openchat_core::text::truncate_chars;
use rusqlite::{Connection, OptionalExtension, params};
use std::fs;
use std::io;
use std::path::PathBuf;
use std::time::Duration;

/// The version of what is stored. The JavaScript app wrote "1": the same
/// tables, with the text of scripts written without spaces split into
/// dictionary words by ICU. Here it is split into characters (`index_text`),
/// and a search made for one form does not match the other, so an index of
/// the other version is thrown away and built again from the files.
pub(crate) const SCHEMA_VERSION: &str = "2";

/// Of the question indexed with each passage of its reply, in characters.
const QUESTION_CHARS: usize = 400;

/// A failure inside the index: its message, and whether it says the index
/// file is damaged (it is derived data, and is then built again).
#[derive(Debug, Clone)]
pub(crate) struct Fail {
    pub message: String,
    pub corrupt: bool,
}

impl Fail {
    pub fn new(message: impl Into<String>) -> Self {
        let message = message.into();
        let lower = message.to_lowercase();
        let corrupt = lower.contains("database disk image is malformed") || lower.contains("corrupt");
        Self { message, corrupt }
    }
}

impl std::fmt::Display for Fail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl From<rusqlite::Error> for Fail {
    fn from(err: rusqlite::Error) -> Self {
        let mut fail = Fail::new(err.to_string());
        if err.sqlite_error_code() == Some(rusqlite::ErrorCode::DatabaseCorrupt) {
            fail.corrupt = true;
        }
        fail
    }
}

impl From<io::Error> for Fail {
    fn from(err: io::Error) -> Self {
        Fail::new(err.to_string())
    }
}

impl From<openchat_core::Error> for Fail {
    fn from(err: openchat_core::Error) -> Self {
        Fail::new(err.0)
    }
}

impl From<Fail> for openchat_core::Error {
    fn from(fail: Fail) -> Self {
        openchat_core::Error::new(fail.message)
    }
}

pub(crate) type Outcome<T> = Result<T, Fail>;

pub(crate) fn index_dir(data: &DataFolder) -> PathBuf {
    data.root().join("index")
}

pub(crate) fn db_path(data: &DataFolder) -> PathBuf {
    index_dir(data).join("memory.db")
}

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

fn open(data: &DataFolder) -> Outcome<Connection> {
    // When anything below fails the handle is dropped, which closes it: the
    // file is let go of before it is replaced. Windows will not delete a file
    // that is open.
    let handle = Connection::open(db_path(data))?;
    handle.query_row("PRAGMA journal_mode = WAL", [], |_| Ok(()))?;
    handle.execute_batch(SCHEMA)?;
    let version: Option<String> =
        handle.query_row("SELECT value FROM meta WHERE key = 'schema'", [], |row| row.get(0)).optional()?.flatten();
    if version.is_some_and(|version| !version.is_empty() && version != SCHEMA_VERSION) {
        return Err(Fail::new("schema changed"));
    }
    handle.execute("INSERT OR REPLACE INTO meta(key, value) VALUES ('schema', ?1)", [SCHEMA_VERSION])?;
    Ok(handle)
}

pub(crate) fn open_database(data: &DataFolder) -> Outcome<Connection> {
    fs::create_dir_all(index_dir(data))?;
    match open(data) {
        Ok(handle) => Ok(handle),
        Err(_) => {
            // Damaged, or written by another version: it is derived data, start over
            remove_database_files(data)?;
            open(data)
        }
    }
}

pub(crate) fn remove_database_files(data: &DataFolder) -> Outcome<()> {
    for suffix in ["", "-wal", "-shm"] {
        let mut path = db_path(data).into_os_string();
        path.push(suffix);
        // Retried: on Windows a file just closed can stay locked for a moment (a virus scanner, the indexer)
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

pub(crate) fn transaction<T>(conn: &Connection, work: impl FnOnce(&Connection) -> Outcome<T>) -> Outcome<T> {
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

/// A conversation or a document as the index knows it.
#[derive(Debug, Clone)]
pub(crate) struct Source {
    pub id: i64,
    pub title: String,
    pub size: i64,
    pub mtime: f64,
    pub tail: String,
    pub next_seq: i64,
}

pub(crate) fn source_row(conn: &Connection, kind: &str, name: &str) -> Outcome<Option<Source>> {
    let row = conn
        .query_row("SELECT id, title, size, mtime, tail, next_seq FROM sources WHERE kind = ?1 AND ref = ?2", params![kind, name], |row| {
            Ok(Source {
                id: row.get(0)?,
                title: row.get(1)?,
                size: row.get(2)?,
                mtime: row.get(3)?,
                tail: row.get(4)?,
                next_seq: row.get(5)?,
            })
        })
        .optional()?;
    Ok(row)
}

/// Remove a source's passages (all, or those of messages from `from_seq` on).
pub(crate) fn delete_chunks(conn: &Connection, source_id: i64, from_seq: i64) -> Outcome<()> {
    let rows: Vec<(i64, String)> = conn
        .prepare("SELECT id, body FROM chunks WHERE source_id = ?1 AND seq >= ?2")?
        .query_map(params![source_id, from_seq], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let mut unindex = conn.prepare("INSERT INTO fts(fts, rowid, body) VALUES ('delete', ?1, ?2)")?;
    for (id, body) in rows {
        unindex.execute(params![id, body])?;
    }
    conn.execute("DELETE FROM chunks WHERE source_id = ?1 AND seq >= ?2", params![source_id, from_seq])?;
    Ok(())
}

/// A text to index: a message of a conversation, or a piece of a document.
pub(crate) struct Passage<'a> {
    pub seq: i64,
    pub role: &'a str,
    pub date: &'a str,
    pub text: &'a str,
    pub question: Option<&'a str>,
}

/// Index passages. A reply is indexed together with the question it answers
/// (`question`, shortened): the question names the subject, the reply holds
/// the answer, and a search has to find the two as one. `lead` is where the
/// passage's own text starts.
pub(crate) fn insert_passages(conn: &Connection, source_id: i64, passages: &[Passage<'_>]) -> Outcome<()> {
    let mut insert =
        conn.prepare("INSERT INTO chunks(source_id, seq, part, role, date, body, raw, lead) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)")?;
    let mut index = conn.prepare("INSERT INTO fts(rowid, body) VALUES (?1, ?2)")?;
    for passage in passages {
        let question = passage.question.map(|q| truncate_chars(&on_one_line(q), QUESTION_CHARS).to_owned()).unwrap_or_default();
        let prefix = if question.is_empty() { String::new() } else { format!("{question}\n\n") };
        // In UTF-16 units, as the JavaScript app counted it: the column means
        // the same whichever app wrote it (see `passage_text`)
        let lead = prefix.encode_utf16().count() as i64;
        for (part, piece) in chunk_text(passage.text, CHUNK_CHARS).iter().enumerate() {
            let full = format!("{prefix}{piece}");
            let body = index_text(&full);
            // The original is kept only where segmentation changed the text
            let raw = (body != full).then_some(&full);
            insert.execute(params![source_id, passage.seq, part as i64, passage.role, passage.date, body, raw, lead])?;
            index.execute(params![conn.last_insert_rowid(), body])?;
        }
    }
    Ok(())
}

/// A stored passage's parts: the question indexed with it (if any) and its own text.
pub(crate) fn passage_text(body: String, raw: Option<String>, lead: i64) -> (String, String) {
    let full = raw.unwrap_or(body);
    // `lead` counts UTF-16 units; it always falls between two characters
    let mut units = 0i64;
    let mut at = full.len();
    for (index, c) in full.char_indices() {
        if units >= lead {
            at = index;
            break;
        }
        units += c.len_utf16() as i64;
    }
    (crate::text::js_trim(&full[..at]).to_owned(), full[at..].to_owned())
}

/// Take a source and its passages out of the index.
pub(crate) fn forget(conn: &Connection, kind: &str, name: &str) -> Outcome<()> {
    transaction(conn, |tx| {
        let Some(row) = source_row(tx, kind, name)? else { return Ok(()) };
        delete_chunks(tx, row.id, 0)?;
        tx.execute("DELETE FROM sources WHERE id = ?1", [row.id])?;
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn a_passage_comes_back_in_its_two_parts() {
        let split = |full: &str, lead: i64| passage_text(String::new(), Some(full.to_owned()), lead);
        assert_eq!(split("just text", 0), (String::new(), "just text".to_owned()));
        assert_eq!(split("asked\n\nanswer", 7), ("asked".to_owned(), "answer".to_owned()));
        // An emoji is two UTF-16 units, an ideograph one
        assert_eq!(split("😀予\n\n算", 5), ("😀予".to_owned(), "算".to_owned()));
        assert_eq!(split("short", 99), ("short".to_owned(), String::new()));
        // Without an original the indexed text is the text
        assert_eq!(passage_text("q\n\nbody".to_owned(), None, 3), ("q".to_owned(), "body".to_owned()));
    }

    #[test]
    fn corruption_is_told_from_other_failures() {
        assert!(Fail::new("database disk image is malformed").corrupt);
        assert!(Fail::new("fts5: Corrupt index").corrupt);
        assert!(!Fail::new("no such table: chunks").corrupt);
        let err = rusqlite::Error::SqliteFailure(rusqlite::ffi::Error::new(11), None);
        assert!(Fail::from(err).corrupt);
    }
}
