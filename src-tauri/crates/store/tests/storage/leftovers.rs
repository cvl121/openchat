//! What a store leaves alone. A data folder may hold folders that are not this app's:
//! `characters/`, `worlds/`, `User Avatars/`, `user/personas.json`, and folders under `chats/`
//! other than `Assistant/`. The store never reads, writes, moves or deletes any of them, and it
//! creates no folder besides its own four.

use crate::support::{fresh, names_in, open, write_lines};
use serde_json::json;
use std::fs;
use std::time::SystemTime;

#[test]
fn a_new_store_creates_exactly_its_four_folders() {
    let (dir, _store) = fresh();
    assert_eq!(names_in(dir.path()), ["chats", "presets", "uploads", "user"]);
}

#[test]
fn folders_that_are_not_this_apps_are_never_changed_listed_or_searched() {
    let (dir, store) = fresh();
    let tmp = dir.path();
    // One file in each place that is not this app's. Every one is a conversation file by its
    // content, so a store that looked there would find the marker
    let left = [
        tmp.join("characters").join("Old Friend.png"),
        tmp.join("worlds").join("Lore.json"),
        tmp.join("User Avatars").join("me.png"),
        tmp.join("user").join("personas.json"),
        tmp.join("chats").join("Old Friend").join("chat.jsonl"),
        tmp.join("chats").join("_archived").join("Gone").join("chat.jsonl"),
    ];
    for file in &left {
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        write_lines(file, &[json!({ "character_name": "Old Friend" }), json!({ "name": "Old Friend", "mes": "leftover-marker" })]);
    }
    let snapshot = || -> Vec<(String, SystemTime)> {
        left.iter().map(|file| (fs::read_to_string(file).unwrap(), fs::metadata(file).unwrap().modified().unwrap())).collect()
    };
    let before = snapshot();

    // Starting on the folder (which renames preset files, and nothing else) changes none of them
    drop(store);
    let store = open(tmp, None);
    assert_eq!(snapshot(), before);
    // Not listed, not found: the assistant's folder is the only one searched
    assert_eq!(store.search_chats("leftover-marker", Some("Assistant")).unwrap(), []);
    assert_eq!(store.search_chats("leftover-marker", None).unwrap(), []);
    assert!(!store.list_chats("Assistant").unwrap().iter().any(|chat| chat.file == "chat.jsonl"));
    assert_eq!(snapshot(), before);
}
