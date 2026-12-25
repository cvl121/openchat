//! Taking in another data folder: what is copied, what is left in the source, and that a file
//! which is already here is never replaced.

use crate::support::{fresh, names_in, texts, write_lines};
use openchat_store::ImportCounts;
use serde_json::{Value, json};
use std::fs;

#[test]
fn only_the_assistants_conversations_and_the_presets_are_copied_and_a_file_already_here_is_kept() {
    let (dir, store) = fresh();
    let tmp = dir.path();
    let src_dir = tempfile::tempdir().unwrap();
    let src = src_dir.path();
    for sub in ["characters", "worlds", "presets", "user", "chats/Imp", "chats/Assistant"] {
        fs::create_dir_all(src.join(sub)).unwrap();
    }
    fs::write(src.join("characters").join("Imp.png"), "not read").unwrap();
    fs::write(src.join("worlds").join("imp-world.json"), json!({ "name": "Imp World", "entries": {} }).to_string()).unwrap();
    fs::write(src.join("user").join("personas.json"), json!([{ "id": "p", "name": "Imp Persona" }]).to_string()).unwrap();
    fs::write(src.join("presets").join("imp-preset.json"), json!({ "name": "Imp Preset", "generationParams": {} }).to_string()).unwrap();
    write_lines(&src.join("chats").join("Imp").join("imp.jsonl"), &[json!({ "character_name": "Imp" })]);
    write_lines(&src.join("chats").join("Assistant").join("talk.jsonl"), &[json!({ "character_name": "Assistant", "title": "theirs" })]);
    let first = store.import_data_folder(src).unwrap();
    assert_eq!(first, ImportCounts { chats: 1, presets: 1, uploads: 0, documents: 0, skipped: 0 });
    assert_eq!(serde_json::to_value(first).unwrap(), json!({ "chats": 1, "presets": 1, "uploads": 0, "documents": 0, "skipped": 0 }));
    // The folders of the source that are not this app's are not brought across
    for gone in ["characters", "worlds", "chats/Imp", "user/personas.json"] {
        assert!(!tmp.join(gone).exists(), "{gone}");
    }
    // A newer local edit must survive a second import of the same folder
    let local = tmp.join("chats").join("Assistant").join("talk.jsonl");
    write_lines(&local, &[json!({ "character_name": "Assistant", "title": "mine" })]);
    let second = store.import_data_folder(src).unwrap();
    assert_eq!(second, ImportCounts { chats: 0, presets: 0, uploads: 0, documents: 0, skipped: 2 });
    let text = fs::read_to_string(&local).unwrap();
    assert_eq!(serde_json::from_str::<Value>(text.lines().next().unwrap()).unwrap()["title"], "mine");
    assert!(store.list_presets().unwrap().iter().any(|preset| preset.name == "Imp Preset"));
    store.delete_preset("imp-preset").unwrap();
    assert!(!tmp.join("presets").join("imp-preset.json").exists());
}

#[test]
fn the_uploads_the_conversations_attach_are_copied_and_nothing_else_from_uploads() {
    let (dir, store) = fresh();
    let tmp = dir.path();
    let src_dir = tempfile::tempdir().unwrap();
    let src = src_dir.path();
    fs::create_dir_all(src.join("chats").join("Assistant")).unwrap();
    fs::create_dir(src.join("uploads")).unwrap();
    let attach = |file: &str| json!({ "name": "User", "is_user": true, "mes": "look", "extra": { "attachments": [{ "file": file, "name": file, "kind": "image" }] } });
    write_lines(
        &src.join("chats").join("Assistant").join("pics.jsonl"),
        &[json!({}), attach("kept-1.png"), attach("missing-2.png"), attach("../escape.png")],
    );
    fs::write(src.join("uploads").join("kept-1.png"), "image bytes").unwrap();
    fs::write(src.join("uploads").join("unreferenced.png"), "someone else's").unwrap();
    fs::write(src.join("escape.png"), "outside uploads").unwrap();
    let first = store.import_data_folder(src).unwrap();
    assert_eq!(first, ImportCounts { chats: 1, presets: 0, uploads: 1, documents: 0, skipped: 0 });
    assert_eq!(fs::read_to_string(tmp.join("uploads").join("kept-1.png")).unwrap(), "image bytes");
    assert!(!tmp.join("uploads").join("unreferenced.png").exists());
    assert!(!tmp.join("escape.png").exists());
    // A conversation imported earlier without its files gets them on a second import
    fs::remove_file(tmp.join("uploads").join("kept-1.png")).unwrap();
    let second = store.import_data_folder(src).unwrap();
    assert_eq!(second, ImportCounts { chats: 0, presets: 0, uploads: 1, documents: 0, skipped: 1 });
    store.delete_chat("Assistant", "pics.jsonl").unwrap();
}

#[test]
fn library_documents_are_copied_text_files_only_and_the_index_never_is() {
    let (dir, store) = fresh();
    let tmp = dir.path();
    let src_dir = tempfile::tempdir().unwrap();
    let src = src_dir.path();
    fs::create_dir(src.join("documents")).unwrap();
    fs::create_dir(src.join("index")).unwrap();
    fs::write(src.join("documents").join("handbook.md"), "theirs").unwrap();
    fs::write(src.join("documents").join("Notes.TXT"), "notes").unwrap();
    fs::write(src.join("documents").join("scan.pdf"), "%PDF").unwrap(); // not a library format
    fs::write(src.join("documents").join(".DS_Store"), "x").unwrap();
    fs::create_dir(src.join("documents").join("nested.md")).unwrap(); // a folder, whatever its name
    fs::write(src.join("index").join("memory.db"), "their index").unwrap();
    let first = store.import_data_folder(src).unwrap();
    assert_eq!(first, ImportCounts { chats: 0, presets: 0, uploads: 0, documents: 2, skipped: 0 });
    assert_eq!(names_in(&tmp.join("documents")), ["Notes.TXT", "handbook.md"]);
    assert!(!tmp.join("index").exists());
    // A document already here is kept as it is, and counted as skipped
    fs::write(tmp.join("documents").join("handbook.md"), "mine").unwrap();
    let second = store.import_data_folder(src).unwrap();
    assert_eq!(second, ImportCounts { chats: 0, presets: 0, uploads: 0, documents: 0, skipped: 2 });
    assert_eq!(fs::read_to_string(tmp.join("documents").join("handbook.md")).unwrap(), "mine");
}

#[test]
fn a_conversation_deleted_and_then_brought_back_by_an_import_takes_writes_again() {
    // The delete leaves a marker so that a reply still streaming cannot bring
    // the file back; the import must take that marker off, or every later
    // message would be dropped without a word
    let (dir, store) = fresh();
    let tmp = dir.path();
    let message = |mes: &str| json!({ "name": "User", "is_user": true, "mes": mes, "send_date": "" });
    let chat = store.create_chat("Assistant", Some("User")).unwrap();
    store.append_message("Assistant", &chat.file, &message("before")).unwrap();
    let src_dir = tempfile::tempdir().unwrap();
    let src = src_dir.path();
    fs::create_dir_all(src.join("chats").join("Assistant")).unwrap();
    fs::copy(tmp.join("chats").join("Assistant").join(&chat.file), src.join("chats").join("Assistant").join(&chat.file)).unwrap();
    store.delete_chat("Assistant", &chat.file).unwrap();
    store.append_message("Assistant", &chat.file, &message("dropped")).unwrap();
    assert!(!tmp.join("chats").join("Assistant").join(&chat.file).exists());

    assert_eq!(store.import_data_folder(src).unwrap().chats, 1);
    store.append_message("Assistant", &chat.file, &message("after")).unwrap();
    assert_eq!(texts(&store.load_chat("Assistant", &chat.file).unwrap().messages), ["before", "after"]);
    assert_eq!(store.list_chats("Assistant").unwrap().iter().find(|listed| listed.file == chat.file).unwrap().message_count, 2);
}

#[test]
fn conversations_imported_from_read_only_backup_media_stay_writable() {
    let (_dir, store) = fresh();
    let src_dir = tempfile::tempdir().unwrap();
    let src = src_dir.path();
    let src_chats = src.join("chats").join("Assistant");
    fs::create_dir_all(&src_chats).unwrap();
    let backup_chat = src_chats.join("readonly.jsonl");
    write_lines(&backup_chat, &[json!({ "character_name": "Assistant" }), json!({ "name": "User", "is_user": true, "mes": "first" })]);
    let mut perms = fs::metadata(&backup_chat).unwrap().permissions();
    perms.set_readonly(true);
    fs::set_permissions(&backup_chat, perms).unwrap();

    assert_eq!(store.import_data_folder(src).unwrap().chats, 1);

    // Cleanup helper so temp_dir removal on Windows doesn't hit read-only on `backup_chat`
    let mut clear_ro = fs::metadata(&backup_chat).unwrap().permissions();
    #[allow(clippy::permissions_set_readonly_false)]
    clear_ro.set_readonly(false);
    let _ = fs::set_permissions(&backup_chat, clear_ro);

    store.append_message("Assistant", "readonly.jsonl", &json!({ "name": "Assistant", "is_user": false, "mes": "second" })).unwrap();
    assert_eq!(texts(&store.load_chat("Assistant", "readonly.jsonl").unwrap().messages), ["first", "second"]);
    store.delete_chat("Assistant", "readonly.jsonl").unwrap();
}
