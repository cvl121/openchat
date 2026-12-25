//! One reply: [`CliAgents::send_message`], from the page's request to the text of the answer.
//!
//! The steps, in the order they are taken (each is a function below):
//!
//! 1. `resolve`: which program is asked, whether it may be started at all, where it is, and
//!    which model. Everything that can refuse a request is here, before anything is started.
//! 2. `prepare`: the folder the program is started in, what it may read, its options, its
//!    prompt and its environment.
//! 3. The program is started (`program`) and put on the list of running ones (`running`).
//! 4. `exchange`: the prompt is written to its standard input while its answer is read, until
//!    it has ended, the caller stops the request, or a one-shot request has waited too long.
//! 5. `conclude`: the reply, or why there is none.

use crate::cli_agents::CliAgents;
use crate::data_access::{data_access_note, readable_dirs};
use crate::error::{SendError, failure};
use crate::events::LineReader;
use crate::invocation::{InvocationOptions, SAFE_MODEL, invocation_for};
use crate::program::{Child, Exit, Launch};
use crate::reply::{Reply, StderrTail};
use crate::running::{LiveEntry, end_in_background};
use crate::switches::SwitchState;
use crate::text::value_as_text;
use openchat_core::js_compat::js_trim;
use openchat_core::shared::{CliAgent, cli_agent};
use openchat_core::{CancellationToken, ReplyCallbacks, t};
use serde_json::Value;
use std::path::PathBuf;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::time::Instant;

/// A one-shot request (a title, a summary) that produces nothing for this long is given up.
pub const QUIET_TIMEOUT: Duration = Duration::from_millis(180_000);
/// Hard wall-clock cap on a one-shot request even if it keeps writing activity lines.
const ONE_SHOT_MAX_DURATION: Duration = Duration::from_secs(300);
/// Maximum time spent draining pipes after the child process itself has already exited, so an
/// inherited grandchild descriptor can never hang `exchange` indefinitely.
const POST_EXIT_DRAIN_TIMEOUT: Duration = Duration::from_millis(250);

/// A request that may go ahead: what `resolve` found out about it.
struct Resolved<'a> {
    /// The program's id in the agent table.
    id: &'a str,
    /// Its row there.
    agent: &'static CliAgent,
    /// Where the program is on this computer.
    program: PathBuf,
    /// The model to ask for, or empty for whatever the program is set to. It has matched
    /// `SAFE_MODEL`.
    model: &'a str,
    /// The switches, as they were when the request began.
    switches: SwitchState,
    /// Whether this request explicitly opted out of data access (background one-shots, connection test).
    no_data_access: bool,
}

/// What `prepare` made: how the program is started, and what `exchange` and `Reply` need.
struct Prepared {
    launch: Launch,
    /// What is written to the program's standard input.
    prompt: String,
    /// The reader for the program's output lines.
    read_line: LineReader,
}

/// How a program ended, with what it left behind on standard error.
struct Ended {
    exit: Exit,
    stderr: StderrTail,
}

impl CliAgents {
    /// Ask a command-line agent for a reply. Same contract as
    /// `openchat_llm::Llm::send_message`: text arrives through `callbacks.on_chunk` as it
    /// is produced and the whole reply is the returned value; `cancel` stops
    /// the program. A stopped request is over at once, whenever the program
    /// itself gets round to exiting.
    ///
    /// `config` is the provider configuration the page sends; only `provider`
    /// (which program, by its id in the table) and `model` are read. Nothing
    /// else in it, an API key least of all, reaches the program.
    ///
    /// The module's documentation lists the steps. A request is refused before anything is
    /// started when the agents are switched off, the program is not found, or the model name
    /// could be read as an option.
    pub async fn send_message(
        &self,
        messages: &[Value],
        config: &Value,
        callbacks: &ReplyCallbacks,
        cancel: &CancellationToken,
    ) -> Result<String, SendError> {
        let request = self.resolve(config, cancel)?;
        let agent = request.agent;
        let Prepared { launch, prompt, read_line } = self.prepare(&request, messages)?;

        let child = (self.spawn)(launch).map_err(|err| failure(agent, &err.to_string()))?;
        let entry = self.running.add(child.killer.clone());

        let mut reply = Reply::new(read_line, callbacks, cancel);
        let ended = exchange(agent, child, entry, prompt, &mut reply, cancel).await?;
        conclude(agent, ended, reply)
    }

    /// Step 1: which program is asked, and whether this request may start it. The order of the
    /// checks is the order of what the caller is told: not an agent, switched off, not found,
    /// stopped before it began, then a model name that is not one.
    fn resolve<'a>(&self, config: &'a Value, cancel: &CancellationToken) -> Result<Resolved<'a>, SendError> {
        let provider = config.get("provider");
        let Some((id, agent)) = provider.and_then(Value::as_str).and_then(|id| Some((id, cli_agent(id)?))) else {
            return Err(SendError::Failed(format!("Not a command-line agent: {}", value_as_text(provider))));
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

        // The model name becomes an argument: it must not be one a program reads as an option
        let model = config.get("model").and_then(Value::as_str).map(js_trim).unwrap_or_default();
        if !model.is_empty() && !SAFE_MODEL.is_match(model) {
            return Err(failure(agent, &format!("invalid model name: {model}")));
        }
        let no_data_access = config.get("noDataAccess") == Some(&Value::Bool(true));
        Ok(Resolved { id, agent, program, model, switches, no_data_access })
    }

    /// The folder a program is started in: empty, and the app's own.
    fn workspace_dir(&self) -> std::io::Result<PathBuf> {
        let dir = self.data.agent_workspace_dir();
        std::fs::create_dir_all(&dir)?;
        Ok(dir)
    }

    /// Step 2: everything the program is started with. This is where the data-access switch is
    /// applied: off, the list of folders is empty and so is the note about them; on, both name
    /// the folders of `readable_dirs` that exist. What each program is then given of them is
    /// `invocation_for`'s to decide (`data_access` describes it).
    fn prepare(&self, request: &Resolved, messages: &[Value]) -> Result<Prepared, SendError> {
        let (id, model, program) = (request.id, request.model, &request.program);
        let cwd = self.workspace_dir().map_err(|err| SendError::Failed(err.to_string()))?;
        let dirs = if request.switches.data_access && !request.no_data_access { readable_dirs(&self.data) } else { Vec::new() };
        let read_dirs: Vec<String> = dirs.iter().map(|d| d.path.clone()).collect();
        let invocation = invocation_for(
            id,
            &InvocationOptions { messages, model, read_dirs: &read_dirs, read_note: &data_access_note(&dirs), cwd: &cwd.to_string_lossy() },
        );
        // Every id of the agent table has a program here (a test holds that)
        let Some(invocation) = invocation else {
            return Err(SendError::Failed(format!("Not a command-line agent: {id}")));
        };

        let launch = Launch { program: program.clone(), args: invocation.args, cwd: Some(cwd), env: self.child_env(program) };
        Ok(Prepared { launch, prompt: invocation.prompt, read_line: invocation.read_line })
    }
}

/// Step 4: write the prompt and read the answer, until the program has ended. Text reaches the
/// caller through `reply` as it arrives.
///
/// The request ends early, with the program handed to `end_in_background`, when the caller
/// stops it (checked first in every round, and again after every event of a line: a callback
/// may be what stopped it) and when a one-shot request has produced nothing for
/// [`QUIET_TIMEOUT`].
async fn exchange(
    agent: &CliAgent,
    mut child: Child,
    entry: LiveEntry,
    prompt: String,
    reply: &mut Reply<'_>,
    cancel: &CancellationToken,
) -> Result<Ended, SendError> {
    // Nobody is watching a one-shot request: do not wait on a stuck program for ever
    let one_shot = reply.is_one_shot();
    let quiet = tokio::time::sleep(QUIET_TIMEOUT);
    let hard_cap = tokio::time::sleep(ONE_SHOT_MAX_DURATION);
    let post_exit_drain = tokio::time::sleep(Duration::from_secs(3600));
    tokio::pin!(quiet);
    tokio::pin!(hard_cap);
    tokio::pin!(post_exit_drain);
    let mut drain_armed = false;

    // The prompt is written while the answer is read: a program that
    // speaks before it has read everything must not leave both sides
    // waiting. It may also exit before it has read everything (not signed
    // in, bad option), which is not an error of its own.
    let mut stdin = std::mem::replace(&mut child.stdin, Box::new(tokio::io::sink()));
    let writing = async move {
        let _ = stdin.write_all(prompt.as_bytes()).await;
        let _ = stdin.shutdown().await;
    };
    tokio::pin!(writing);
    let mut written = false;

    let mut stderr = StderrTail::default();
    let mut out_chunk = vec![0u8; 16 * 1024];
    let mut err_chunk = vec![0u8; 4 * 1024];
    let mut out_open = true;
    let mut err_open = true;
    let mut exit: Option<Exit> = None;

    // The program is done when it has exited and both streams have ended
    while out_open || err_open || exit.is_none() {
        if exit.is_some() && (out_open || err_open) && !drain_armed {
            drain_armed = true;
            post_exit_drain.as_mut().reset(Instant::now() + POST_EXIT_DRAIN_TIMEOUT);
        }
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
            _ = &mut hard_cap, if one_shot => {
                end_in_background(child, entry);
                return Err(failure(agent, &t!("errors.agentTimeout")));
            }
            _ = &mut writing, if !written => written = true,
            read = child.stdout.read(&mut out_chunk), if out_open => match read {
                Ok(n) if n > 0 => {
                    quiet.as_mut().reset(Instant::now() + QUIET_TIMEOUT);
                    if !reply.take_output(&out_chunk[..n]) {
                        end_in_background(child, entry);
                        return Err(SendError::Stopped);
                    }
                }
                _ => out_open = false,
            },
            read = child.stderr.read(&mut err_chunk), if err_open => match read {
                Ok(n) if n > 0 => stderr.push(&err_chunk[..n]),
                _ => err_open = false,
            },
            ended = &mut child.exit, if exit.is_none() => match ended {
                Ok(ended) => exit = Some(ended),
                Err(err) => return Err(failure(agent, &err.to_string())),
            },
            _ = &mut post_exit_drain, if drain_armed => {
                out_open = false;
                err_open = false;
            }
        }
    }
    drop(entry);
    Ok(Ended { exit: exit.unwrap_or_default(), stderr })
}

/// Step 5: the reply, or why there is none. An error the program reported comes first, then a
/// bad exit (explained by the end of standard error, or failing that by the exit itself), then
/// a program that ended well and said nothing.
fn conclude(agent: &CliAgent, ended: Ended, mut reply: Reply<'_>) -> Result<String, SendError> {
    let Ended { exit, stderr } = ended;
    if !reply.take_rest() {
        return Err(SendError::Stopped);
    }
    let stderr = stderr.text();
    if let Some(reported) = &reply.reported {
        if reported.starts_with("Claude Code stopped:") && !stderr.is_empty() {
            return Err(failure(agent, &format!("{reported}\n{stderr}")));
        }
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
