//! What the page receives: the JSON of a status, a document entry and a hit. The page reads
//! these field names (`src/renderer/js/views/settings/memory.js`, `src/renderer/js/recall.js`).

use crate::support::Env;
use openchat_memory::document_extensions;
use serde_json::json;
use std::fs;

#[test]
fn results_are_the_json_the_page_reads() {
    let env = Env::new();
    assert_eq!(
        serde_json::to_value(env.status()).unwrap(),
        json!({ "conversations": 0, "documents": 0, "passages": 0, "indexing": false })
    );
    let source = env.root().join("notes.md");
    fs::write(&source, "The cistern valve is behind the blue panel.").unwrap();
    let added = env.memory.add_document(&source).unwrap();
    assert_eq!(serde_json::to_value(&added).unwrap(), json!({ "file": "notes.md" }));
    let listed = serde_json::to_value(env.memory.list_documents().unwrap()).unwrap();
    let entry = listed[0].as_object().unwrap();
    assert_eq!(entry.keys().collect::<Vec<_>>(), ["file", "size", "mtime", "passages"]);
    assert_eq!((&entry["file"], &entry["size"], &entry["passages"]), (&json!("notes.md"), &json!(43), &json!(1)));
    assert!(entry["mtime"].as_f64().unwrap() > 1.6e12); // milliseconds
    let hits = serde_json::to_value(env.search("cistern valve panel")).unwrap();
    assert_eq!(
        hits,
        json!([{ "kind": "doc", "ref": "notes.md", "title": "notes.md", "seq": 0, "role": "", "date": "", "text": "The cistern valve is behind the blue panel.", "context": null }])
    );
    assert!(document_extensions().iter().any(|ext| ext == "md"));
    assert!(!document_extensions().iter().any(|ext| ext == "pdf"));
}
