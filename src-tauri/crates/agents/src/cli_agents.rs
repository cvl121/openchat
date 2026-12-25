//! [`CliAgents`]: what the app holds to work with the command-line agents.
//!
//! This file has the type, how it is made, and everything it answers but a reply: what
//! Settings shows ([`CliAgents::status`]), changing the switches ([`CliAgents::configure`]),
//! the model list, the connection test, and stopping every program when the app quits.
//! Asking for a reply ([`CliAgents::send_message`]) is in `send`.
//!
//! Free of Tauri, like the stores: the confirmation dialog is handed in by
//! the app, and tests swap the function that starts a program and the folders
//! that are searched.

use crate::discovery::{SearchEnv, default_search_dirs, find_program_in, unique};
use crate::environment::env_with_path;
use crate::error::SendError;
use crate::program::{Child, Launch, Signal, SpawnFn, start_program};
use crate::running::{RunningPrograms, drain};
use crate::switches::{Question, SwitchState, Switches};
use indexmap::IndexMap;
use openchat_core::js_compat::js_trim;
use openchat_core::shared::{cli_agent, cli_agents};
use openchat_core::text::truncate_chars;
use openchat_core::{CancellationToken, DataFolder, ReplyCallbacks};
use serde::Serialize;
use serde_json::{Value, json};
use std::ffi::OsString;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::AsyncReadExt;
use tokio::time::Instant;

/// How long a program is given to print its version.
const VERSION_TIMEOUT: Duration = Duration::from_millis(8000);
/// More than this from `--version` is not a version.
const VERSION_MAX_BYTES: u64 = 1024 * 1024;
/// Settings → Test Connection gives the program this long.
const TEST_TIMEOUT: Duration = Duration::from_millis(90_000);

/// One program in [`Status`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AgentStatus {
    /// Whether the program was found on this computer.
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
    /// The app may start command-line agents.
    pub enabled: bool,
    /// A started program may read the documents, the conversations and their attachments.
    pub data_access: bool,
    /// Each program of the agent table, by its id, in the table's order.
    pub agents: IndexMap<String, AgentStatus>,
}

/// A model name the program is known to accept.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Model {
    /// The name, as it is passed to the program.
    pub id: String,
}

/// What Settings → Test Connection shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionTest {
    /// Always true: a test that fails is an error, not a value.
    pub ok: bool,
    /// How long the program took to answer, in milliseconds.
    pub latency_ms: u64,
    /// The beginning of what it answered (at most 80 characters).
    pub sample: String,
}

/// The command-line agents: finding the programs, the switches that guard
/// them, starting one for a reply, and stopping what is running.
pub struct CliAgents {
    pub(crate) data: DataFolder,
    pub(crate) switches: Arc<dyn Switches>,
    pub(crate) spawn: SpawnFn,
    /// Tests: these folders are searched for the programs, and no others.
    search: Option<Vec<PathBuf>>,
    pub(crate) running: RunningPrograms,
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
            running: RunningPrograms::default(),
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
            None => default_search_dirs(&SearchEnv::current()),
        }
    }

    /// The full path of the program called `command` (a name from the table), or `None`.
    pub fn find_program(&self, command: &str) -> Option<PathBuf> {
        find_program_in(command, &self.search_dirs(), cfg!(windows))
    }

    /// The environment a program gets: the app's, with the folders that were
    /// searched on PATH (a program installed by a package manager needs its
    /// runtime beside it).
    pub(crate) fn child_env(&self, program: &Path) -> Vec<(OsString, OsString)> {
        let dirs = unique(program.parent().map(Path::to_path_buf).into_iter().chain(self.search_dirs()));
        env_with_path(std::env::vars_os(), &dirs)
    }

    /// The first line of what `program --version` prints, or "" where that
    /// cannot be had (a file that cannot be run at all: found, version unknown).
    ///
    /// This is the one start of a program that is not for a reply, and `--version` is its one
    /// argument: the program is asked nothing on standard input and is not started in the
    /// workspace.
    async fn program_version(&self, program: &Path) -> String {
        let launch = Launch { program: program.to_path_buf(), args: vec!["--version".to_owned()], cwd: None, env: self.child_env(program) };
        let Ok(child) = (self.spawn)(launch) else { return String::new() };
        let Child { stdin, stdout, stderr, killer, exit } = child;
        // Nothing is asked of it on standard input
        drop(stdin);
        let answer = async {
            let read_stdout = async {
                let mut out = Vec::new();
                let mut limited = stdout.take(VERSION_MAX_BYTES + 1);
                let res = limited.read_to_end(&mut out).await;
                drop(limited);
                if out.len() as u64 > VERSION_MAX_BYTES {
                    killer.kill(Signal::Kill);
                    return None;
                }
                res.ok().map(|_| out)
            };
            let (out, (), exit) = tokio::join!(read_stdout, drain(stderr), exit);
            let ended_well = exit.is_ok_and(|exit| exit.code == Some(0));
            ended_well.then_some(out).flatten()
        };
        // Given up on (too slow, too much): dropping the child here ends it
        let Ok(Some(out)) = tokio::time::timeout(VERSION_TIMEOUT, answer).await else { return String::new() };
        let text = String::from_utf8_lossy(&out);
        let first = js_trim(&text).split('\n').next().unwrap_or_default();
        let first = first.strip_suffix('\r').unwrap_or(first);
        // At most 60 characters of it
        truncate_chars(first, 60).to_owned()
    }

    /// What Settings shows: the two switches, and for each program whether it was found and its version.
    ///
    /// Each program that is found is started once with `--version`, whether or not the agents
    /// are switched on.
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
    /// Only the value `true` switches something on: what the page sends is not trusted to be a
    /// boolean. Data access is on only together with the agents themselves. A "no" to the first
    /// question leaves everything as it was; a "no" to the second leaves data access off and
    /// stores the rest.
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

    /// Stop every running program (called when the app quits): each is asked
    /// to end, and ended the hard way if it is still there after the grace
    /// period. The second step needs this process to still be alive by then.
    pub fn kill_all(&self) {
        self.running.kill_all();
    }

    /// The model names the program is known to accept; the user may type any other.
    /// `config` is the provider configuration the page sends; only `provider` is read. Empty
    /// for a provider that is not a command-line agent.
    pub fn list_models(&self, config: &Value) -> Vec<Model> {
        let agent = config.get("provider").and_then(Value::as_str).and_then(cli_agent);
        agent.map(|agent| agent.models.iter().map(|id| Model { id: id.clone() }).collect()).unwrap_or_default()
    }

    /// Settings → Test Connection: one short real question to the program, asked the way a
    /// reply is ([`send_message`](Self::send_message), with the same checks and the same
    /// options).
    pub async fn test_connection(&self, config: &Value) -> Result<ConnectionTest, SendError> {
        let started = Instant::now();
        let messages = [json!({ "role": "user", "content": "Say \"ok\" and nothing else." })];
        let cancel = CancellationToken::new();
        let callbacks = ReplyCallbacks::default();
        let mut test_config = config.clone();
        if let Some(obj) = test_config.as_object_mut() {
            obj.insert("noDataAccess".to_owned(), Value::Bool(true));
        }
        let text = {
            let asking = self.send_message(&messages, &test_config, &callbacks, &cancel);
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
            // The first 80 characters of it
            sample: truncate_chars(&text, 80).to_owned(),
        })
    }
}
