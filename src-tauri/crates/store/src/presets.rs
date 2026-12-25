//! Presets: named sets of generation parameters, one JSON file each in `presets/`. "Default"
//! is built in (the parameters of `settings::default_generation_params`), has no file, and
//! cannot be written or imported under that name.
//!
//! # The file
//!
//! A preset this app saved is the page's object, written whole: `{ "name": …,
//! "generationParams": { … } }` and any other field the page put in. Its file is named after
//! its name made safe for a path (`<sanitize_filename(name)>.json`).
//!
//! A file in `presets/` may also be one that SillyTavern wrote, put there by hand or by a
//! data-folder import: a flat object with that program's names for the parameters (`temp`,
//! `rep_pen`, `genamt`, …) and often no `name`. Such a file is read through
//! [`map_sillytavern_preset`] and goes by its file name. So a preset's file name and the name
//! written in it can differ, and everything that finds a preset by name looks at both.
//!
//! Whichever shape a file has, a listed preset has every generation parameter: what the file
//! does not say comes from the defaults.

use crate::Store;
use crate::file_names::{basename, file_names, strip_extension};
use crate::js_compat;
use crate::json_format::{Object, object, stringify_pretty};
use crate::settings::default_generation_params;
use openchat_core::data_folder::{safe_child, write_file_atomic};
use openchat_core::filenames::sanitize_filename;
use openchat_core::js_compat::{parse_json, truthy};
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
    /// Every generation parameter: the file's over the defaults.
    pub generation_params: Object,
}

/// SillyTavern's names for the generation parameters, and ours. In this
/// order: where a preset has two names for one parameter, the later one wins.
const SILLYTAVERN_FIELDS: [(&str, &str); 23] = [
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

/// The generation parameters of a SillyTavern preset: the defaults, with every parameter the
/// preset sets under one of SillyTavern's names ([`SILLYTAVERN_FIELDS`]; a null counts as not
/// set). Three fields are not plain renames: a preset that names a context size turns the
/// automatic context size off, `stop_sequence` is taken only when it is a list, and `stream`
/// is read as a condition (`0` is off).
fn map_sillytavern_preset(raw: &Value) -> Object {
    let mut params = default_generation_params();
    let set = |key: &str| raw.get(key).filter(|value| !value.is_null());
    for (sillytavern_key, our_key) in SILLYTAVERN_FIELDS {
        if let Some(value) = set(sillytavern_key) {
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
        params.insert("stream_response".to_owned(), Value::Bool(truthy(Some(stream))));
    }
    params
}

/// The parameters given, over the defaults. A value that is no object gives the defaults alone.
fn over_defaults(params: Option<&Value>) -> Object {
    let mut all = default_generation_params();
    js_compat::merge(&mut all, js_compat::fields_of(params));
    all
}

/// The name a preset file goes by: the one written in it, or else the file's
/// own without its extension (`stem`).
fn name_in(raw: &Value, stem: &str) -> Value {
    match raw.get("name") {
        None | Some(Value::Null) => json!(stem),
        Some(name) => name.clone(),
    }
}

impl Store {
    /// Rename the preset files whose name is not one `sanitize_filename` gives (a trailing
    /// dot, a Windows device name) to the name it does give. A data folder can hold such a
    /// file: one copied in by hand, or one written by a version before 0.10, whose rule for
    /// names was looser. Lookups go through the sanitizer, so a file still called "Dr..json"
    /// would never be found again. Runs at every startup and does nothing once the names
    /// agree. Never overwrites: a preset whose target is taken stays where it is.
    ///
    /// Only `presets/` is looked at; no other folder of the data folder has its files renamed.
    /// A file that cannot be renamed is logged and passed over. Fails only when `presets/`
    /// cannot be listed.
    pub(crate) fn rename_preset_files_to_safe_names(&self) -> Result<()> {
        let dir = self.data.presets_dir();
        for file in file_names(&dir)? {
            let Some(stem) = strip_extension(&file, ".json") else {
                continue;
            };
            let wanted = format!("{}.json", sanitize_filename(stem));
            if wanted == file {
                continue;
            }
            let renamed = safe_child(&dir, &wanted).and_then(|dest| {
                if dest.exists() {
                    eprintln!("[storage] preset \"{file}\" not renamed: \"{wanted}\" already exists");
                    return Ok(());
                }
                Ok(fs::rename(dir.join(&file), dest)?)
            });
            if let Err(err) = renamed {
                eprintln!("[storage] could not migrate preset \"{file}\": {err}");
            }
        }
        Ok(())
    }

    /// Every preset: "Default" first, then one for each file in presets/, in the order the
    /// system lists them. A file that cannot be read or is not JSON is left out, as is one
    /// that calls itself "Default".
    pub fn list_presets(&self) -> Result<Vec<Preset>> {
        let dir = self.data.presets_dir();
        let mut out = vec![Preset { name: json!("Default"), generation_params: default_generation_params() }];
        for file in file_names(&dir)? {
            let Some(stem) = strip_extension(&file, ".json") else {
                continue;
            };
            let Some(raw) = fs::read(dir.join(&file)).ok().and_then(|bytes| parse_json(&String::from_utf8_lossy(&bytes)).ok()) else {
                continue;
            };
            if raw.is_null() {
                continue; // nothing in it
            }
            let name = name_in(&raw, stem);
            if name == "Default" {
                continue;
            }
            // Ours or SillyTavern's: a file with a `generationParams` field, whatever it holds,
            // is ours; only a missing or null one makes it SillyTavern's. `import_preset` draws
            // the line elsewhere (see there), and the two must stay as they are: a file that
            // lists one way today must not list another way tomorrow.
            let generation_params = match raw.get("generationParams") {
                None | Some(Value::Null) => map_sillytavern_preset(&raw),
                params => over_defaults(params),
            };
            out.push(Preset { name, generation_params });
        }
        Ok(out)
    }

    /// Write a preset as the page has it (every field of it) under its name: the file is
    /// `presets/<name made safe>.json`, replaced if it is there. Fails for a preset named
    /// "Default", and for one whose name comes out as "Default" when made safe ("Default.").
    ///
    /// `Ok(true)` is the only success value; the page's command resolves to it.
    pub fn save_preset(&self, preset: &Object) -> Result<bool> {
        let name = preset.get("name");
        let safe_name = sanitize_filename(&match name {
            None | Some(Value::Null) => String::new(),
            Some(name) => js_compat::string(name),
        });
        if name.is_some_and(|name| name == "Default") || safe_name == "Default" {
            return Err(t!("errors.defaultPresetReadonly").into());
        }
        write_file_atomic(&safe_child(&self.data.presets_dir(), &format!("{safe_name}.json"))?, stringify_pretty(preset).as_bytes())?;
        Ok(true)
    }

    /// Delete a preset (to the trash where there is one): the file named after it, or else the
    /// first file that has this name written in it. One that is not there is not an error.
    ///
    /// `Ok(true)` is the only success value, whether or not a file was found; the page's
    /// command resolves to it.
    pub fn delete_preset(&self, name: &str) -> Result<bool> {
        let dir = self.data.presets_dir();
        let safe = sanitize_filename(name);
        let direct = safe_child(&dir, &format!("{safe}.json"))?;
        let matches_name = |path: &Path, stem: &str| -> bool {
            fs::read(path)
                .ok()
                .and_then(|bytes| parse_json(&String::from_utf8_lossy(&bytes)).ok())
                .is_some_and(|raw| !raw.is_null() && name_in(&raw, stem) == name)
        };
        if direct.exists() && matches_name(&direct, &safe) {
            self.data.remove_file(&direct)?;
            return Ok(true);
        }
        // An imported or colliding preset file may not sit at `<safe>.json`: find it by its
        // effective listed name (explicit `name`, or filename stem when `name` is absent).
        for file in file_names(&dir)? {
            let Some(stem) = strip_extension(&file, ".json") else {
                continue;
            };
            let full = safe_child(&dir, &file)?;
            if matches_name(&full, stem) {
                self.data.remove_file(&full)?;
                return Ok(true);
            }
        }
        // Fallback when called by exact unmangled file stem (`safe == name`) and no preset claimed `name`
        if safe == name && direct.exists() {
            self.data.remove_file(&direct)?;
        }
        Ok(true)
    }

    /// Take a preset file the user picked (ours or SillyTavern's) into presets/, and return the
    /// preset as it is now listed. What is saved is always in this app's shape, with every
    /// generation parameter. A preset without a name is named after its file; one named
    /// "Default" becomes "Default (imported)". Fails when the file is not JSON, or holds `null`.
    pub fn import_preset(&self, source: &Path) -> Result<Preset> {
        let raw = parse_json(&String::from_utf8_lossy(&fs::read(source)?))?;
        if raw.is_null() {
            return Err(Error::new("The preset file holds no preset"));
        }
        let name = match raw.get("name") {
            None | Some(Value::Null) => {
                let base = basename(&source.to_string_lossy()).to_owned();
                // Only a lower-case `.json` is taken off here, where the listing takes the
                // extension off in any case: "Lively.JSON" is imported as "Lively.JSON"
                json!(base.strip_suffix(".json").filter(|stem| !stem.is_empty()).unwrap_or(&base))
            }
            Some(name) => name.clone(),
        };
        let preset = Preset {
            name: if name == "Default" { json!("Default (imported)") } else { name },
            // Ours or SillyTavern's: here a `generationParams` that reads as false in a
            // condition (missing, null, `false`, `0`, an empty text) makes the file
            // SillyTavern's. `list_presets` takes only a missing or null one for that. The two
            // differ for `false`, `0` and `""` alone, and are kept apart on purpose: see there.
            generation_params: if truthy(raw.get("generationParams")) {
                over_defaults(raw.get("generationParams"))
            } else {
                map_sillytavern_preset(&raw)
            },
        };
        self.save_preset(&object(serde_json::to_value(&preset)?))?;
        Ok(preset)
    }

    /// Write a preset, as [`Store::list_presets`] gives it (`{ name, generationParams }`, every
    /// parameter), to a place the user picked. Fails when no preset has this name.
    ///
    /// `Ok(true)` is the only success value; the page's command resolves to it.
    pub fn export_preset(&self, name: &str, dest: &Path) -> Result<bool> {
        let Some(preset) = self.list_presets()?.into_iter().find(|preset| preset.name == name) else {
            return Err(t!("errors.presetNotFound", name = name).into());
        };
        fs::write(dest, stringify_pretty(&preset))?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use openchat_core::DataFolder;

    fn names_in(dir: &Path) -> Vec<String> {
        let mut names = file_names(dir).unwrap();
        names.sort();
        names
    }

    #[test]
    fn a_sillytavern_preset_is_mapped_onto_the_generation_parameters_over_the_defaults() {
        let mapped = map_sillytavern_preset(&json!({ "temp": 0.9, "rep_pen": 1.1, "genamt": 512, "top_k": 40 }));
        assert_eq!(mapped["temperature"], 0.9);
        assert_eq!(mapped["repetition_penalty"], 1.1);
        assert_eq!(mapped["max_tokens"], 512);
        assert_eq!(mapped["top_k"], 40);
        // No explicit context in the preset → auto context stays on
        assert_eq!(mapped["context_size_auto"], true);

        // An explicit SillyTavern context size means that context, not auto
        let with_context = map_sillytavern_preset(&json!({ "max_context": 32768 }));
        assert_eq!(with_context["context_size"], 32768);
        assert_eq!(with_context["context_size_auto"], false);
    }

    #[test]
    fn a_preset_file_with_an_unsafe_name_is_renamed_at_startup_and_never_over_another_file() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(DataFolder::new(dir.path()), None).unwrap();
        let presets = dir.path().join("presets");
        fs::write(presets.join("dotted..json"), json!({ "name": "dotted.", "generationParams": {} }).to_string()).unwrap();
        if !names_in(&presets).contains(&"dotted..json".to_owned()) {
            // Said out loud, so that a run that tested nothing does not read as one that passed
            eprintln!("skipped: this file system drops trailing dots itself, so no such preset file can exist on it");
            return;
        }
        fs::write(presets.join("taken..json"), json!({ "name": "taken.", "generationParams": { "temperature": 0.1 } }).to_string())
            .unwrap();
        fs::write(presets.join("taken.json"), json!({ "name": "taken", "generationParams": { "temperature": 0.9 } }).to_string()).unwrap();

        store.rename_preset_files_to_safe_names().unwrap();
        assert!(presets.join("dotted.json").exists());
        assert!(!names_in(&presets).contains(&"dotted..json".to_owned()));
        // Target taken: both files stay exactly as they were
        let temperature = |file: &str| {
            serde_json::from_str::<Value>(&fs::read_to_string(presets.join(file)).unwrap()).unwrap()["generationParams"]["temperature"]
                .clone()
        };
        assert_eq!(temperature("taken..json"), 0.1);
        assert_eq!(temperature("taken.json"), 0.9);

        // Idempotent, and part of every startup
        let before = names_in(&presets);
        store.rename_preset_files_to_safe_names().unwrap();
        Store::new(DataFolder::new(dir.path()), None).unwrap();
        assert_eq!(names_in(&presets), before);
    }
}
