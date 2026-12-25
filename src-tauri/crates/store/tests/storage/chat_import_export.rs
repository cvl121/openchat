//! A conversation file coming in from elsewhere, and a conversation going out and coming back.
//! What each line of a foreign file is read as is tested next to the reader
//! (`src/chats/transfer.rs`); here the whole import is run and the result loaded.

use crate::support::{fresh, object, texts, user, write_lines};
use openchat_store::Store;
use serde_json::{Value, json};
use std::fs;

#[test]
fn a_sillytavern_file_is_imported_with_its_messages_and_alternatives() {
    let (dir, store) = fresh();
    let src = dir.path().join("st-chat.jsonl");
    write_lines(
        &src,
        &[
            json!({ "user_name": "Traveler", "character_name": "Someone Else", "create_date": "2025-05-01", "chat_metadata": { "note": "x" } }),
            json!({ "name": "Traveler", "is_user": true, "mes": "Hello there", "send_date": "2025-05-01" }),
            json!({ "name": "System", "is_user": false, "is_system": true, "mes": "[Note]", "send_date": "2025-05-01" }),
            json!({ "name": "Someone Else", "is_user": false, "mes": "Well met", "send_date": "2025-05-01", "swipes": ["Well met", "Greetings"], "swipe_id": 1 }),
        ],
    );
    let imported = store.import_chat_jsonl("Travel", &src).unwrap();
    assert_eq!(imported.bad_lines, 0);
    let chat = store.load_chat("Travel", &imported.file).unwrap();
    assert_eq!(chat.metadata["character_name"], "Travel"); // the folder it was imported into, whatever the file said
    assert_eq!(chat.metadata["user_name"], "Traveler");
    assert_eq!(chat.metadata["chat_metadata"], json!({ "note": "x" }));
    assert_eq!(chat.messages.len(), 3);
    assert_eq!(chat.messages[0]["mes"], "Hello there");
    assert_eq!(chat.messages[1]["is_system"], true);
    assert_eq!(chat.messages[2]["swipes"], json!(["Well met", "Greetings"]));
    assert_eq!(chat.messages[2]["swipe_id"], 1);
}

#[test]
fn a_file_without_a_header_is_imported_with_every_line_a_message() {
    let (dir, store) = fresh();
    let src = dir.path().join("st-chat.jsonl");
    write_lines(&src, &[json!({ "name": "X", "is_user": true, "mes": "solo line" })]);
    let file = store.import_chat_jsonl("Travel", &src).unwrap().file;
    assert_eq!(store.load_chat("Travel", &file).unwrap().messages[0]["mes"], "solo line");
}

#[test]
fn a_malformed_line_is_left_out_and_counted_and_the_rest_is_imported() {
    let (dir, store) = fresh();
    let src = dir.path().join("st-chat.jsonl");
    fs::write(
        &src,
        format!(
            "{}\n{}\ntruncated {{\"name\": \"T\", \"is_us\n{}\n",
            json!({ "user_name": "T", "character_name": "C", "chat_metadata": {} }),
            json!({ "name": "T", "is_user": true, "mes": "kept 1" }),
            json!({ "name": "C", "is_user": false, "mes": "kept 2" }),
        ),
    )
    .unwrap();
    let tolerant = store.import_chat_jsonl("Travel", &src).unwrap();
    assert_eq!(tolerant.bad_lines, 1);
    assert_eq!(texts(&store.load_chat("Travel", &tolerant.file).unwrap().messages), ["kept 1", "kept 2"]);
    assert_eq!(serde_json::to_value(&tolerant).unwrap(), json!({ "file": tolerant.file, "badLines": 1 }));
}

#[test]
fn a_file_with_no_readable_line_is_refused() {
    let (dir, store) = fresh();
    let src = dir.path().join("st-chat.jsonl");
    fs::write(&src, "not json at all\n").unwrap();
    assert!(store.import_chat_jsonl("Travel", &src).unwrap_err().message().contains("JSONL"));
}

#[test]
fn an_exported_conversation_comes_back_with_its_title_instructions_model_and_summary() {
    let (dir, store) = fresh();
    let chat = store.create_chat("Trip", Some("User")).unwrap();
    let own = object(json!({
        "title": "My title",
        "authorsNote": { "text": "Answer in French", "depth": 2 },
        "model": { "provider": "openai", "model": "gpt-4o" },
        "summary": { "text": "S", "upToIndex": 1 },
    }));
    let mut metadata = chat.metadata.clone();
    metadata.extend(own.clone());
    store.rewrite_chat("Trip", &chat.file, &metadata, &[user("hi"), json!({ "name": "A", "is_user": false, "mes": "hello" })]).unwrap();
    let out = dir.path().join("trip.jsonl");
    assert!(store.export_chat_jsonl("Trip", &chat.file, &out).unwrap());
    let reimported = |store: &Store| store.load_chat("Trip", &store.import_chat_jsonl("Trip", &out).unwrap().file).unwrap().metadata;
    let back = reimported(&store);
    for (key, value) in &own {
        assert_eq!(back.get(key), Some(value), "{key}");
    }

    // A line that was left out shifts the messages the summary counts; the rest still holds
    fs::write(&out, fs::read_to_string(&out).unwrap().replacen('\n', "\nbroken\n", 1)).unwrap();
    let partial = reimported(&store);
    assert_eq!(partial.get("summary"), None);
    assert_eq!(partial["title"], "My title");

    // Values of another shape, and a provider the app does not know, are not taken over
    let odd = object(
        json!({ "title": 7, "authorsNote": "x", "model": { "provider": "no-such-provider", "model": "m" }, "summary": { "text": "S", "upToIndex": 99 } }),
    );
    fs::write(&out, format!("{}\n{{\"name\":\"User\",\"is_user\":true,\"mes\":\"hi\"}}\n", Value::Object(odd.clone()))).unwrap();
    let cleaned = reimported(&store);
    for key in odd.keys() {
        assert!(!cleaned.contains_key(key), "{key}");
    }
}
