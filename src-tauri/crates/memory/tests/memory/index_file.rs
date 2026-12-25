//! The index file: it is derived data that comes back from the conversations and documents,
//! and what is stored in it for a message.

use crate::support::{Env, reply, user};
use openchat_memory::Status;
use std::fs;

#[test]
fn the_index_is_derived_data_and_comes_back_from_the_files() {
    let env = Env::new();
    env.database_tooling_chat();
    env.report_chat_and_descaler_chat();
    env.sync();
    let before = env.status();
    assert!(before.conversations > 0);
    let after = env.memory.rebuild_index().unwrap();
    assert_eq!(Status { indexing: false, ..after }, Status { indexing: false, ..before });
    // A damaged index file is replaced, not fatal
    env.memory.close();
    let index = env.root().join("index");
    fs::write(index.join("memory.db"), "not a database").unwrap();
    for suffix in ["-wal", "-shm"] {
        let _ = fs::remove_file(index.join(format!("memory.db{suffix}")));
    }
    env.sync();
    assert_eq!(env.status().conversations, before.conversations);
    assert!(!env.search("descaler aluminium kettle").is_empty());
}

#[test]
fn an_index_with_another_schema_version_is_built_again() {
    let env = Env::new();
    env.database_tooling_chat();
    env.sync();
    env.memory.close();
    let db = env.root().join("index").join("memory.db");
    {
        // What a version of the app before 0.10 leaves: schema version 1. And a
        // source whose conversation is no longer there
        let conn = rusqlite::Connection::open(&db).unwrap();
        conn.execute_batch(
            "UPDATE meta SET value = '1' WHERE key = 'schema';
             INSERT INTO sources(kind, ref, title) VALUES ('chat', 'gone.jsonl', 'Gone');",
        )
        .unwrap();
    }
    // Opened again: thrown away, since nothing of another version can be trusted to match
    assert_eq!(env.status(), Status { conversations: 0, documents: 0, passages: 0, indexing: false });
    env.sync();
    assert_eq!(env.status().conversations, 1);
    assert!(env.search("Flyway migrations").iter().any(|h| h.text.contains("Flyway")));
    env.memory.close();
    let conn = rusqlite::Connection::open(&db).unwrap();
    let version: String = conn.query_row("SELECT value FROM meta WHERE key = 'schema'", [], |row| row.get(0)).unwrap();
    assert_eq!(version, "3");
}

#[test]
fn what_is_stored_is_the_text_with_the_question_before_a_reply() {
    let env = Env::new();
    env.conversation(&[user("  What is\n the 予算?  "), reply("About 😀 ten.")], "");
    env.sync();
    env.memory.close();
    let conn = rusqlite::Connection::open(env.root().join("index").join("memory.db")).unwrap();
    let rows: Vec<(i64, String, String, Option<String>, i64)> = conn
        .prepare("SELECT seq, role, body, raw, lead FROM chunks ORDER BY seq")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(
        rows,
        [
            // A space after each word, and after each character of a script without spaces;
            // the original beside it
            (0, "user".to_owned(), "What  is \n the  予 算 ?".to_owned(), Some("What is\n the 予算?".to_owned()), 0),
            // The question on one line, a blank line, the reply; `lead` where the reply starts
            (
                1,
                "assistant".to_owned(),
                "What  is  the  予 算 ?\n\nAbout  😀 ten .".to_owned(),
                Some("What is the 予算?\n\nAbout 😀 ten.".to_owned()),
                17
            ),
        ]
    );
    let (title, next_seq): (String, i64) =
        conn.query_row("SELECT title, next_seq FROM sources", [], |row| Ok((row.get(0)?, row.get(1)?))).unwrap();
    assert_eq!((title.as_str(), next_seq), ("What is the 予算?", 2));
}
