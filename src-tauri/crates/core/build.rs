// The tables both sides of the app use (locales, providers, command-line
// agents) live in src/shared/*.js, where the page imports them. This reads
// them out with Node, once per change, into OUT_DIR:
//   shared.json  the tables (shared.rs parses it at first use)
//   names.rs     the few plain names, as constants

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

    let mut names = String::new();
    for (name, value) in json["names"].as_object().unwrap() {
        names.push_str(&format!("pub const {name}: &str = {:?};\n", value.as_str().unwrap()));
    }
    fs::write(out.join("names.rs"), names).unwrap();
}
