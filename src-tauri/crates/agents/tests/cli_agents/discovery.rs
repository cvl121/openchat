//! Finding the programs: which folders are searched, and what counts as a program there.

use crate::support::{bench, exe_in};
use openchat_agents::{SearchEnv, default_search_dirs, find_program_in};
use std::ffi::OsString;
use std::path::{Path, PathBuf};

#[test]
fn find_program_looks_in_the_given_folders_for_the_program_by_name() {
    let bench = bench();
    let nowhere = bench.tmp.path().join("nowhere");
    assert_eq!(bench.agents.find_program("claude"), Some(bench.exe("claude")));
    assert_eq!(find_program_in("claude", &[nowhere], cfg!(windows)), None);
    assert_eq!(bench.agents.find_program("not-installed"), None);
    // A folder with the program's name is not the program
    let other = bench.tmp.path().join("other");
    std::fs::create_dir_all(exe_in(&other, "claude")).unwrap();
    assert_eq!(find_program_in("claude", &[other], cfg!(windows)), None);
}

#[cfg(unix)]
#[test]
fn find_program_takes_only_a_file_that_may_be_run() {
    use std::os::unix::fs::PermissionsExt;
    let bench = bench();
    std::fs::set_permissions(bench.exe("claude"), std::fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(bench.agents.find_program("claude"), None);
    assert_eq!(bench.agents.find_program("codex"), Some(bench.exe("codex")));
}

#[test]
fn find_program_in_on_windows_takes_only_a_real_executable_never_a_cmd_shim() {
    // A .cmd shim needs a shell, and nothing here is started through one
    let bench = bench();
    let shims = bench.tmp.path().join("shims");
    std::fs::create_dir(&shims).unwrap();
    std::fs::write(shims.join("claude.cmd"), "").unwrap();
    std::fs::write(shims.join("claude"), "").unwrap();
    assert_eq!(find_program_in("claude", std::slice::from_ref(&shims), true), None);
    std::fs::write(shims.join("claude.exe"), "").unwrap();
    assert_eq!(find_program_in("claude", std::slice::from_ref(&shims), true), Some(shims.join("claude.exe")));
}

#[test]
fn default_search_dirs_path_first_then_the_places_these_programs_install_to_each_once() {
    let path = std::env::join_paths(["/usr/bin", "/opt/homebrew/bin"]).unwrap();
    let dirs = default_search_dirs(&SearchEnv { path: Some(path), local_app_data: None, home: PathBuf::from("/home/u"), windows: false });
    assert_eq!(dirs[..2], [PathBuf::from("/usr/bin"), PathBuf::from("/opt/homebrew/bin")]);
    assert!(dirs.contains(&Path::new("/home/u").join(".local").join("bin")));
    assert_eq!(dirs.iter().filter(|d| *d == Path::new("/opt/homebrew/bin")).count(), 1);
}

#[test]
fn default_search_dirs_on_windows_adds_where_the_installers_put_them() {
    let env = SearchEnv { path: None, local_app_data: Some(OsString::from("L")), home: PathBuf::from("H"), windows: true };
    assert_eq!(
        default_search_dirs(&env),
        [
            Path::new("H").join(".local").join("bin"),
            Path::new("H").join(".bun").join("bin"),
            Path::new("H").join(".volta").join("bin"),
            Path::new("H").join("scoop").join("shims"),
            Path::new("L").join("Programs").join("claude"),
            Path::new("L").join("Programs").join("codex"),
            Path::new("L").join("Programs").join("OpenAI").join("Codex").join("bin"),
            Path::new("L").join("Microsoft").join("WinGet").join("Links"),
        ]
    );
    assert_eq!(
        default_search_dirs(&SearchEnv { local_app_data: None, ..env.clone() }),
        [
            Path::new("H").join(".local").join("bin"),
            Path::new("H").join(".bun").join("bin"),
            Path::new("H").join(".volta").join("bin"),
            Path::new("H").join("scoop").join("shims"),
        ]
    );
}

#[test]
fn search_dirs_folders_handed_in_by_a_test_are_all_that_is_searched() {
    let bench = bench();
    assert_eq!(bench.agents.search_dirs(), std::slice::from_ref(&bench.bin));
}
