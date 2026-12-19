//! Starts a command-line agent (Claude Code, Codex CLI) for one reply and
//! reads its answer back: the port of src/main/cliAgents.js. The rules this
//! module keeps are in prompt.rs; in short: the user's own installed program,
//! as published, signed in by the user, asked for a reply and nothing else.
//!
//! Free of Tauri, like the stores: the confirmation dialog is handed in by
//! the app, and tests swap the function that starts a program and the folders
//! that are searched.

use crate::js;
use crate::program::{Child, Exit, Killer, Launch, Signal, SpawnFn, start_program};
use crate::prompt::{AgentEvent, InvocationOptions, LineReader, ReadableDir, data_access_note, invocation_for};
use indexmap::IndexMap;
use openchat_core::shared::{CliAgent, cli_agent, cli_agents};
use openchat_core::text::truncate_chars;
use openchat_core::{CancellationToken, DataFolder, ReplyCallbacks, t};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::time::Instant;

/// A one-shot request (a title, a summary) that produces nothing for this long is given up.
pub const QUIET_TIMEOUT: Duration = Duration::from_millis(180_000);
const VERSION_TIMEOUT: Duration = Duration::from_millis(8000);
/// How much of what a program wrote to standard error is kept: the end of it.
/// In characters (the JavaScript counts UTF-16 units), never cutting one.
const STDERR_KEEP: usize = 4000;
/// A program told to stop that is still running after this long is ended the hard way.
pub const KILL_GRACE: Duration = Duration::from_millis(3000);
/// Settings → Test Connection gives the program this long.
const TEST_TIMEOUT: Duration = Duration::from_millis(90_000);
/// More than this from `--version` is not a version (Node's `execFile` gives up at the same size).
const VERSION_MAX_BYTES: u64 = 1024 * 1024;
/// How much of an error is shown: the end of it, where the cause is.
const FAILURE_KEEP: usize = 600;

/// The two switches (`settings.cliAgents`): whether the app may start
/// command-line agents at all, and whether they may read the app's data.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SwitchState {
    pub enabled: bool,
    pub data_access: bool,
}

/// Where the switches are kept. The app implements this over the settings
/// store, which is the only place they change (a save from the page does not
/// touch them).
pub trait Switches: Send + Sync {
    fn state(&self) -> SwitchState;
    /// Store the switches and return them as they now are.
    fn set(&self, next: SwitchState) -> openchat_core::Result<SwitchState>;
}

/// What the user is asked before a switch goes on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Question {
    /// May the app start command-line agents?
    #[serde(rename = "enable")]
    Enable,
    /// May they read the documents and conversations?
    #[serde(rename = "dataAccess")]
    DataAccess,
}

impl Question {
    /// The name the JavaScript `confirm(what)` was called with.
    pub fn as_str(self) -> &'static str {
        match self {
            Question::Enable => "enable",
            Question::DataAccess => "dataAccess",
        }
    }
}

/// Why a reply did not come.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SendError {
    /// The user stopped the request (the JavaScript `AbortError`): not a failure to show.
    Stopped,
    /// Anything else, as the text the user is shown.
    Failed(String),
}

impl SendError {
    pub fn is_stopped(&self) -> bool {
        matches!(self, SendError::Stopped)
    }

    pub fn message(&self) -> &str {
        match self {
            SendError::Stopped => "The request was stopped",
            SendError::Failed(message) => message,
        }
    }
}

impl std::fmt::Display for SendError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.message())
    }
}

impl std::error::Error for SendError {}

impl From<SendError> for openchat_core::Error {
    fn from(err: SendError) -> Self {
        openchat_core::Error::new(err.message())
    }
}

/// One program in `status()`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AgentStatus {
    pub found: bool,
    /// The program's full path, or "" where it was not found.
    pub path: String,
    /// The first line of `--version`, or "" where that is not known.
    pub version: String,
}

/// What Settings shows: the two switches, and for each program whether it was found and its version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub enabled: bool,
    pub data_access: bool,
    pub agents: IndexMap<String, AgentStatus>,
}

/// A model name the program is known to accept.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Model {
    pub id: String,
}

/// What Settings → Test Connection shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionTest {
    pub ok: bool,
    pub latency_ms: u64,
    pub sample: String,
}

/// What `search_dirs` goes by: the two environment variables it reads, the
/// home folder, and which system's install places to add.
#[derive(Debug, Clone, Default)]
pub struct SearchEnv {
    /// `PATH`.
    pub path: Option<OsString>,
    /// `LOCALAPPDATA` (Windows).
    pub local_app_data: Option<OsString>,
    pub home: PathBuf,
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

fn unique<T: PartialEq>(items: impl IntoIterator<Item = T>) -> Vec<T> {
    let mut out = Vec::new();
    for item in items {
        if !out.contains(&item) {
            out.push(item);
        }
    }
    out
}

/// Where a program may be: PATH, then the places these programs install to. An
/// app started from the Dock or the Start menu does not get the PATH a
/// terminal has, so PATH alone misses most installs.
pub fn search_dirs(env: &SearchEnv) -> Vec<PathBuf> {
    let from_path = env
        .path
        .as_deref()
        .map(|path| std::env::split_paths(path).filter(|dir| !dir.as_os_str().is_empty()).collect::<Vec<_>>())
        .unwrap_or_default();
    let home = &env.home;
    let known = if env.windows {
        let local = env.local_app_data.as_deref().filter(|dir| !dir.is_empty()).map(Path::new);
        let mut known = vec![home.join(".local").join("bin")];
        known.extend(local.map(|dir| dir.join("Programs").join("claude")));
        known.extend(local.map(|dir| dir.join("Programs").join("codex")));
        known
    } else {
        vec![
            home.join(".local").join("bin"),
            home.join(".claude").join("local"),
            home.join(".npm-global").join("bin"),
            home.join(".bun").join("bin"),
            home.join(".volta").join("bin"),
            PathBuf::from("/opt/homebrew/bin"),
            PathBuf::from("/usr/local/bin"),
        ]
    };
    unique(from_path.into_iter().chain(known))
}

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

/// The program's full path, or `None`. The name is one of the two in the
/// table, never text from the page. On Windows only a real executable is
/// taken: a .cmd shim can be started only through a shell, which this crate
/// never uses (a shell would re-read the arguments).
pub fn find_program(command: &str, dirs: &[PathBuf], windows: bool) -> Option<PathBuf> {
    let name = if windows { format!("{command}.exe") } else { command.to_owned() };
    dirs.iter().map(|dir| dir.join(&name)).find(|full| {
        // A folder with the program's name is not the program
        std::fs::metadata(full).is_ok_and(|found| found.is_file()) && (windows || may_run(full))
    })
}

const PATH_DELIMITER: &str = if cfg!(windows) { ";" } else { ":" };

static SIGN_IN_HINT: LazyLock<Regex> = LazyLock::new(|| {
    // (?-u): the JavaScript pattern is not a Unicode one, so its "i" and its \b know ASCII only
    Regex::new(r"(?i-u)log ?in|sign ?in|auth|credential|unauthori[sz]ed|\b401\b|api key").expect("a valid pattern")
});

static SAFE_MODEL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z0-9][A-Za-z0-9._:/@-]*$").expect("a valid pattern"));

/// A failure of the program `agent`, as the user is shown it: the end of what
/// the program said, and how to sign in when that looks like the trouble.
fn failure(agent: &CliAgent, message: &str) -> SendError {
    // The JavaScript `slice(-600)` counts UTF-16 units; this counts characters and never cuts one
    let kept = js::last_chars(js::trim(message), FAILURE_KEEP);
    let text = if kept.is_empty() { t!("errors.agentNoOutput") } else { kept.to_owned() };
    let mut full = t!("errors.agentFailed", label = agent.label, msg = text);
    if SIGN_IN_HINT.is_match(&text) {
        full.push(' ');
        full.push_str(&t!("errors.agentSignIn", label = agent.label, command = agent.sign_in));
    }
    SendError::Failed(full)
}

/// `vars` with PATH set to `dirs`, and without what must not reach a program.
fn child_env(vars: impl Iterator<Item = (OsString, OsString)>, dirs: &[PathBuf]) -> Vec<(OsString, OsString)> {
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
    // Set by Electron in some launches; it would make a Node-based program
    // misbehave. This app is not Electron any more, but an older install or
    // the shell that started it may still have it set.
    env.retain(|(name, _)| if cfg!(windows) { !is(name, "ELECTRON_RUN_AS_NODE") } else { name != "ELECTRON_RUN_AS_NODE" });
    env
}

type Live = Arc<Mutex<HashMap<u64, Arc<dyn Killer>>>>;

/// A running program's place in the list of them: taken out when this is
/// dropped, however the request that started the program ends.
struct LiveEntry {
    live: Live,
    id: u64,
}

impl Drop for LiveEntry {
    fn drop(&mut self) {
        self.live.lock().unwrap_or_else(|e| e.into_inner()).remove(&self.id);
    }
}

/// Read and throw away, to the end.
async fn drain(mut stream: Box<dyn AsyncRead + Send + Unpin>) {
    let _ = tokio::io::copy(&mut stream, &mut tokio::io::sink()).await;
}

/// The rest of a program's life after its request is over (stopped, or given
/// up): asked to end now, ended the hard way if it is still there after the
/// grace period. What it still says is read and thrown away, so that it is
/// not left stuck writing to a pipe nobody reads.
fn end_in_background(child: Child, entry: LiveEntry) {
    let Child { stdin, stdout, stderr, killer, mut exit } = child;
    killer.kill(Signal::Term);
    tokio::spawn(async move {
        let _entry = entry;
        drop(stdin);
        let gone = async {
            tokio::select! {
                _ = &mut exit => return,
                _ = tokio::time::sleep(KILL_GRACE) => {}
            }
            killer.kill(Signal::Kill);
            let _ = exit.await;
        };
        let reading = async {
            tokio::join!(drain(stdout), drain(stderr));
            std::future::pending::<()>().await
        };
        tokio::select! {
            _ = gone => {}
            _ = reading => {}
        }
    });
}

/// One reply being read: the text so far and what the program has reported.
struct Reply<'a> {
    read_line: LineReader,
    callbacks: &'a ReplyCallbacks,
    cancel: &'a CancellationToken,
    full: String,
    need_break: bool,
    /// An error the program reported in its stream.
    reported: Option<String>,
}

impl Reply<'_> {
    /// Take one line of the program's output. False once the request has been
    /// stopped (a callback may be what stopped it): what still arrives
    /// belongs to nobody.
    fn take(&mut self, line: &str) -> bool {
        for event in (self.read_line)(line) {
            if self.cancel.is_cancelled() {
                return false;
            }
            match event {
                AgentEvent::TextBreak => {
                    if !self.full.is_empty() {
                        self.need_break = true;
                    }
                }
                AgentEvent::Text { text, whole } => {
                    // A program that delivers whole messages or resumes after a tool call
                    // may send several text blocks: keep them separated
                    let mut piece = String::new();
                    if !self.full.is_empty() && (whole || self.need_break) && !self.full.ends_with("\n\n") {
                        piece.push_str(if self.full.ends_with('\n') { "\n" } else { "\n\n" });
                    }
                    self.need_break = false;
                    piece.push_str(&text);
                    self.full.push_str(&piece);
                    self.callbacks.chunk(&piece);
                }
                AgentEvent::Reasoning(text) => self.callbacks.reasoning(&text),
                AgentEvent::Usage(usage) => self.callbacks.usage(&usage),
                AgentEvent::FinishReason(reason) => self.callbacks.finish_reason(&reason),
                AgentEvent::Error(message) => self.reported = Some(message),
                AgentEvent::Completed => {
                    // The turn ended well: an error on the way was one it recovered from
                    if !self.full.is_empty() {
                        self.reported = None;
                    }
                }
                AgentEvent::Final(text) => {
                    // Nothing was streamed (a program version without partial messages)
                    if !text.is_empty() && self.full.is_empty() {
                        self.full = text;
                        self.callbacks.chunk(&self.full);
                    }
                }
            }
        }
        !self.cancel.is_cancelled()
    }
}

/// The end of what a program wrote to standard error, as text. `bytes` may
/// begin inside a character (it is the tail of a longer stream).
fn stderr_text(bytes: &[u8]) -> String {
    let start = bytes.iter().take(3).take_while(|b| (**b & 0xC0) == 0x80).count();
    let text = String::from_utf8_lossy(&bytes[start..]);
    js::last_chars(&text, STDERR_KEEP).to_owned()
}

/// The command-line agents: finding the programs, the switches that guard
/// them, starting one for a reply, and stopping what is running.
pub struct CliAgents {
    data: DataFolder,
    switches: Arc<dyn Switches>,
    spawn: SpawnFn,
    /// Tests: these folders are searched for the programs, and no others.
    search: Option<Vec<PathBuf>>,
    live: Live,
    next_child: AtomicU64,
    /// Switch changes take turns, so an earlier confirmation dialog cannot
    /// overwrite a concurrent disable or re-enable agents without an 'enable' prompt.
    configure_queue: tokio::sync::Mutex<()>,
}

impl CliAgents {
    /// `data` is where the program's workspace and the folders it may read
    /// are; `switches` is where the two switches are kept.
    pub fn new(data: DataFolder, switches: Arc<dyn Switches>) -> Self {
        Self {
            data,
            switches,
            spawn: Arc::new(start_program),
            search: None,
            live: Live::default(),
            next_child: AtomicU64::new(0),
            configure_queue: tokio::sync::Mutex::new(()),
        }
    }

    /// Tests: replace the function that starts a program.
    pub fn with_spawn(mut self, spawn: SpawnFn) -> Self {
        self.spawn = spawn;
        self
    }

    /// Tests: search these folders for the programs, and no others.
    pub fn with_search_dirs(mut self, dirs: Vec<PathBuf>) -> Self {
        self.search = Some(dirs);
        self
    }

    /// The folders that are searched for the programs.
    pub fn search_dirs(&self) -> Vec<PathBuf> {
        match &self.search {
            Some(dirs) => dirs.clone(),
            None => search_dirs(&SearchEnv::current()),
        }
    }

    /// The full path of the program called `command` (a name from the table), or `None`.
    pub fn find_program(&self, command: &str) -> Option<PathBuf> {
        find_program(command, &self.search_dirs(), cfg!(windows))
    }

    /// The environment a program gets: the app's, with the folders that were
    /// searched on PATH (a program installed by a package manager needs its
    /// runtime beside it).
    fn child_env(&self, program: &Path) -> Vec<(OsString, OsString)> {
        let dirs = unique(program.parent().map(Path::to_path_buf).into_iter().chain(self.search_dirs()));
        child_env(std::env::vars_os(), &dirs)
    }

    /// The first line of what `program --version` prints, or "" where that
    /// cannot be had (a file that cannot be run at all: found, version unknown).
    async fn program_version(&self, program: &Path) -> String {
        let launch = Launch { program: program.to_path_buf(), args: vec!["--version".to_owned()], cwd: None, env: self.child_env(program) };
        let Ok(child) = (self.spawn)(launch) else { return String::new() };
        let Child { stdin, stdout, stderr, killer: _killer, exit } = child;
        // Nothing is asked of it on standard input
        drop(stdin);
        let answer = async {
            let mut out = Vec::new();
            let mut limited = stdout.take(VERSION_MAX_BYTES + 1);
            let (read, _, exit) = tokio::join!(limited.read_to_end(&mut out), drain(stderr), exit);
            let ended_well = exit.is_ok_and(|exit| exit.code == Some(0));
            (read.is_ok() && ended_well && out.len() as u64 <= VERSION_MAX_BYTES).then_some(out)
        };
        // Given up on (too slow, too much): dropping the child here ends it
        let Ok(Some(out)) = tokio::time::timeout(VERSION_TIMEOUT, answer).await else { return String::new() };
        let text = String::from_utf8_lossy(&out);
        let first = js::trim(&text).split('\n').next().unwrap_or_default();
        let first = first.strip_suffix('\r').unwrap_or(first);
        // 60 characters where the JavaScript took 60 UTF-16 units
        truncate_chars(first, 60).to_owned()
    }

    /// What Settings shows: the two switches, and for each program whether it was found and its version.
    pub async fn status(&self) -> Status {
        let found = futures_util::future::join_all(cli_agents().iter().map(|(id, agent)| async move {
            let program = self.find_program(&agent.command);
            let version = match &program {
                Some(program) => self.program_version(program).await,
                None => String::new(),
            };
            let path = program.as_deref().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
            (id.clone(), AgentStatus { found: program.is_some(), path, version })
        }))
        .await;
        let SwitchState { enabled, data_access } = self.switches.state();
        Status { enabled, data_access, agents: found.into_iter().collect() }
    }

    /// Change the switches (`next` is what the page sent: `{ enabled, dataAccess }`).
    /// Switching something on is confirmed by the user in a dialog the app
    /// shows (`confirm(what)` resolves true or false); switching off needs no
    /// question. Returns the switches as they now are.
    ///
    /// Calls take turns, in the order they began to wait: a second one does
    /// not read the switches until the first one's dialog has been answered.
    pub async fn configure<F, Fut>(&self, next: &Value, confirm: F) -> openchat_core::Result<SwitchState>
    where
        F: Fn(Question) -> Fut,
        Fut: Future<Output = bool>,
    {
        let _turn = self.configure_queue.lock().await;
        let current = self.switches.state();
        let on = |key: &str| next.get(key) == Some(&Value::Bool(true));
        let mut wanted = SwitchState { enabled: on("enabled"), data_access: on("enabled") && on("dataAccess") };
        if wanted.enabled && !current.enabled && !confirm(Question::Enable).await {
            return Ok(current);
        }
        if wanted.data_access && !current.data_access && !confirm(Question::DataAccess).await {
            wanted.data_access = false;
        }
        self.switches.set(wanted)
    }

    /// The folder a program is started in: empty, and the app's own.
    fn workspace_dir(&self) -> std::io::Result<PathBuf> {
        let dir = self.data.root().join("agent-workspace");
        std::fs::create_dir_all(&dir)?;
        Ok(dir)
    }

    /// The folders a program may read when the user has allowed it: the document
    /// library, the conversations, and what was attached to them. Never user/
    /// (the settings, with the API keys), presets/ or index/.
    fn readable_dirs(&self) -> Vec<ReadableDir> {
        [
            (self.data.documents_dir(), "documents the user added to the app (plain text)"),
            (
                self.data.assistant_chats_dir(),
                "earlier conversations, one .jsonl file each: the first line is a JSON header (its \"title\" is the conversation's title), every other line one message (\"is_user\", \"mes\")",
            ),
            (
                self.data.uploads_dir(),
                "files attached to messages and images made in the app; a message names its attachments as \"[Attached file: uploads/<name>]\", with <name> the file in this folder",
            ),
        ]
        .into_iter()
        .filter(|(path, _)| path.exists())
        .map(|(path, what)| ReadableDir { path: path.to_string_lossy().into_owned(), what: what.to_owned() })
        .collect()
    }

    /// Stop every running program (called when the app quits): each is asked
    /// to end, and ended the hard way if it is still there after the grace
    /// period. The second step needs the process to still be alive by then,
    /// as it did in the JavaScript.
    pub fn kill_all(&self) {
        let killers: Vec<Arc<dyn Killer>> = self.live.lock().unwrap_or_else(|e| e.into_inner()).drain().map(|(_, killer)| killer).collect();
        if killers.is_empty() {
            return;
        }
        for killer in &killers {
            killer.kill(Signal::Term);
        }
        let force = move || killers.iter().for_each(|killer| killer.kill(Signal::Kill));
        match tokio::runtime::Handle::try_current() {
            Ok(runtime) => {
                runtime.spawn(async move {
                    tokio::time::sleep(KILL_GRACE).await;
                    force();
                });
            }
            // Called from outside the runtime (a quit handler): a thread keeps the time
            Err(_) => {
                std::thread::spawn(move || {
                    std::thread::sleep(KILL_GRACE);
                    force();
                });
            }
        }
    }

    /// Ask a command-line agent for a reply. Same contract as the provider
    /// crate's `send_message`: text arrives through `callbacks.on_chunk` as it
    /// is produced and the whole reply is the returned value; `cancel` stops
    /// the program. A stopped request is over at once, whenever the program
    /// itself gets round to exiting.
    ///
    /// `config` is the provider configuration the page sends; only `provider`
    /// (which program, by its id in the table) and `model` are read. Nothing
    /// else in it, an API key least of all, reaches the program.
    pub async fn send_message(
        &self,
        messages: &[Value],
        config: &Value,
        callbacks: &ReplyCallbacks,
        cancel: &CancellationToken,
    ) -> Result<String, SendError> {
        let provider = config.get("provider");
        let Some((id, agent)) = provider.and_then(Value::as_str).and_then(|id| Some((id, cli_agent(id)?))) else {
            return Err(SendError::Failed(format!("Not a command-line agent: {}", js::string(provider))));
        };
        let switches = self.switches.state();
        if !switches.enabled {
            return Err(SendError::Failed(t!("errors.agentsOff")));
        }
        let Some(program) = self.find_program(&agent.command) else {
            return Err(SendError::Failed(t!("errors.agentNotFound", label = agent.label, command = agent.command)));
        };
        if cancel.is_cancelled() {
            return Err(SendError::Stopped);
        }

        let model = config.get("model").and_then(Value::as_str).map(js::trim).unwrap_or_default();
        if !model.is_empty() && !SAFE_MODEL.is_match(model) {
            return Err(failure(agent, &format!("invalid model name: {model}")));
        }

        let cwd = self.workspace_dir().map_err(|err| SendError::Failed(err.to_string()))?;
        let dirs = if switches.data_access { self.readable_dirs() } else { Vec::new() };
        let read_dirs: Vec<String> = dirs.iter().map(|d| d.path.clone()).collect();
        let invocation = invocation_for(
            id,
            &InvocationOptions { messages, model, read_dirs: &read_dirs, read_note: &data_access_note(&dirs), cwd: &cwd.to_string_lossy() },
        );

        let launch = Launch { program: program.clone(), args: invocation.args, cwd: Some(cwd), env: self.child_env(&program) };
        let mut child = (self.spawn)(launch).map_err(|err| failure(agent, &err.to_string()))?;
        let entry = {
            let id = self.next_child.fetch_add(1, Ordering::Relaxed);
            self.live.lock().unwrap_or_else(|e| e.into_inner()).insert(id, child.killer.clone());
            LiveEntry { live: self.live.clone(), id }
        };

        // Nobody is watching a one-shot request: do not wait on a stuck program for ever
        let one_shot = callbacks.on_chunk.is_none();
        let quiet = tokio::time::sleep(QUIET_TIMEOUT);
        tokio::pin!(quiet);

        // The prompt is written while the answer is read: a program that
        // speaks before it has read everything must not leave both sides
        // waiting. It may also exit before it has read everything (not signed
        // in, bad option), which is not an error of its own.
        let prompt = invocation.prompt;
        let mut stdin = std::mem::replace(&mut child.stdin, Box::new(tokio::io::sink()));
        let writing = async move {
            let _ = stdin.write_all(prompt.as_bytes()).await;
            let _ = stdin.shutdown().await;
        };
        tokio::pin!(writing);
        let mut written = false;

        let mut reply =
            Reply { read_line: invocation.read_line, callbacks, cancel, full: String::new(), need_break: false, reported: None };
        // Output arrives in pieces that can end inside a line, or inside a
        // character: lines are cut out of the bytes, and only a whole line is
        // read as text (a line feed is never part of a longer character).
        let mut buffered: Vec<u8> = Vec::new();
        let mut stderr: Vec<u8> = Vec::new();
        let mut out_chunk = vec![0u8; 16 * 1024];
        let mut err_chunk = vec![0u8; 4 * 1024];
        let mut out_open = true;
        let mut err_open = true;
        let mut exit: Option<Exit> = None;

        // The program is done when it has exited and both streams have ended (Node's `close`)
        while out_open || err_open || exit.is_none() {
            tokio::select! {
                biased;
                _ = cancel.cancelled() => {
                    end_in_background(child, entry);
                    return Err(SendError::Stopped);
                }
                _ = &mut quiet, if one_shot => {
                    end_in_background(child, entry);
                    return Err(failure(agent, &t!("errors.agentTimeout")));
                }
                _ = &mut writing, if !written => written = true,
                read = child.stdout.read(&mut out_chunk), if out_open => match read {
                    Ok(n) if n > 0 => {
                        quiet.as_mut().reset(Instant::now() + QUIET_TIMEOUT);
                        buffered.extend_from_slice(&out_chunk[..n]);
                        let mut from = 0;
                        while let Some(at) = buffered[from..].iter().position(|b| *b == b'\n') {
                            let line = String::from_utf8_lossy(&buffered[from..from + at]).into_owned();
                            from += at + 1;
                            if !reply.take(&line) {
                                end_in_background(child, entry);
                                return Err(SendError::Stopped);
                            }
                        }
                        buffered.drain(..from);
                    }
                    _ => out_open = false,
                },
                read = child.stderr.read(&mut err_chunk), if err_open => match read {
                    Ok(n) if n > 0 => {
                        stderr.extend_from_slice(&err_chunk[..n]);
                        // Only the end is kept. A character is at most four
                        // bytes, so this many bytes hold the characters wanted.
                        let keep = STDERR_KEEP * 4 + 4;
                        if stderr.len() > keep * 2 {
                            stderr.drain(..stderr.len() - keep);
                        }
                    }
                    _ => err_open = false,
                },
                ended = &mut child.exit, if exit.is_none() => match ended {
                    Ok(ended) => exit = Some(ended),
                    Err(err) => return Err(failure(agent, &err.to_string())),
                },
            }
        }
        drop(entry);
        let exit = exit.unwrap_or_default();

        let rest = String::from_utf8_lossy(&buffered);
        if !js::trim(&rest).is_empty() && !reply.take(&rest) {
            return Err(SendError::Stopped);
        }
        let stderr = {
            let keep = STDERR_KEEP * 4 + 4;
            stderr_text(&stderr[stderr.len().saturating_sub(keep)..])
        };
        if let Some(reported) = &reply.reported {
            return Err(failure(agent, reported));
        }
        if exit.code != Some(0) {
            let detail = if !stderr.is_empty() {
                stderr
            } else if let Some(code) = exit.code {
                format!("exit code {code}")
            } else {
                format!("signal {}", exit.signal.as_deref().unwrap_or("unknown"))
            };
            return Err(failure(agent, &detail));
        }
        if reply.full.is_empty() {
            return Err(failure(agent, &stderr));
        }
        Ok(reply.full)
    }

    /// The model names the program is known to accept; the user may type any other.
    pub fn list_models(&self, config: &Value) -> Vec<Model> {
        let agent = config.get("provider").and_then(Value::as_str).and_then(cli_agent);
        agent.map(|agent| agent.models.iter().map(|id| Model { id: id.clone() }).collect()).unwrap_or_default()
    }

    /// Settings → Test Connection: one short real question to the program.
    pub async fn test_connection(&self, config: &Value) -> Result<ConnectionTest, SendError> {
        let started = Instant::now();
        let messages = [json!({ "role": "user", "content": "Say \"ok\" and nothing else." })];
        let cancel = CancellationToken::new();
        let callbacks = ReplyCallbacks::default();
        let text = {
            let asking = self.send_message(&messages, config, &callbacks, &cancel);
            tokio::pin!(asking);
            tokio::select! {
                text = &mut asking => text,
                _ = tokio::time::sleep(TEST_TIMEOUT) => {
                    // Too long: stopped the way the user would stop it
                    cancel.cancel();
                    asking.await
                }
            }
        }?;
        Ok(ConnectionTest {
            ok: true,
            latency_ms: started.elapsed().as_millis() as u64,
            // 80 characters where the JavaScript took 80 UTF-16 units
            sample: truncate_chars(&text, 80).to_owned(),
        })
    }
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
        let given = child_env(env(&[("HOME", "h"), ("Path", "old"), ("LANG", "x")]).into_iter(), &dirs);
        assert_eq!(given, env(&[("HOME", "h"), ("Path", &joined), ("LANG", "x")]));
        // Where there is none, there is one now
        assert_eq!(child_env(env(&[("HOME", "h")]).into_iter(), &dirs), env(&[("HOME", "h"), ("PATH", &joined)]));
    }

    #[test]
    fn electron_run_as_node_never_reaches_a_program() {
        let given = child_env(env(&[("ELECTRON_RUN_AS_NODE", "1"), ("PATH", "p"), ("ELECTRON_NO_ASAR", "1")]).into_iter(), &[]);
        assert_eq!(given, env(&[("PATH", ""), ("ELECTRON_NO_ASAR", "1")]));
    }

    #[test]
    fn a_failure_keeps_the_end_of_what_was_said_and_hints_at_signing_in_only_where_that_is_the_trouble() {
        let codex = cli_agent("codex-cli").unwrap();
        let text = |message: &str| failure(codex, message).message().to_owned();
        assert_eq!(text("  boom \n"), "Codex CLI: boom");
        assert_eq!(text(" \n"), format!("Codex CLI: {}", t!("errors.agentNoOutput")));
        let hint = t!("errors.agentSignIn", label = codex.label, command = codex.sign_in);
        for trouble in [
            "Please LOGIN first",
            "not Signed-in: sign in again",
            "401",
            "HTTP 401 Unauthorised",
            "missing API key",
            "bad credentials",
            "OAuth",
        ] {
            assert_eq!(text(trouble), format!("Codex CLI: {trouble} {hint}"), "{trouble}");
        }
        // As the JavaScript pattern has it: ASCII letters only, and 401 as a number of its own
        for other in ["exit code 2", "signal SIGTERM", "error 4010", "\u{212a}ey: api \u{212a}ey", "unexpected argument"] {
            assert_eq!(text(other), format!("Codex CLI: {other}"), "{other}");
        }
        // The last 600 characters, whole
        let long = format!("{}{}", "a".repeat(1000), "😀".repeat(600));
        assert_eq!(text(&long), format!("Codex CLI: {}", "😀".repeat(600)));
    }

    #[test]
    fn the_end_of_standard_error_is_text_even_when_it_begins_inside_a_character() {
        assert_eq!(stderr_text("plain".as_bytes()), "plain");
        let bytes = "語the cause".as_bytes();
        assert_eq!(stderr_text(&bytes[1..]), "the cause");
        assert_eq!(stderr_text(&bytes[2..]), "the cause");
        let long = "é".repeat(STDERR_KEEP + 10);
        assert_eq!(stderr_text(long.as_bytes()), "é".repeat(STDERR_KEEP));
        // Bytes that are no text at all do not stop it
        assert_eq!(stderr_text(&[b'a', 0xff, b'b']), "a\u{fffd}b");
    }

    #[test]
    fn a_model_name_is_a_name_and_never_an_option() {
        for good in ["sonnet", "gpt-5.2", "claude-opus-4-5@20251101", "openai/gpt-x:free", "o3"] {
            assert!(SAFE_MODEL.is_match(good), "{good}");
        }
        for bad in ["--dangerously-skip-permissions", "-m", "a b", "a\nb", "sonnet\n", "", "é", "a;b", "$(x)"] {
            assert!(!SAFE_MODEL.is_match(bad), "{bad:?}");
        }
    }
}
