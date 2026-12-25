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
#[cfg(unix)]
use openchat_core::sync::lock;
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

#[cfg(windows)]
mod win_job {
    use core::ffi::c_void;
    use std::mem::size_of;
    use std::ptr::null;

    type Handle = *mut c_void;

    const JOB_OBJECT_EXTENDED_LIMIT_CLASS: i32 = 9;
    const JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE: u32 = 0x0000_2000;

    #[repr(C)]
    #[derive(Default)]
    struct BasicLimitInfo {
        per_process_user_time_limit: i64,
        per_job_user_time_limit: i64,
        limit_flags: u32,
        minimum_working_set_size: usize,
        maximum_working_set_size: usize,
        active_process_limit: u32,
        affinity: usize,
        priority_class: u32,
        scheduling_class: u32,
    }

    #[repr(C)]
    #[derive(Default)]
    struct IoCounters {
        read_operation_count: u64,
        write_operation_count: u64,
        other_operation_count: u64,
        read_transfer_count: u64,
        write_transfer_count: u64,
        other_transfer_count: u64,
    }

    #[repr(C)]
    #[derive(Default)]
    struct ExtendedLimitInfo {
        basic: BasicLimitInfo,
        io_info: IoCounters,
        process_memory_limit: usize,
        job_memory_limit: usize,
        peak_process_memory_used: usize,
        peak_job_memory_used: usize,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateJobObjectW(attributes: *const c_void, name: *const u16) -> Handle;
        fn SetInformationJobObject(job: Handle, class: i32, info: *const c_void, len: u32) -> i32;
        fn AssignProcessToJobObject(job: Handle, process: Handle) -> i32;
        fn TerminateJobObject(job: Handle, exit_code: u32) -> i32;
        fn CloseHandle(object: Handle) -> i32;
    }

    pub(super) struct JobObject(isize);

    impl JobObject {
        pub(super) fn attach(process: Option<Handle>) -> Option<Self> {
            let process = process.filter(|p| !p.is_null())?;
            // SAFETY: Creates an unnamed Win32 Job Object configured with
            // `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` and assigns `process` to it.
            unsafe {
                let job = CreateJobObjectW(null(), null());
                if job.is_null() {
                    return None;
                }
                let info = ExtendedLimitInfo {
                    basic: BasicLimitInfo { limit_flags: JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, ..BasicLimitInfo::default() },
                    ..ExtendedLimitInfo::default()
                };
                let ok_limit = SetInformationJobObject(
                    job,
                    JOB_OBJECT_EXTENDED_LIMIT_CLASS,
                    (&raw const info).cast::<c_void>(),
                    size_of::<ExtendedLimitInfo>() as u32,
                );
                if ok_limit == 0 || AssignProcessToJobObject(job, process) == 0 {
                    let _ = CloseHandle(job);
                    return None;
                }
                Some(Self(job as isize))
            }
        }

        pub(super) fn terminate(&self) {
            // SAFETY: `self.0` is a valid Job Object handle owned until `Drop`.
            unsafe {
                let _ = TerminateJobObject(self.0 as Handle, 1);
            }
        }
    }

    impl Drop for JobObject {
        fn drop(&mut self) {
            // SAFETY: `self.0` was created by `CreateJobObjectW` and is closed once here.
            unsafe {
                let _ = CloseHandle(self.0 as Handle);
            }
        }
    }
}

#[cfg(unix)]
fn signal_group(pgid: &std::sync::Mutex<Option<libc::pid_t>>, signal: Signal) {
    if let Some(pid) = *lock(pgid) {
        let number = match signal {
            Signal::Term => libc::SIGTERM,
            Signal::Kill => libc::SIGKILL,
        };
        // SAFETY: `pid > 0` is the process-group leader created via
        // `process_group(0)` and cleared under the same mutex as soon as
        // `child.wait()` reaps it. Negative `-pid` signals the whole group.
        unsafe {
            libc::kill(-pid, number);
        }
    }
}

/// The [`Killer`] of a real program: signals the child's process group / job synchronously
/// (so `kill_all()` on app exit takes effect immediately without waiting for an async wakeup)
/// and notifies the reaper task.
struct ProcessKiller {
    tx: mpsc::UnboundedSender<Signal>,
    #[cfg(unix)]
    pgid: Arc<std::sync::Mutex<Option<libc::pid_t>>>,
    #[cfg(windows)]
    job: Option<Arc<win_job::JobObject>>,
}

impl Killer for ProcessKiller {
    fn kill(&self, signal: Signal) {
        #[cfg(unix)]
        signal_group(&self.pgid, signal);
        #[cfg(windows)]
        if let Some(job) = &self.job {
            job.terminate();
        }
        // Nobody listening: the program has ended
        let _ = self.tx.send(signal);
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

/// Start the program for real: directly (never through a shell, which would
/// re-read the arguments), with pipes for its three streams, its own process
/// group / job object so descendants terminate with it, and no window of its
/// own on Windows. Needs a tokio runtime.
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
    #[cfg(unix)]
    command.process_group(0);
    // CREATE_NO_WINDOW: a console program started by a windowed app would otherwise open a console
    #[cfg(windows)]
    command.creation_flags(0x0800_0000);

    let mut child = command.spawn()?;
    #[cfg(unix)]
    let pgid = Arc::new(std::sync::Mutex::new(child.id().and_then(|id| libc::pid_t::try_from(id).ok()).filter(|&id| id > 0)));
    #[cfg(windows)]
    let job = win_job::JobObject::attach(child.raw_handle()).map(Arc::new);

    let pipe = || io::Error::other("the program was started without its pipes");
    let stdin = child.stdin.take().ok_or_else(pipe)?;
    let stdout = child.stdout.take().ok_or_else(pipe)?;
    let stderr = child.stderr.take().ok_or_else(pipe)?;

    let (kill_tx, mut kill_rx) = mpsc::unbounded_channel::<Signal>();
    let (exit_tx, exit_rx) = oneshot::channel::<io::Result<Exit>>();
    #[cfg(unix)]
    let pgid_for_task = pgid.clone();
    #[cfg(windows)]
    let job_for_task = job.clone();

    tokio::spawn(async move {
        loop {
            tokio::select! {
                status = child.wait() => {
                    #[cfg(unix)]
                    {
                        *lock(&pgid_for_task) = None;
                    }
                    let _ = exit_tx.send(status.map(exit_of));
                    return;
                }
                signal = kill_rx.recv() => match signal {
                    Some(_signal) => {
                        #[cfg(windows)]
                        if job_for_task.is_none() {
                            let _ = child.start_kill();
                        }
                        #[cfg(not(any(unix, windows)))]
                        {
                            let _ = child.start_kill();
                        }
                    }
                    None => {
                        // Everyone who could have stopped it or read its answer is gone
                        #[cfg(unix)]
                        signal_group(&pgid_for_task, Signal::Kill);
                        #[cfg(windows)]
                        if let Some(job) = &job_for_task {
                            job.terminate();
                        } else {
                            let _ = child.start_kill();
                        }
                        #[cfg(not(any(unix, windows)))]
                        {
                            let _ = child.start_kill();
                        }
                        let status = child.wait().await;
                        #[cfg(unix)]
                        {
                            *lock(&pgid_for_task) = None;
                        }
                        let _ = exit_tx.send(status.map(exit_of));
                        return;
                    }
                },
            }
        }
    });

    let killer = ProcessKiller {
        tx: kill_tx,
        #[cfg(unix)]
        pgid,
        #[cfg(windows)]
        job,
    };

    Ok(Child {
        stdin: Box::new(stdin),
        stdout: Box::new(stdout),
        stderr: Box::new(stderr),
        killer: Arc::new(killer),
        exit: Box::pin(async move { exit_rx.await.unwrap_or_else(|_| Err(io::Error::other("the program was abandoned"))) }),
    })
}
