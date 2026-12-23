//! Starting a program, as the rest of this crate sees it: something that is
//! given a path, arguments, a folder and an environment, and hands back the
//! program's three streams, a way to stop it, and its exit. The app uses
//! `start_program` (the real thing); tests hand in a stand-in, so that no
//! test needs Claude Code or Codex CLI to be installed.
//!
//! This is the one place in the crate where a process is made, and it has no shell in it: a
//! [`Launch`] is a full path and a list of arguments, each handed to the program as it is. A
//! shell would read the arguments again (quotes, `$`, `;`), and a part of one could become a
//! command. For the same reason the program is found by its full path (`discovery`), never
//! looked up by name when it is started.

use openchat_core::http::BoxFuture;
use std::ffi::OsString;
use std::io;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::{mpsc, oneshot};

/// What a program is started with. There is no shell in it and no way to ask
/// for one: the arguments are handed over one by one, as they are.
#[derive(Debug, Clone)]
pub struct Launch {
    /// The program's full path.
    pub program: PathBuf,
    /// Its arguments, one item each, in order.
    pub args: Vec<String>,
    /// The folder it is started in; `None` is the app's own.
    pub cwd: Option<PathBuf>,
    /// Its whole environment (not additions to the app's).
    pub env: Vec<(OsString, OsString)>,
}

/// How a program is told to stop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Signal {
    /// Asked to end (SIGTERM).
    Term,
    /// Ended the hard way (SIGKILL).
    Kill,
}

/// How a program ended: its exit code, or the name of the signal that ended it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Exit {
    /// The exit code, where the program ended by itself.
    pub code: Option<i32>,
    /// The name of the signal that ended it ("SIGTERM"), where one did.
    pub signal: Option<String>,
}

/// Stops a running program. Harmless once the program has ended.
pub trait Killer: Send + Sync {
    /// Tell the program to stop, the way `signal` says. Returns at once.
    fn kill(&self, signal: Signal);
}

/// A started program.
pub struct Child {
    /// Its standard input. Shutting it down, or dropping it, closes it.
    pub stdin: Box<dyn AsyncWrite + Send + Unpin>,
    /// Its standard output.
    pub stdout: Box<dyn AsyncRead + Send + Unpin>,
    /// Its standard error.
    pub stderr: Box<dyn AsyncRead + Send + Unpin>,
    /// The way to stop it.
    pub killer: Arc<dyn Killer>,
    /// Resolves when the program has ended. An error is the program failing
    /// as a process (the system could not wait for it), not a bad exit code.
    pub exit: BoxFuture<'static, io::Result<Exit>>,
}

/// Starts a program. `CliAgents` holds one: `start_program` in the app, a stand-in in tests
/// (`CliAgents::with_spawn`).
pub type SpawnFn = Arc<dyn Fn(Launch) -> io::Result<Child> + Send + Sync>;

/// The [`Killer`] of a real program: sends the signal to the task that owns the process.
struct ProcessKiller(mpsc::UnboundedSender<Signal>);

impl Killer for ProcessKiller {
    fn kill(&self, signal: Signal) {
        // Nobody listening: the program has ended
        let _ = self.0.send(signal);
    }
}

/// The name of a signal ("SIGTERM"), or its number as text for one that is not in the list.
#[cfg(unix)]
fn signal_name(number: i32) -> String {
    let known = [
        (libc::SIGHUP, "SIGHUP"),
        (libc::SIGINT, "SIGINT"),
        (libc::SIGQUIT, "SIGQUIT"),
        (libc::SIGILL, "SIGILL"),
        (libc::SIGABRT, "SIGABRT"),
        (libc::SIGBUS, "SIGBUS"),
        (libc::SIGFPE, "SIGFPE"),
        (libc::SIGKILL, "SIGKILL"),
        (libc::SIGSEGV, "SIGSEGV"),
        (libc::SIGPIPE, "SIGPIPE"),
        (libc::SIGALRM, "SIGALRM"),
        (libc::SIGTERM, "SIGTERM"),
    ];
    known.iter().find(|(n, _)| *n == number).map_or_else(|| number.to_string(), |(_, name)| (*name).to_owned())
}

/// A process's exit status as this crate reports it.
fn exit_of(status: std::process::ExitStatus) -> Exit {
    #[cfg(unix)]
    let signal = std::os::unix::process::ExitStatusExt::signal(&status).map(signal_name);
    #[cfg(not(unix))]
    let signal = None;
    Exit { code: status.code(), signal }
}

/// Deliver a signal to a program that has not been waited for yet.
/// `Child::id` is `None` from the moment the program has been reaped, so the
/// process id is never one the system may have given to something else.
fn deliver(child: &mut tokio::process::Child, signal: Signal) {
    #[cfg(unix)]
    if let Some(pid) = child.id() {
        let number = match signal {
            Signal::Term => libc::SIGTERM,
            Signal::Kill => libc::SIGKILL,
        };
        // SAFETY: kill(2) takes two integers and touches no memory. The pid
        // is this process's own child, not yet reaped (see above).
        unsafe {
            libc::kill(pid as libc::pid_t, number);
        }
    }
    // Windows has no request to end: both mean TerminateProcess
    #[cfg(not(unix))]
    {
        let _ = signal;
        let _ = child.start_kill();
    }
}

/// Start the program for real: directly (never through a shell, which would
/// re-read the arguments), with pipes for its three streams and no window of
/// its own on Windows. Needs a tokio runtime.
///
/// The program is owned by a task of its own, so that it can outlive the
/// request that started it for as long as it takes to end (a stopped request
/// is over at once; the program is given a moment). When nothing holds the
/// `Child` or its `killer` any more, or the runtime shuts down, it is ended
/// the hard way: it is never left running with nobody to read its answer.
pub(crate) fn start_program(launch: Launch) -> io::Result<Child> {
    let mut command = tokio::process::Command::new(&launch.program);
    command
        .args(&launch.args)
        .env_clear()
        .envs(launch.env)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if let Some(cwd) = &launch.cwd {
        command.current_dir(cwd);
    }
    // CREATE_NO_WINDOW: a console program started by a windowed app would otherwise open a console
    #[cfg(windows)]
    command.creation_flags(0x0800_0000);

    let mut child = command.spawn()?;
    let pipe = || io::Error::other("the program was started without its pipes");
    let stdin = child.stdin.take().ok_or_else(pipe)?;
    let stdout = child.stdout.take().ok_or_else(pipe)?;
    let stderr = child.stderr.take().ok_or_else(pipe)?;

    let (kill_tx, mut kill_rx) = mpsc::unbounded_channel::<Signal>();
    let (exit_tx, exit_rx) = oneshot::channel::<io::Result<Exit>>();
    tokio::spawn(async move {
        loop {
            tokio::select! {
                status = child.wait() => {
                    let _ = exit_tx.send(status.map(exit_of));
                    return;
                }
                signal = kill_rx.recv() => match signal {
                    Some(signal) => deliver(&mut child, signal),
                    None => {
                        // Everyone who could have stopped it or read its answer is gone
                        let _ = child.start_kill();
                        let _ = exit_tx.send(child.wait().await.map(exit_of));
                        return;
                    }
                },
            }
        }
    });

    Ok(Child {
        stdin: Box::new(stdin),
        stdout: Box::new(stdout),
        stderr: Box::new(stderr),
        killer: Arc::new(ProcessKiller(kill_tx)),
        exit: Box::pin(async move { exit_rx.await.unwrap_or_else(|_| Err(io::Error::other("the program was abandoned"))) }),
    })
}
