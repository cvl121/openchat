//! Presets: named sets of generation parameters, one JSON file each in
//! presets/. "Default" is built in and has no file.

use crate::js::{self, Object};
use crate::settings::default_generation_params;
use crate::{Store, file_names, has_extension};
use openchat_core::data_folder::{safe_child, write_file_atomic};
use openchat_core::filenames::sanitize_filename;
use openchat_core::{Error, Result, t};
use serde::Serialize;
use serde_json::{Value, json};
use std::fs;
use std::path::Path;

/// A preset as the page lists it: `{ name, generationParams }`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Preset {
    /// A string, unless a file made elsewhere says otherwise: it is passed on as it is.
    pub name: Value,
    pub generation_params: Object,
}

/// SillyTavern's names for the generation parameters, and ours. In this
/// order: where a preset has two names for one parameter, the later one wins.
const ST_FIELDS: [(&str, &str); 23] = [
    ("temp", "temperature"),
    ("temperature", "temperature"),
    ("top_p", "top_p"),
    ("top_k", "top_k"),
    ("top_a", "top_a"),
    ("min_p", "min_p"),
    ("typical_p", "typical_p"),
    ("tfs", "tfs"),
    ("rep_pen", "repetition_penalty"),
    ("repetition_penalty", "repetition_penalty"),
    ("freq_pen", "frequency_penalty"),
    ("frequency_penalty", "frequency_penalty"),
    ("presence_pen", "presence_penalty"),
    ("presence_penalty", "presence_penalty"),
    ("max_length", "max_tokens"),
    ("genamt", "max_tokens"),
    ("openai_max_tokens", "max_tokens"),
    ("max_context", "context_size"),
    ("openai_max_context", "context_size"),
    ("mirostat_mode", "mirostat_mode"),
    ("mirostat_tau", "mirostat_tau"),
    ("mirostat_eta", "mirostat_eta"),
    ("seed", "seed"),
];

/// Map SillyTavern preset field names to our generation parameters.
pub fn map_st_preset(raw: &Value) -> Object {
    let mut params = default_generation_params();
    let set = |key: &str| raw.get(key).filter(|value| !value.is_null());
    for (st_key, our_key) in ST_FIELDS {
        if let Some(value) = set(st_key) {
            params.insert(our_key.to_owned(), value.clone());
        }
    }
    // A preset that sets an explicit context wants that context, not auto
    if set("max_context").is_some() || set("openai_max_context").is_some() {
        params.insert("context_size_auto".to_owned(), Value::Bool(false));
    }
    if let Some(stops @ Value::Array(_)) = raw.get("stop_sequence") {
        params.insert("stop_sequences".to_owned(), stops.clone());
    }
    if let Some(stream) = raw.get("stream") {
        params.insert("stream_response".to_owned(), Value::Bool(js::truthy(Some(stream))));
    }
    params
}

/// The parameters given, over the defaults.
fn over_defaults(params: Option<&Value>) -> Object {
    let mut all = default_generation_params();
    js::merge(&mut all, js::spread(params));
    all
}

/// The name a preset file goes by: the one written in it, or else the file's
/// own without its extension.
fn name_in(raw: &Value, file_name: &str) -> Value {
    match raw.get("name") {
        None | Some(Value::Null) => json!(&file_name[..file_name.len() - ".json".len()]),
        Some(name) => name.clone(),
    }
}

impl Store {
    /// Every preset: "Default" first, then one for each file in presets/.
    pub fn list_presets(&self) -> Result<Vec<Preset>> {
        let dir = self.presets_dir();
        let mut out = vec![Preset { name: json!("Default"), generation_params: default_generation_params() }];
        for file in file_names(&dir)? {
            if !has_extension(&file, ".json") {
                continue;
            }
            let Some(raw) = fs::read(dir.join(&file)).ok().and_then(|bytes| js::parse(&String::from_utf8_lossy(&bytes)).ok()) else {
                continue;
            };
            if raw.is_null() {
                continue; // nothing in it
            }
            let name = name_in(&raw, &file);
            if name == "Default" {
                continue;
            }
            let generation_params = match raw.get("generationParams") {
                None | Some(Value::Null) => map_st_preset(&raw),
                params => over_defaults(params),
            };
            out.push(Preset { name, generation_params });
        }
        Ok(out)
    }

    /// Write a preset as the page has it (every field of it) under its name.
    /// Always `Ok(true)`, as the page expects.
    pub fn save_preset(&self, preset: &Object) -> Result<bool> {
        let name = preset.get("name");
        let safe_name = sanitize_filename(&match name {
            None | Some(Value::Null) => String::new(),
            Some(name) => js::string(name),
        });
        if name.is_some_and(|name| name == "Default") || safe_name == "Default" {
            return Err(t!("errors.defaultPresetReadonly").into());
        }
        write_file_atomic(&safe_child(&self.presets_dir(), &format!("{safe_name}.json"))?, js::stringify_pretty(preset).as_bytes())?;
        Ok(true)
    }

    /// Delete a preset (to the trash where there is one). One that is not there is not an error.
    pub fn delete_preset(&self, name: &str) -> Result<bool> {
        let dir = self.presets_dir();
        let direct = safe_child(&dir, &format!("{}.json", sanitize_filename(name)))?;
        if direct.exists() {
            self.data.remove_file(&direct)?;
            return Ok(true);
        }
        // An imported preset file may not be named after the name written in it: find it by content.
        for file in file_names(&dir)? {
            if !has_extension(&file, ".json") {
                continue;
            }
            let raw = fs::read(dir.join(&file)).ok().and_then(|bytes| js::parse(&String::from_utf8_lossy(&bytes)).ok());
            if raw.as_ref().and_then(|raw| raw.get("name")).is_some_and(|found| found == name) {
                self.data.remove_file(&safe_child(&dir, &file)?)?;
                return Ok(true);
            }
        }
        Ok(true)
    }

    /// Take a preset file the user picked (ours or SillyTavern's) into presets/.
    pub fn import_preset(&self, source: &Path) -> Result<Preset> {
        let raw = js::parse(&String::from_utf8_lossy(&fs::read(source)?))?;
        if raw.is_null() {
            return Err(Error::new("The preset file holds no preset"));
        }
        let name = match raw.get("name") {
            None | Some(Value::Null) => {
                let base = js::basename(&source.to_string_lossy()).to_owned();
                json!(base.strip_suffix(".json").filter(|stem| !stem.is_empty()).unwrap_or(&base))
            }
            Some(name) => name.clone(),
        };
        let preset = Preset {
            name: if name == "Default" { json!("Default (imported)") } else { name },
            generation_params: if js::truthy(raw.get("generationParams")) {
                over_defaults(raw.get("generationParams"))
            } else {
                map_st_preset(&raw)
            },
        };
        self.save_preset(&js::object(serde_json::to_value(&preset)?))?;
        Ok(preset)
    }

    /// Write a preset to a place the user picked.
    pub fn export_preset(&self, name: &str, dest: &Path) -> Result<bool> {
        let Some(preset) = self.list_presets()?.into_iter().find(|preset| preset.name == name) else {
            return Err(t!("errors.presetNotFound", name = name).into());
        };
        fs::write(dest, js::stringify_pretty(&preset))?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use openchat_core::DataFolder;

    #[test]
    fn a_preset_file_is_written_as_the_old_app_wrote_it_and_comes_back_through_export_and_import() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(DataFolder::new(dir.path()), None).unwrap();
        let preset = js::object(json!({ "name": "Warm", "generationParams": { "temperature": 1.0, "top_k": 40 }, "note": "kept" }));
        store.save_preset(&preset).unwrap();
        assert_eq!(
            fs::read_to_string(dir.path().join("presets").join("Warm.json")).unwrap(),
            "{\n  \"name\": \"Warm\",\n  \"generationParams\": {\n    \"temperature\": 1,\n    \"top_k\": 40\n  },\n  \"note\": \"kept\"\n}"
        );
        let listed = store.list_presets().unwrap();
        assert_eq!(listed[1].name, "Warm");
        assert_eq!(listed[1].generation_params["temperature"], 1);
        assert_eq!(listed[1].generation_params["max_tokens"], 4096); // from the defaults
        assert_eq!(serde_json::to_value(&listed[1]).unwrap().as_object().unwrap().keys().collect::<Vec<_>>(), ["name", "generationParams"]);

        let out = dir.path().join("exported.json");
        store.export_preset("Warm", &out).unwrap();
        assert!(
            fs::read_to_string(&out).unwrap().starts_with("{\n  \"name\": \"Warm\",\n  \"generationParams\": {\n    \"max_tokens\": 4096,")
        );
        assert_eq!(store.export_preset("Missing", &out).unwrap_err().message(), "Preset not found: Missing");
        store.delete_preset("Warm").unwrap();
        assert_eq!(store.import_preset(&out).unwrap(), listed[1]);
        assert_eq!(store.list_presets().unwrap()[1], listed[1]);

        // A SillyTavern preset is named after its file, and one called Default is not let in under that name
        let st = dir.path().join("Lively.json");
        fs::write(&st, r#"{"temp":1.3,"temperature":0.4,"stream":0,"stop_sequence":["\n"],"openai_max_context":8000}"#).unwrap();
        let lively = store.import_preset(&st).unwrap();
        assert_eq!(lively.name, "Lively");
        assert_eq!(lively.generation_params["temperature"], 0.4); // the later of the two names
        assert_eq!(lively.generation_params["stream_response"], false);
        assert_eq!(lively.generation_params["stop_sequences"], json!(["\n"]));
        assert_eq!(lively.generation_params["context_size"], 8000);
        assert_eq!(lively.generation_params["context_size_auto"], false);
        fs::write(&st, r#"{"name":"Default","generationParams":{"seed":7}}"#).unwrap();
        assert_eq!(store.import_preset(&st).unwrap().name, "Default (imported)");
        assert!(dir.path().join("presets").join("Default (imported).json").exists());
        fs::write(&st, "not json").unwrap();
        assert!(store.import_preset(&st).is_err());
    }
}
