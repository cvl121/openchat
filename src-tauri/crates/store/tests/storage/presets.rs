//! Presets: the built-in "Default", the files in `presets/`, and a preset file coming in and
//! going out. How a SillyTavern preset's fields are mapped is tested next to the mapping
//! (`src/presets.rs`).

use crate::support::{fresh, object};
use openchat_store::default_settings;
use serde_json::json;
use std::fs;

#[test]
fn default_is_always_listed_first_and_a_saved_preset_after_it() {
    let (_dir, store) = fresh();
    let presets = store.list_presets().unwrap();
    assert_eq!(presets[0].name, "Default");
    let mut params = default_settings()["generationParams"].clone();
    params["temperature"] = json!(1.2);
    store.save_preset(&object(json!({ "name": "Creative", "generationParams": params }))).unwrap();
    let presets = store.list_presets().unwrap();
    assert_eq!(presets.iter().find(|preset| preset.name == "Creative").unwrap().generation_params["temperature"], 1.2);
}

#[test]
fn no_preset_can_be_saved_as_default_however_the_name_is_spelled() {
    let (_dir, store) = fresh();
    assert!(store.save_preset(&object(json!({ "name": "Default", "generationParams": {} }))).is_err());
    // The name its file would have is what counts too
    assert!(store.save_preset(&object(json!({ "name": "Default.", "generationParams": {} }))).is_err());
}

#[test]
fn a_preset_is_listed_and_deleted_by_the_name_written_in_it_whatever_its_file_is_called() {
    let (dir, store) = fresh();
    let presets = dir.path().join("presets");
    fs::write(presets.join("UPPER.JSON"), json!({ "name": "Upper Preset", "generationParams": {} }).to_string()).unwrap();
    fs::write(presets.join("mismatch-file.json"), json!({ "name": "Imported Name", "generationParams": {} }).to_string()).unwrap();
    let names = || store.list_presets().unwrap().into_iter().map(|preset| preset.name).collect::<Vec<_>>();
    assert!(names().contains(&json!("Upper Preset")));
    assert!(names().contains(&json!("Imported Name")));
    store.delete_preset("Imported Name").unwrap();
    assert!(!names().contains(&json!("Imported Name")));
    store.delete_preset("Upper Preset").unwrap();
    assert!(!names().contains(&json!("Upper Preset")));

    // Nameless SillyTavern preset with uppercase extension, and sanitizer-colliding files
    fs::write(presets.join("NAMELESS.JSON"), json!({ "temp": 0.7 }).to_string()).unwrap();
    assert!(names().contains(&json!("NAMELESS")));
    store.delete_preset("NAMELESS").unwrap();
    assert!(!names().contains(&json!("NAMELESS")));

    fs::write(presets.join("taken.json"), json!({ "name": "taken", "generationParams": {} }).to_string()).unwrap();
    if fs::write(presets.join("taken..json"), json!({ "name": "taken.", "generationParams": {} }).to_string()).is_ok()
        && presets.join("taken..json").exists()
    {
        store.delete_preset("taken.").unwrap();
        assert!(presets.join("taken.json").exists(), "must not delete colliding preset 'taken'");
        assert!(!presets.join("taken..json").exists());
    }
}

#[test]
fn a_preset_file_holds_what_the_page_sent_and_is_listed_over_the_defaults() {
    let (dir, store) = fresh();
    let preset = object(json!({ "name": "Warm", "generationParams": { "temperature": 1.0, "top_k": 40 }, "note": "kept" }));
    store.save_preset(&preset).unwrap();
    // Two spaces, no newline at the end, a whole number without a fraction
    assert_eq!(
        fs::read_to_string(dir.path().join("presets").join("Warm.json")).unwrap(),
        "{\n  \"name\": \"Warm\",\n  \"generationParams\": {\n    \"temperature\": 1,\n    \"top_k\": 40\n  },\n  \"note\": \"kept\"\n}"
    );
    let listed = store.list_presets().unwrap();
    assert_eq!(listed[1].name, "Warm");
    assert_eq!(listed[1].generation_params["temperature"], 1);
    assert_eq!(listed[1].generation_params["max_tokens"], 4096); // from the defaults
    assert_eq!(serde_json::to_value(&listed[1]).unwrap().as_object().unwrap().keys().collect::<Vec<_>>(), ["name", "generationParams"]);
}

#[test]
fn an_exported_preset_is_imported_back_as_it_was_listed() {
    let (dir, store) = fresh();
    let preset = object(json!({ "name": "Warm", "generationParams": { "temperature": 1.0, "top_k": 40 }, "note": "kept" }));
    store.save_preset(&preset).unwrap();
    let listed = store.list_presets().unwrap();

    let out = dir.path().join("exported.json");
    store.export_preset("Warm", &out).unwrap();
    assert!(
        fs::read_to_string(&out).unwrap().starts_with("{\n  \"name\": \"Warm\",\n  \"generationParams\": {\n    \"max_tokens\": 4096,")
    );
    assert_eq!(store.export_preset("Missing", &out).unwrap_err().message(), "Preset not found: Missing");
    store.delete_preset("Warm").unwrap();
    assert_eq!(store.import_preset(&out).unwrap(), listed[1]);
    assert_eq!(store.list_presets().unwrap()[1], listed[1]);
}

#[test]
fn a_sillytavern_preset_is_imported_under_its_file_name_with_its_fields_mapped() {
    let (dir, store) = fresh();
    let st = dir.path().join("Lively.json");
    fs::write(&st, r#"{"temp":1.3,"temperature":0.4,"stream":0,"stop_sequence":["\n"],"openai_max_context":8000}"#).unwrap();
    let lively = store.import_preset(&st).unwrap();
    assert_eq!(lively.name, "Lively");
    assert_eq!(lively.generation_params["temperature"], 0.4); // the later of the two names
    assert_eq!(lively.generation_params["stream_response"], false);
    assert_eq!(lively.generation_params["stop_sequences"], json!(["\n"]));
    assert_eq!(lively.generation_params["context_size"], 8000);
    assert_eq!(lively.generation_params["context_size_auto"], false);
}

#[test]
fn a_preset_called_default_is_imported_under_another_name_and_a_file_that_is_not_json_is_refused() {
    let (dir, store) = fresh();
    let st = dir.path().join("Lively.json");
    fs::write(&st, r#"{"name":"Default","generationParams":{"seed":7}}"#).unwrap();
    assert_eq!(store.import_preset(&st).unwrap().name, "Default (imported)");
    assert!(dir.path().join("presets").join("Default (imported).json").exists());
    fs::write(&st, "not json").unwrap();
    assert!(store.import_preset(&st).is_err());
}
