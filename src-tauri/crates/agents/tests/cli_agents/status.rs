//! What Settings shows (`status`): the switches, and for each program whether it was found
//! and its version.

use crate::support::{Bench, Script, alone};
use serde_json::json;

#[tokio::test]
#[allow(clippy::await_holding_lock)] // on purpose, see `alone`: nothing else waits for it inside this test
async fn status_names_the_switches_and_each_program_that_was_found() {
    // The stand-in programs are empty files: no version comes back, which must
    // not be an error. The files are run for real here.
    let bench = Bench::on();
    let _alone = alone();
    let agents = bench.starting_for_real();
    let status = agents.status().await;
    assert!(status.enabled);
    assert!(!status.data_access);
    let mut ids: Vec<&str> = status.agents.keys().map(String::as_str).collect();
    ids.sort_unstable();
    assert_eq!(ids, ["claude-code", "codex-cli"]);
    assert!(status.agents["claude-code"].found);
    assert_eq!(status.agents["claude-code"].path, bench.exe("claude").to_string_lossy());
    assert_eq!(status.agents["claude-code"].version, "");
    // And as the page gets it
    let seen = serde_json::to_value(&status).unwrap();
    assert_eq!(seen["enabled"], true);
    assert_eq!(seen["dataAccess"], false);
    assert_eq!(seen["agents"]["codex-cli"], json!({ "found": true, "path": bench.exe("codex").to_string_lossy(), "version": "" }));
    assert_eq!(seen.as_object().unwrap().len(), 3);
}

#[tokio::test]
async fn status_a_program_that_is_not_there_is_not_found_and_has_no_path_or_version() {
    let bench = Bench::on();
    let none = bench.searching(vec![bench.tmp.path().join("nowhere")]);
    let status = serde_json::to_value(none.status().await).unwrap();
    assert_eq!(status["agents"]["claude-code"], json!({ "found": false, "path": "", "version": "" }));
    assert_eq!(bench.fake.calls().len(), 0);
}

#[tokio::test]
async fn status_reads_the_first_line_of_the_version_from_the_program_started_with_version_alone() {
    let bench = Bench::on();
    bench.fake.script(Script::says(format!("  2.1.0 (Claude Code)\r\nsecond line\n{}", "x".repeat(100))));
    let status = bench.agents.status().await;
    assert_eq!(status.agents["claude-code"].version, "2.1.0 (Claude Code)");
    assert_eq!(status.agents["codex-cli"].version, "2.1.0 (Claude Code)");
    for call in bench.fake.calls() {
        assert_eq!(call.args, ["--version"]);
        assert_eq!(call.cwd, None);
    }
}

#[tokio::test]
async fn status_shows_at_most_sixty_characters_of_a_version() {
    let bench = Bench::on();
    bench.fake.script(Script::says("é".repeat(100)));
    assert_eq!(bench.agents.status().await.agents["claude-code"].version, "é".repeat(60));
}

#[tokio::test]
async fn status_a_program_that_fails_has_no_version() {
    let bench = Bench::on();
    bench.fake.script(Script::says("1.0").exits(1));
    assert_eq!(bench.agents.status().await.agents["claude-code"].version, "");
}
