//! Finding a program on this computer: which folders are searched, and what counts as the
//! program in one of them.
//!
//! The name that is looked for is the `command` of a row of the agent table
//! (`openchat_core::shared::cli_agents`), never text from the page. What is found is a full path
//! to a file, and that path is what is started (`program`): nothing is ever looked up again by a
//! shell or by the system's own PATH search.
//!
//! [`CliAgents`](crate::CliAgents) searches [`default_search_dirs`] of this process; tests hand
//! it folders of their own. The folders searched are also what a started program gets as its
//! PATH (`environment`).

use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// What [`default_search_dirs`] goes by: the two environment variables it reads, the home
/// folder, and which system's install places to add.
#[derive(Debug, Clone, Default)]
pub struct SearchEnv {
    /// `PATH`.
    pub path: Option<OsString>,
    /// `LOCALAPPDATA` (Windows).
    pub local_app_data: Option<OsString>,
    /// The user's home folder.
    pub home: PathBuf,
    /// Whether to add the places programs install to on Windows (true) or on macOS and Linux
    /// (false).
    pub windows: bool,
}

impl SearchEnv {
    /// This process's.
    pub fn current() -> Self {
        Self {
            path: std::env::var_os("PATH"),
            local_app_data: std::env::var_os("LOCALAPPDATA"),
            home: std::env::home_dir().unwrap_or_default(),
            windows: cfg!(windows),
        }
    }
}

/// `items` in their order, each once: the first of several equal ones stays.
pub(crate) fn unique<T: PartialEq>(items: impl IntoIterator<Item = T>) -> Vec<T> {
    let mut out = Vec::new();
    for item in items {
        if !out.contains(&item) {
            out.push(item);
        }
    }
    out
}

fn parse_semver_key(name: &str) -> Vec<u64> {
    name.trim_start_matches('v').split('.').map(|part| part.parse::<u64>().unwrap_or(0)).collect()
}

/// Any `~/.nvm/versions/node/*/bin` folders present on disk, newest Node version first so
/// `#!/usr/bin/env node` shims work when the app is launched from the Dock or desktop menu.
fn nvm_node_bins(home: &Path) -> Vec<PathBuf> {
    let versions = home.join(".nvm").join("versions").join("node");
    let Ok(entries) = std::fs::read_dir(versions) else { return Vec::new() };
    let mut dirs: Vec<(Vec<u64>, String, PathBuf)> = entries
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            Some((parse_semver_key(&name), name, entry.path().join("bin")))
        })
        .collect();
    dirs.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
    dirs.into_iter().map(|(_, _, bin)| bin).collect()
}

/// Where a program may be: PATH, then the places these programs install to. An
/// app started from the Dock or the Start menu does not get the PATH a
/// terminal has, so PATH alone misses most installs.
pub fn default_search_dirs(env: &SearchEnv) -> Vec<PathBuf> {
    let from_path = env
        .path
        .as_deref()
        .map(|path| std::env::split_paths(path).filter(|dir| !dir.as_os_str().is_empty()).collect::<Vec<_>>())
        .unwrap_or_default();
    let home = &env.home;
    let known = if env.windows {
        let local = env.local_app_data.as_deref().filter(|dir| !dir.is_empty()).map(Path::new);
        let mut known = vec![
            home.join(".local").join("bin"),
            home.join(".bun").join("bin"),
            home.join(".volta").join("bin"),
            home.join("scoop").join("shims"),
        ];
        if let Some(dir) = local {
            known.push(dir.join("Programs").join("claude"));
            known.push(dir.join("Programs").join("codex"));
            known.push(dir.join("Programs").join("OpenAI").join("Codex").join("bin"));
            known.push(dir.join("Microsoft").join("WinGet").join("Links"));
        }
        known
    } else {
        let mut known = vec![
            home.join(".local").join("bin"),
            home.join(".claude").join("local"),
            home.join(".cargo").join("bin"),
            home.join(".npm-global").join("bin"),
            home.join(".local").join("share").join("pnpm"),
            home.join("Library").join("pnpm"),
            home.join(".bun").join("bin"),
            home.join(".volta").join("bin"),
            home.join(".local").join("share").join("mise").join("shims"),
            home.join(".asdf").join("shims"),
            home.join(".local").join("share").join("fnm").join("aliases").join("default").join("bin"),
            home.join(".fnm").join("aliases").join("default").join("bin"),
        ];
        known.extend(nvm_node_bins(home));
        known.push(PathBuf::from("/opt/homebrew/bin"));
        known.push(PathBuf::from("/usr/local/bin"));
        known
    };
    unique(from_path.into_iter().chain(known))
}

/// Whether this process may run `file`: on macOS and Linux its permission bits say. On Windows
/// every file passes here, and the file's extension decides (see [`find_program_in`]).
#[cfg(unix)]
fn may_run(file: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(path) = std::ffi::CString::new(file.as_os_str().as_bytes()) else { return false };
    // SAFETY: access(2) reads the NUL-terminated path it is given, which
    // `path` is for the whole call, and nothing else.
    unsafe { libc::access(path.as_ptr(), libc::X_OK) == 0 }
}

#[cfg(not(unix))]
fn may_run(_file: &Path) -> bool {
    true
}

/// The full path of the program called `command` in the first of `dirs` that has it, or `None`.
/// The name is one of the two in the table, never text from the page. With `windows` the file
/// looked for is `<command>.exe`, and only that: a .cmd shim can be started only through a
/// shell, which this crate never uses (a shell would re-read the arguments).
pub fn find_program_in(command: &str, dirs: &[PathBuf], windows: bool) -> Option<PathBuf> {
    let name = if windows { format!("{command}.exe") } else { command.to_owned() };
    dirs.iter().map(|dir| dir.join(&name)).find(|full| {
        // A folder with the program's name is not the program
        std::fs::metadata(full).is_ok_and(|found| found.is_file()) && (windows || may_run(full))
    })
}
