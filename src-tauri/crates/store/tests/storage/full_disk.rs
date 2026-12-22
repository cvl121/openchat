//! A write that runs out of room: it fails, and the file it was meant for is as it was.
//!
//! The one test here runs itself a second time, in a process that is not allowed to write more
//! than half a megabyte to any file, and reads what that run prints. Unix only: it needs a
//! shell with `ulimit`.

#![cfg(unix)]

use crate::support::{names_in, open, texts, user};
use serde_json::{Value, json};
use std::path::Path;

/// The name `--exact` finds the test below by: its path inside this test binary. It changes
/// with the file's name and with the function's; a wrong one makes the second run find no
/// test, and the first run then fails with "no result".
const THIS_TEST: &str = "full_disk::a_write_that_runs_out_of_room_fails_and_leaves_the_file_as_it_was";

/// What the test below does in a process that may not write more than half a megabyte to any file.
fn writes_with_little_room(dir: &Path) {
    let store = open(dir, None);
    let chat = store.create_chat("Full", Some("User")).unwrap();
    let outcome = |written: openchat_core::Result<bool>| written.map_or_else(|err| err.message().to_owned(), |_| "written".to_owned());
    let big = "x".repeat(2_000_000);
    store.rewrite_chat("Full", &chat.file, &chat.metadata, &[user("kept")]).unwrap();
    let rewrite = outcome(store.rewrite_chat("Full", &chat.file, &chat.metadata, &[user(&big)]));
    let after_rewrite: Vec<usize> = texts(&store.load_chat("Full", &chat.file).unwrap().messages).iter().map(|mes| mes.len()).collect();
    let append = outcome(store.append_message("Full", &chat.file, &user(&big)));
    let mut settings = store.load_settings();
    settings["userName"] = json!("Kept");
    store.save_settings(&settings).unwrap();
    settings["userName"] = json!(big);
    let saved = outcome(store.save_settings(&settings));
    let user_name = store.load_settings()["userName"].clone();
    let leftovers = names_in(&dir.join("chats").join("Full")).len() + names_in(&dir.join("user")).len();
    // On a line of its own: the test harness writes on the same stream
    println!(
        "\nROOM: {}",
        json!({ "rewrite": rewrite, "afterRewrite": after_rewrite, "append": append, "settings": saved, "userName": user_name, "leftovers": leftovers })
    );
}

#[test]
fn a_write_that_runs_out_of_room_fails_and_leaves_the_file_as_it_was() {
    const ROOM: &str = "OPENCHAT_STORE_TEST_ROOM";
    if let Some(dir) = std::env::var_os(ROOM) {
        return writes_with_little_room(Path::new(&dir));
    }
    // A limit on the size of a file stands in for a full disk: there too the
    // system takes what still fits, and only the write after that is an error.
    // This test runs itself again under that limit. The signal that comes with
    // the limit is ignored (the shell's `trap`), so that the write fails
    // instead of ending the process.
    let room = tempfile::tempdir().unwrap();
    let run = std::process::Command::new("sh")
        .args(["-c", "trap '' XFSZ; ulimit -f 1024 && exec \"$0\" \"$@\""])
        .arg(std::env::current_exe().unwrap())
        .args(["--exact", THIS_TEST, "--nocapture", "--test-threads=1"])
        .env(ROOM, room.path().join("data"))
        .output()
        .unwrap();
    let (stdout, stderr) = (String::from_utf8_lossy(&run.stdout), String::from_utf8_lossy(&run.stderr));
    assert!(run.status.success(), "{stdout}\n{stderr}");
    let line = stdout.lines().find_map(|line| line.strip_prefix("ROOM: ")).unwrap_or_else(|| panic!("no result in:\n{stdout}\n{stderr}"));
    let out: Value = serde_json::from_str(line).unwrap();
    for write in ["rewrite", "append", "settings"] {
        // EFBIG, "File too large"
        assert!(out[write].as_str().unwrap().contains("os error 27"), "{write}: {}", out[write]);
    }
    assert_eq!(out["afterRewrite"], json!([4]));
    assert_eq!(out["userName"], "Kept");
    assert_eq!(out["leftovers"], 2); // the conversation and the settings, no temporary files
}
