//! Conversations: create, list, load, append, rewrite, delete, and what the store makes of a
//! file that is damaged or came from elsewhere. Each test uses a folder of its own name under
//! `chats/`; the app itself has one, `Assistant`.

use crate::support::{fresh, texts, user, write_lines};
use serde_json::{Map, json};
use std::fs;

#[test]
fn a_conversation_reads_back_what_was_appended_and_what_was_rewritten() {
    let (_dir, store) = fresh();
    let chat = store.create_chat("Travel", Some("User")).unwrap();
    assert_eq!(chat.metadata["character_name"], "Travel");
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
    let mut loaded = store.load_chat("Travel", &chat.file).unwrap();
    assert_eq!(loaded.messages.len(), 2);

    loaded.messages[1]["mes"] = json!("Edited reply");
    loaded.messages[1]["swipes"] = json!(["Edited reply", "Alt reply"]);
    store.rewrite_chat("Travel", &chat.file, &loaded.metadata, &loaded.messages).unwrap();
    let loaded = store.load_chat("Travel", &chat.file).unwrap();
    assert_eq!(loaded.messages[1]["mes"], "Edited reply");
    assert_eq!(loaded.messages[1]["swipes"], json!(["Edited reply", "Alt reply"]));

    let chats = store.list_chats("Travel").unwrap();
    assert_eq!(chats.len(), 1);
    assert_eq!(chats[0].message_count, 2);
}

#[test]
fn a_listed_row_is_up_to_date_after_an_append_and_after_a_rewrite() {
    let (_dir, store) = fresh();
    let file = store.create_chat("Cached", Some("User")).unwrap().file;
    let find = || store.list_chats("Cached").unwrap().into_iter().find(|chat| chat.file == file).unwrap();
    let first = find();
    assert_eq!(first.message_count, 0);
    store.append_message("Cached", &file, &user("hello cache")).unwrap();
    let after_append = find();
    assert_eq!(after_append.message_count, 1);
    assert_eq!(after_append.preview, "hello cache");
    let mut meta = after_append.metadata.clone();
    meta.insert("title".to_owned(), json!("Renamed"));
    store.rewrite_chat("Cached", &file, &meta, &[user("rewritten")]).unwrap();
    let after_rewrite = find();
    assert_eq!(after_rewrite.metadata["title"], "Renamed");
    assert_eq!(after_rewrite.preview, "rewritten");
    // Unchanged files return the same cached entry
    assert_eq!(find(), after_rewrite);
}

#[test]
fn an_append_starts_a_new_line_after_a_torn_one_and_gives_a_missing_file_a_header() {
    let (dir, store) = fresh();
    let folder = dir.path().join("chats").join("Crashy");
    fs::create_dir_all(&folder).unwrap();
    // A crash mid-append left the last line unterminated
    fs::write(
        folder.join("torn.jsonl"),
        format!(
            "{}\n{}\n{{\"name\":\"Crashy\",\"mes\":\"cut o",
            json!({ "character_name": "Crashy" }),
            json!({ "name": "User", "mes": "whole" })
        ),
    )
    .unwrap();
    store.append_message("Crashy", "torn.jsonl", &user("after the crash")).unwrap();
    let torn = store.load_chat("Crashy", "torn.jsonl").unwrap();
    assert_eq!(texts(&torn.messages), ["whole", "after the crash"]);
    assert_eq!(torn.bad_lines, 1); // the torn line is reported, not silently gone

    // A file that vanished from under an open chat comes back with a header
    // line, so the first message is not read as the chat's metadata
    store.append_message("Crashy", "vanished.jsonl", &user("first")).unwrap();
    let vanished = store.load_chat("Crashy", "vanished.jsonl").unwrap();
    assert_eq!(vanished.metadata, Map::new());
    assert_eq!(texts(&vanished.messages), ["first"]);
    assert_eq!(vanished.bad_lines, 0);
    assert_eq!(fs::read_to_string(folder.join("vanished.jsonl")).unwrap(), "{}\n{\"name\":\"User\",\"is_user\":true,\"mes\":\"first\"}\n");
}

#[test]
fn a_damaged_or_missing_header_line_does_not_hide_the_conversation() {
    let (dir, store) = fresh();
    let folder = dir.path().join("chats").join("Headers");
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("damaged.jsonl"), "{\"user_name\":\"U\",\"chat_met\n{\"name\":\"A\",\"mes\":\"still here\"}\n").unwrap();
    let damaged = store.load_chat("Headers", "damaged.jsonl").unwrap();
    assert_eq!(damaged.metadata, Map::new());
    assert_eq!(texts(&damaged.messages), ["still here"]);
    assert_eq!(damaged.bad_lines, 1);
    // No header at all: the first line is a message, not metadata
    fs::write(folder.join("headerless.jsonl"), "{\"name\":\"A\",\"mes\":\"first\"}\n{\"name\":\"B\",\"mes\":\"second\"}\n").unwrap();
    let headerless = store.load_chat("Headers", "headerless.jsonl").unwrap();
    assert_eq!(texts(&headerless.messages), ["first", "second"]);
    let listed = store.list_chats("Headers").unwrap();
    let mut files: Vec<&str> = listed.iter().map(|chat| chat.file.as_str()).collect();
    files.sort();
    assert_eq!(files, ["damaged.jsonl", "headerless.jsonl"]);
    assert_eq!(listed.iter().find(|chat| chat.file == "headerless.jsonl").unwrap().message_count, 2);
}

#[test]
fn a_line_that_is_no_message_is_left_out_and_a_message_without_a_text_gets_an_empty_one() {
    let (dir, store) = fresh();
    let folder = dir.path().join("chats").join("Damaged");
    fs::create_dir_all(&folder).unwrap();
    fs::write(
        folder.join("odd.jsonl"),
        "{\"title\":\"T\"}\n{\"name\":\"User\",\"is_user\":true,\"mes\":\"hello\"}\nnull\n7\n\"text\"\n[1]\n{\"name\":\"A\",\"mes\":42}\n{\"name\":\"A\",\"is_user\":false}\n",
    )
    .unwrap();
    let chat = store.load_chat("Damaged", "odd.jsonl").unwrap();
    assert_eq!(chat.metadata["title"], "T");
    assert_eq!(texts(&chat.messages), ["hello", "42", ""]);
    assert_eq!(chat.bad_lines, 4);
    assert_eq!(
        serde_json::to_value(&chat).unwrap().as_object().unwrap().keys().collect::<Vec<_>>(),
        ["file", "metadata", "messages", "badLines"]
    );
}

#[test]
fn a_conversation_file_is_one_whatever_the_case_of_its_extension() {
    let (dir, store) = fresh();
    let folder = dir.path().join("chats").join("Cased");
    fs::create_dir_all(&folder).unwrap();
    write_lines(
        &folder.join("Old.JSONL"),
        &[
            json!({ "user_name": "User", "character_name": "Cased", "title": "Upper" }),
            json!({ "name": "User", "is_user": true, "mes": "quokka", "send_date": "" }),
        ],
    );
    assert_eq!(store.list_chats("Cased").unwrap().iter().map(|chat| chat.file.as_str()).collect::<Vec<_>>(), ["Old.JSONL"]);
    let hits = store.search_chats("quokka", Some("Cased")).unwrap();
    assert_eq!(hits.iter().map(|hit| (hit.file.as_str(), hit.title.as_str())).collect::<Vec<_>>(), [("Old.JSONL", "Upper")]);
}

// No such name can exist on Windows
#[cfg(not(windows))]
#[test]
fn a_file_is_found_under_the_name_the_list_has_for_it() {
    use crate::support::names_in;
    let (dir, store) = fresh();
    let name = "Is it 2:1?.jsonl";
    let folder = dir.path().join("chats").join("Named");
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join(name), "{\"title\":\"T\"}\n{\"name\":\"User\",\"is_user\":true,\"mes\":\"first\"}\n").unwrap();
    assert_eq!(store.list_chats("Named").unwrap().iter().map(|chat| chat.file.as_str()).collect::<Vec<_>>(), [name]);
    let chat = store.load_chat("Named", name).unwrap();
    store.append_message("Named", name, &user("second")).unwrap();
    assert_eq!(texts(&store.load_chat("Named", name).unwrap().messages), ["first", "second"]);
    store.rewrite_chat("Named", name, &chat.metadata, &chat.messages).unwrap();
    assert_eq!(names_in(&folder), [name]); // no second file under a cleaned-up name
    store.delete_chat("Named", name).unwrap();
    store.append_message("Named", name, &user("late")).unwrap();
    assert_eq!(names_in(&folder), Vec::<String>::new());
}

#[test]
fn writes_to_a_conversation_deleted_this_session_are_dropped_and_do_not_bring_it_back() {
    let (dir, store) = fresh();
    let msg = user("late write");
    let chat = store.create_chat("Tomb", Some("User")).unwrap();
    let full = dir.path().join("chats").join("Tomb").join(&chat.file);
    store.append_message("Tomb", &chat.file, &msg).unwrap();
    assert!(store.delete_chat("Tomb", &chat.file).unwrap());
    // A compression or generation still in flight finishes by persisting
    let mut summarized = chat.metadata.clone();
    summarized.insert("summary".to_owned(), json!({ "text": "s" }));
    assert!(store.rewrite_chat("Tomb", &chat.file, &summarized, std::slice::from_ref(&msg)).unwrap());
    assert!(store.append_message("Tomb", &chat.file, &msg).unwrap());
    assert!(!full.exists());
    assert_eq!(store.list_chats("Tomb").unwrap().len(), 0);

    // New chats, branches (create + rewrite) and imports are unaffected
    let branch = store.create_chat("Tomb", Some("User")).unwrap();
    let mut titled = branch.metadata.clone();
    titled.insert("title".to_owned(), json!("Branch"));
    store.rewrite_chat("Tomb", &branch.file, &titled, std::slice::from_ref(&msg)).unwrap();
    store.append_message("Tomb", &branch.file, &msg).unwrap();
    let src = dir.path().join("tomb-import.jsonl");
    write_lines(&src, &[json!({ "user_name": "U", "character_name": "Tomb" }), msg.clone()]);
    let imported = store.import_chat_jsonl("Tomb", &src).unwrap();
    store.append_message("Tomb", &imported.file, &msg).unwrap();
    let listed = store.list_chats("Tomb").unwrap();
    assert_eq!(listed.iter().find(|chat| chat.file == branch.file).unwrap().message_count, 2);
    assert_eq!(listed.iter().find(|chat| chat.file == imported.file).unwrap().message_count, 2);
}

#[test]
fn a_conversation_put_back_from_the_trash_in_the_same_session_takes_writes_again() {
    let (dir, store) = fresh();
    let chat = store.create_chat("Restored", Some("User")).unwrap();
    let full = dir.path().join("chats").join("Restored").join(&chat.file);
    let copy = fs::read(&full).unwrap();
    store.delete_chat("Restored", &chat.file).unwrap();
    store.append_message("Restored", &chat.file, &user("late")).unwrap();
    assert!(!full.exists()); // still dropped while the file is gone
    fs::write(&full, copy).unwrap();
    store.append_message("Restored", &chat.file, &user("after")).unwrap();
    assert_eq!(texts(&store.load_chat("Restored", &chat.file).unwrap().messages), ["after"]);
}
