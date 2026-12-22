//! Names that try to lead out of their folder. Two layers keep a name the page sends inside
//! the folder it is meant for: `sanitize_filename` makes it one plain name, and `safe_child`
//! refuses whatever still resolves elsewhere. Both are `openchat-core`'s and are tested there;
//! here they are looked at once more from where the store stands, and then the store's own
//! calls are given hostile names.

use crate::support::{fresh, settings_file};
use openchat_core::DataFolder;
use openchat_core::data_folder::safe_child;
use openchat_core::filenames::sanitize_filename;
use std::fs;

#[test]
fn a_hostile_name_never_reaches_a_file_outside_its_folder() {
    let (dir, store) = fresh();
    assert_eq!(sanitize_filename("."), "Unnamed");
    assert_eq!(sanitize_filename(".."), "Unnamed");
    assert_eq!(sanitize_filename(""), "Unnamed");
    assert_eq!(sanitize_filename("  "), "Unnamed");
    // Slashes are neutralized, so "../x" becomes one plain name
    assert_eq!(sanitize_filename("../x"), ".._x");

    // The path guard is the second layer: anything that still resolves outside
    // its parent (or onto the parent itself) fails.
    let root = DataFolder::new(dir.path()).root().to_owned();
    let parent = root.join("chats");
    assert!(safe_child(&parent, "..").is_err());
    assert!(safe_child(&parent, ".").is_err());
    assert!(safe_child(&parent, "").is_err());
    assert!(safe_child(&parent, "../user/settings.json").is_err());
    assert!(safe_child(&parent, "Travel/../../user/settings.json").is_err());
    assert!(safe_child(&parent, settings_file(&root).to_str().unwrap()).is_err()); // absolute
    assert_eq!(safe_child(&parent, "Travel").unwrap(), parent.join("Travel"));
    assert_eq!(safe_child(&parent, ".._x").unwrap(), parent.join(".._x"));

    // End to end: hostile names reach the delete/export paths without touching
    // anything outside their folder.
    let settings = settings_file(dir.path());
    store.save_settings(&store.load_settings()).unwrap();
    let before = fs::read_to_string(&settings).unwrap();
    store.create_chat("Travel", Some("User")).unwrap();
    store.delete_chat("..", "../user/settings.json").unwrap();
    store.delete_chat("Travel", "../../user/settings.json").unwrap();
    store.delete_preset("../user/settings").unwrap();
    let stolen = dir.path().join("stolen.json");
    // The name was made harmless, and names no file: "not found", on every system
    let refused = store.export_upload("../user/settings.json", &stolen).unwrap_err();
    assert!(refused.message().contains("os error 2"), "{refused}");
    assert_eq!(fs::read_to_string(&settings).unwrap(), before);
    assert!(!stolen.exists());
}

#[test]
fn a_conversation_export_cannot_be_pointed_at_a_file_outside_the_conversation_folder() {
    let (dir, store) = fresh();
    store.create_chat("Travel", Some("User")).unwrap();
    store.save_settings(&store.load_settings()).unwrap();
    let stolen = dir.path().join("stolen.json");
    assert!(store.export_chat_jsonl("Travel", "../../user/settings.json", &stolen).is_err());
    assert!(!stolen.exists());
}
