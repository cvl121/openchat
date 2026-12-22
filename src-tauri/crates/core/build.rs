//! Reads the tables that the page and the Rust side both use out of `src/shared/*.js`, where the
//! page imports them, so that each has one home. This is why building the crate needs Node.
//!
//! `shared-tables.mjs` (beside this file) imports those modules and prints one JSON object; this
//! script runs it and writes two files into `OUT_DIR`, again whenever the script or anything
//! under `src/shared/` changes:
//!
//! - `shared.json`: the object as it was printed. `src/shared.rs` includes it and parses it at
//!   first use (locales, providers, the NovelAI tables, command-line agents).
//! - `names.rs`: one `pub const NAME: &str` per entry of the object's `names`, with the doc
//!   comment the entry carries. `src/shared.rs` includes it as the module `shared::names`.
//!
//! To add a table or a name, start in `shared-tables.mjs`: its header lists the steps.

use std::path::PathBuf;
use std::process::Command;
use std::{env, fs};

fn main() {
    let here = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let script = here.join("shared-tables.mjs");
    let shared = here.join("../../../src/shared");
    println!("cargo:rerun-if-changed={}", script.display());
    println!("cargo:rerun-if-changed={}", shared.display());

    let output = Command::new("node")
        .arg(&script)
        .output()
        .unwrap_or_else(|err| panic!("Node 22+ is needed to build OpenChat (the shared tables are read from src/shared/*.js): {err}"));
    if !output.status.success() {
        panic!("shared-tables.mjs failed:\n{}", String::from_utf8_lossy(&output.stderr));
    }
    let json: serde_json::Value = serde_json::from_slice(&output.stdout).expect("shared-tables.mjs did not print JSON");

    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    fs::write(out.join("shared.json"), &output.stdout).unwrap();

    // Every public item of the crate is documented (`missing_docs`), generated ones included
    let mut names = String::new();
    for (name, entry) in json["names"].as_object().expect("`names` is an object") {
        let text = |field: &str| entry[field].as_str().unwrap_or_else(|| panic!("shared-tables.mjs: names.{name}.{field} is not a string"));
        names.push_str(&format!("#[doc = {:?}]\npub const {name}: &str = {:?};\n", text("doc"), text("value")));
    }
    fs::write(out.join("names.rs"), names).unwrap();
}
