//! The document library: adding, listing and removing documents, and what a search finds
//! in them.

use crate::support::Env;
#[cfg(not(windows))]
use crate::support::user;
use serde_json::json;
use std::fs;

#[test]
fn a_text_file_is_copied_into_the_library_indexed_searchable_and_removable() {
    let env = Env::new();
    let source = env.root().join("handbook.md");
    fs::write(
        &source,
        "# Handbook\n\nExpense claims are filed through the Ledgerly portal within thirty days.\n\nTravel is booked by the office.\n",
    )
    .unwrap();
    let added = env.memory.add_document(&source).unwrap();
    assert_eq!(added.file, "handbook.md");
    assert!(env.documents().join("handbook.md").exists());
    let listed: Vec<_> = env.memory.list_documents().unwrap().into_iter().map(|d| (d.file, d.passages > 0)).collect();
    assert_eq!(listed, [("handbook.md".to_owned(), true)]);

    let hits = env.search("how do I file expense claims?");
    let hit = hits.iter().find(|h| h.kind == "doc").unwrap();
    assert_eq!(hit.file, "handbook.md");
    assert_eq!(hit.title, "handbook.md");
    assert_eq!(hit.context, None);
    assert!(hit.text.contains("Ledgerly"));
    // Scope switches
    assert!(!env.search_with(json!({ "query": "file expense claims Ledgerly", "documents": false })).iter().any(|h| h.kind == "doc"));
    let only_documents = env.search_with(json!({ "query": "file expense claims Ledgerly", "conversations": false }));
    assert!(!only_documents.is_empty() && only_documents.iter().all(|h| h.kind == "doc"));

    // The same name again is a second document, not an overwrite
    assert_eq!(env.memory.add_document(&source).unwrap().file, "handbook (2).md");
    assert!(env.memory.remove_document("handbook (2).md").unwrap());
    assert!(env.memory.remove_document("handbook.md").unwrap());
    assert_eq!(env.memory.list_documents().unwrap(), []);
    assert!(!env.search("file expense claims Ledgerly").iter().any(|h| h.kind == "doc"));
    assert!(!env.documents().join("handbook.md").exists());
}

#[test]
fn what_is_not_readable_text_is_refused() {
    let env = Env::new();
    let pdf = env.root().join("paper.pdf");
    fs::write(&pdf, "%PDF-1.7").unwrap();
    assert!(env.memory.add_document(&pdf).unwrap_err().message().contains("paper.pdf"));
    let binary = env.root().join("blob.txt");
    fs::write(&binary, [0x50, 0x4b, 0x00, 0x03, 0x04]).unwrap();
    assert!(env.memory.add_document(&binary).unwrap_err().message().contains("blob.txt"));

    // UTF-16LE with BOM (common on Windows) is valid text and indexed cleanly
    let utf16 = env.root().join("export.txt");
    let mut bytes = vec![0xFF, 0xFE];
    for unit in "The observatory dome code is Alnitak.".encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    fs::write(&utf16, bytes).unwrap();
    let added = env.memory.add_document(&utf16).unwrap();
    assert!(env.search_with(json!({ "query": "observatory dome Alnitak", "conversations": false })).iter().any(|h| h.file == added.file));
    env.memory.remove_document(&added.file).unwrap();
    let big = env.root().join("big.txt");
    fs::File::create(&big).unwrap().set_len(6 * 1024 * 1024).unwrap();
    let too_large = env.memory.add_document(&big).unwrap_err();
    assert!(too_large.message().contains("big.txt"));
    assert_eq!(too_large.message(), openchat_core::t!("errors.documentTooLarge", name = "big.txt", mb = 5));
    assert_eq!(env.memory.list_documents().unwrap(), []);
}

#[test]
fn a_document_whose_name_starts_with_a_dot_is_renamed_so_that_it_is_listed_and_synced() {
    let env = Env::new();
    let src = env.root().join(".eslintrc.json");
    fs::write(&src, r#"{"rules": {"no-alert": "error", "custom": "zephyr-rule"}}"#).unwrap();
    let file = env.memory.add_document(&src).unwrap().file;
    assert!(!file.starts_with('.'), "expected normalized name, got {file}");
    assert!(env.memory.list_documents().unwrap().iter().any(|d| d.file == file));
    env.sync();
    assert!(env.search_with(json!({ "query": "zephyr-rule", "conversations": false, "documents": true })).iter().any(|h| h.file == file));
    env.memory.remove_document(&file).unwrap();
}

#[test]
fn a_file_dropped_into_the_folder_by_hand_is_indexed_on_the_next_sync() {
    let env = Env::new();
    fs::create_dir_all(env.documents()).unwrap();
    fs::write(env.documents().join("notes.txt"), "The greenhouse thermostat is set to nineteen degrees.").unwrap();
    fs::write(env.documents().join("ignored.pdf"), "%PDF").unwrap();
    env.sync();
    assert_eq!(env.memory.list_documents().unwrap().into_iter().map(|d| d.file).collect::<Vec<_>>(), ["notes.txt"]);
    assert!(env.search("greenhouse thermostat degrees").iter().any(|h| h.file == "notes.txt"));
    env.memory.remove_document("notes.txt").unwrap();
    assert!(!env.search("greenhouse thermostat degrees").iter().any(|h| h.file == "notes.txt"));
}

#[test]
fn documents_are_listed_by_name_whatever_the_case() {
    let env = Env::new();
    fs::create_dir_all(env.documents()).unwrap();
    for name in ["beta.md", "Alpha.md", "Echo.txt", "delta.txt", "charlie (2).md", ".hidden.md", "skipped.pdf"] {
        fs::write(env.documents().join(name), "x").unwrap();
    }
    let names: Vec<String> = env.memory.list_documents().unwrap().into_iter().map(|d| d.file).collect();
    assert_eq!(names, ["Alpha.md", "beta.md", "charlie (2).md", "delta.txt", "Echo.txt"]);
    // Listing them made no index
    assert!(!env.root().join("index").exists());
}

// No such name can exist on Windows
#[cfg(not(windows))]
#[test]
fn documents_and_conversations_with_a_name_the_sanitizer_would_change_can_be_removed() {
    let env = Env::new();
    env.empty_chat();
    fs::create_dir_all(env.documents()).unwrap();
    fs::write(env.documents().join("what: now?.md"), "The turbine inspection is on a Thursday.").unwrap();
    fs::write(env.chat_path("odd: name?.jsonl"), format!("{{}}\n{}\n", user("The gazebo lantern needs paraffin."))).unwrap();
    assert!(env.recall("turbine inspection Thursday").iter().any(|h| h.file == "what: now?.md"));
    env.memory.remove_document("what: now?.md").unwrap();
    assert_eq!(env.memory.list_documents().unwrap(), []);
    let before = env.status().conversations;
    env.delete_chat("odd: name?.jsonl");
    env.memory.forget_chat("odd: name?.jsonl").unwrap();
    assert_eq!(env.status().conversations, before - 1);
}
