//! Searching the messages of the conversations in a folder.

use crate::support::fresh;
use serde_json::json;
use std::fs;

#[test]
fn a_search_finds_a_message_by_its_text_and_searches_nothing_without_a_folder() {
    let (_dir, store) = fresh();
    let chat = store.create_chat("Travel", Some("User")).unwrap();
    store
        .append_message("Travel", &chat.file, &json!({ "name": "User", "is_user": true, "mes": "Hello world", "send_date": "2026-01-01" }))
        .unwrap();
    store
        .append_message(
            "Travel",
            &chat.file,
            &json!({ "name": "Travel", "is_user": false, "mes": "Greetings, traveler!", "send_date": "2026-01-01" }),
        )
        .unwrap();

    let hits = store.search_chats("hello", Some("Travel")).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].index, 0);
    assert_eq!(hits[0].file, chat.file);
    assert_eq!(hits[0].title, ""); // the conversation's own title, when it has one
    // Without a folder name nothing is searched: there is no "every folder" scope
    assert_eq!(store.search_chats("hello", None).unwrap(), []);
    assert_eq!(store.search_chats("hello", Some("")).unwrap(), []);
    assert_eq!(store.search_chats("zzz-no-match", Some("Travel")).unwrap().len(), 0);
}

#[test]
fn a_line_that_is_not_a_message_does_not_end_the_scan_of_its_conversation() {
    let (dir, store) = fresh();
    let folder = dir.path().join("chats").join("Oddlines");
    fs::create_dir_all(&folder).unwrap();
    fs::write(
        folder.join("odd.jsonl"),
        "{}\nnull\n\"text\"\n{\"name\":\"A\",\"mes\":42}\n{\"name\":\"A\",\"mes\":\"oddline-needle here\"}\n",
    )
    .unwrap();
    let hits = store.search_chats("oddline-needle", Some("Oddlines")).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].index, 1); // as the conversation is loaded: null and "text" are no messages
    assert_eq!(
        serde_json::to_value(&hits[0]).unwrap(),
        json!({ "file": "odd.jsonl", "index": 1, "title": "", "name": "A", "isUser": false, "snippet": "oddline-needle here" })
    );
}
