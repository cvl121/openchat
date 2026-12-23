//! The environment a program is started with.
//!
//! A program gets this app's environment (it finds its own configuration and sign-in through
//! it, as it does when the user starts it in a terminal), with two changes:
//!
//! - PATH is the folders that were searched for the program, the program's own folder first. A
//!   program installed by a package manager needs its runtime beside it, and an app started
//!   from the Dock or the Start menu has a PATH that names neither.
//! - `ELECTRON_RUN_AS_NODE` is taken out. The shell or the program this app was started from
//!   may have it set, and a Node-based program that inherits it misbehaves.
//!
//! Nothing is added to it: no API key and nothing else of the app's settings is ever put into
//! a program's environment.

use std::ffi::{OsStr, OsString};
use std::path::PathBuf;

/// What separates the folders in PATH.
const PATH_DELIMITER: &str = if cfg!(windows) { ";" } else { ":" };

/// `vars` with PATH set to `dirs`, and without what must not reach a program.
pub(crate) fn env_with_path(vars: impl Iterator<Item = (OsString, OsString)>, dirs: &[PathBuf]) -> Vec<(OsString, OsString)> {
    let mut env: Vec<(OsString, OsString)> = vars.collect();
    let mut path = OsString::new();
    for (i, dir) in dirs.iter().enumerate() {
        if i > 0 {
            path.push(PATH_DELIMITER);
        }
        path.push(dir);
    }
    let is = |name: &OsStr, wanted: &str| name.to_str().is_some_and(|name| name.eq_ignore_ascii_case(wanted));
    // The variable is spelled Path on Windows
    match env.iter_mut().find(|(name, _)| is(name, "PATH")) {
        Some((_, value)) => *value = path,
        None => env.push(("PATH".into(), path)),
    }
    // See the module's documentation. Variable names are case-insensitive on Windows only.
    env.retain(|(name, _)| if cfg!(windows) { !is(name, "ELECTRON_RUN_AS_NODE") } else { name != "ELECTRON_RUN_AS_NODE" });
    env
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(pairs: &[(&str, &str)]) -> Vec<(OsString, OsString)> {
        pairs.iter().map(|(name, value)| (OsString::from(name), OsString::from(value))).collect()
    }

    #[test]
    fn a_program_gets_the_apps_environment_with_the_searched_folders_on_path() {
        let dirs = [PathBuf::from("a"), PathBuf::from("b")];
        let joined = format!("a{PATH_DELIMITER}b");
        // The variable keeps the spelling it has (Path on Windows), and is not doubled
        let given = env_with_path(env(&[("HOME", "h"), ("Path", "old"), ("LANG", "x")]).into_iter(), &dirs);
        assert_eq!(given, env(&[("HOME", "h"), ("Path", &joined), ("LANG", "x")]));
        // Where there is none, there is one now
        assert_eq!(env_with_path(env(&[("HOME", "h")]).into_iter(), &dirs), env(&[("HOME", "h"), ("PATH", &joined)]));
    }

    #[test]
    fn electron_run_as_node_never_reaches_a_program() {
        let given = env_with_path(env(&[("ELECTRON_RUN_AS_NODE", "1"), ("PATH", "p"), ("ELECTRON_NO_ASAR", "1")]).into_iter(), &[]);
        assert_eq!(given, env(&[("PATH", ""), ("ELECTRON_NO_ASAR", "1")]));
    }
}
