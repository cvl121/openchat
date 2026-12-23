//! The stand-ins and small helpers the tests share: switches kept in memory, a stand-in for
//! starting a program that records what it was started with and answers from a script, and
//! the bench every test starts from.

use openchat_agents::{Child, CliAgents, Exit, Killer, Launch, SendError, Signal, SpawnFn, SwitchState, Switches};
use openchat_core::{CancellationToken, DataFolder, ReplyCallbacks};
use serde_json::{Value, json};
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::sync::{mpsc, oneshot};

// ------------------------------------------------------------- the switches

pub const OFF: SwitchState = SwitchState { enabled: false, data_access: false };
pub const ON: SwitchState = SwitchState { enabled: true, data_access: false };
pub const ON_WITH_DATA: SwitchState = SwitchState { enabled: true, data_access: true };

/// The switches, kept in memory the way the settings store keeps them.
#[derive(Default)]
pub struct MemorySwitches(Mutex<SwitchState>);

impl Switches for MemorySwitches {
    fn state(&self) -> SwitchState {
        *self.0.lock().unwrap()
    }

    fn set(&self, next: SwitchState) -> openchat_core::Result<SwitchState> {
        let stored = SwitchState { enabled: next.enabled, data_access: next.enabled && next.data_access };
        *self.0.lock().unwrap() = stored;
        Ok(stored)
    }
}

// ------------------------------------------------- the stand-in for a program

/// A stream that hands over exactly the pieces it is sent, one per read.
struct Pieces {
    incoming: mpsc::UnboundedReceiver<Vec<u8>>,
    left: Vec<u8>,
}

impl AsyncRead for Pieces {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        if self.left.is_empty() {
            match self.incoming.poll_recv(cx) {
                Poll::Ready(Some(piece)) => self.left = piece,
                Poll::Ready(None) => return Poll::Ready(Ok(())),
                Poll::Pending => return Poll::Pending,
            }
        }
        let n = buf.remaining().min(self.left.len());
        buf.put_slice(&self.left[..n]);
        self.left.drain(..n);
        Poll::Ready(Ok(()))
    }
}

/// Standard input that keeps what it is given and hands it over when it is closed.
struct Input {
    written: Vec<u8>,
    closed: Option<oneshot::Sender<Vec<u8>>>,
}

impl Input {
    fn close(&mut self) {
        if let Some(closed) = self.closed.take() {
            let _ = closed.send(std::mem::take(&mut self.written));
        }
    }
}

impl AsyncWrite for Input {
    fn poll_write(mut self: Pin<&mut Self>, _: &mut Context<'_>, bytes: &[u8]) -> Poll<io::Result<usize>> {
        self.written.extend_from_slice(bytes);
        Poll::Ready(Ok(bytes.len()))
    }

    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.close();
        Poll::Ready(Ok(()))
    }
}

impl Drop for Input {
    fn drop(&mut self) {
        self.close();
    }
}

struct Pipes {
    stdout: mpsc::UnboundedSender<Vec<u8>>,
    stderr: mpsc::UnboundedSender<Vec<u8>>,
    exit: oneshot::Sender<io::Result<Exit>>,
}

/// The stand-in for a started program.
pub struct FakeChild {
    signals: Mutex<Vec<Signal>>,
    /// Takes no notice of being told to stop.
    deaf: bool,
    /// Its streams and its exit, until it has ended.
    pipes: Mutex<Option<Pipes>>,
}

impl FakeChild {
    /// The signals it has been sent, in order.
    pub fn signals(&self) -> Vec<Signal> {
        self.signals.lock().unwrap().clone()
    }

    /// Whether it was told to stop and did.
    pub fn killed(&self) -> bool {
        !self.deaf && !self.signals().is_empty()
    }

    pub fn write_stdout(&self, bytes: impl Into<Vec<u8>>) {
        let bytes = bytes.into();
        if let (Some(pipes), false) = (self.pipes.lock().unwrap().as_ref(), bytes.is_empty()) {
            let _ = pipes.stdout.send(bytes);
        }
    }

    fn write_stderr(&self, bytes: impl Into<Vec<u8>>) {
        let bytes = bytes.into();
        if let (Some(pipes), false) = (self.pipes.lock().unwrap().as_ref(), bytes.is_empty()) {
            let _ = pipes.stderr.send(bytes);
        }
    }

    /// Both streams end and the program is gone.
    fn end(&self, exit: Exit) {
        if let Some(pipes) = self.pipes.lock().unwrap().take() {
            let _ = pipes.exit.send(Ok(exit));
        }
    }
}

/// The name a real program's exit carries for the signal that ended it.
fn signal_name(signal: Signal) -> &'static str {
    match signal {
        Signal::Term => "SIGTERM",
        Signal::Kill => "SIGKILL",
    }
}

impl Killer for FakeChild {
    fn kill(&self, signal: Signal) {
        self.signals.lock().unwrap().push(signal);
        if !self.deaf {
            self.end(Exit { code: None, signal: Some(signal_name(signal).to_owned()) });
        }
    }
}

#[derive(Clone, Copy)]
enum End {
    Code(i32),
    /// Says what it has to say and then neither ends its streams nor exits.
    Hang,
}

/// What the stand-in program does once it has read the prompt.
#[derive(Clone)]
pub struct Script {
    stdout: Vec<Vec<u8>>,
    stderr: String,
    end: End,
}

impl Script {
    /// Writes this to standard output and exits with 0.
    pub fn says(stdout: impl Into<Vec<u8>>) -> Self {
        Self { stdout: vec![stdout.into()], stderr: String::new(), end: End::Code(0) }
    }

    /// Writes nothing and exits with 0.
    pub fn silent() -> Self {
        Self { stdout: Vec::new(), stderr: String::new(), end: End::Code(0) }
    }

    /// Writes these to standard output, one piece per read, and exits with 0.
    pub fn in_pieces(pieces: Vec<Vec<u8>>) -> Self {
        Self { stdout: pieces, stderr: String::new(), end: End::Code(0) }
    }

    /// Also writes this to standard error.
    pub fn complains(mut self, stderr: &str) -> Self {
        self.stderr = stderr.to_owned();
        self
    }

    /// Exits with this code instead.
    pub fn exits(mut self, code: i32) -> Self {
        self.end = End::Code(code);
        self
    }

    /// Never exits by itself.
    pub fn hangs(mut self) -> Self {
        self.end = End::Hang;
        self
    }
}

/// One start of the stand-in program: what it was started with, and what it was given.
pub struct Call {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub cwd: Option<PathBuf>,
    pub env: Vec<(OsString, OsString)>,
    /// What was written to its standard input, once that has been closed.
    pub stdin: Mutex<Option<String>>,
    pub child: Arc<FakeChild>,
}

impl Call {
    /// The prompt it was given.
    pub fn stdin(&self) -> String {
        self.stdin.lock().unwrap().clone().expect("the prompt was written and standard input closed")
    }

    /// The argument that follows `flag`.
    pub fn arg_after(&self, flag: &str) -> &str {
        after(&self.args, flag)
    }

    /// Whether `flag` is one of its arguments.
    pub fn has(&self, flag: &str) -> bool {
        has(&self.args, flag)
    }
}

/// The argument that follows `flag` in `args`.
pub fn after<'a>(args: &'a [String], flag: &str) -> &'a str {
    let at = args.iter().position(|arg| arg == flag).unwrap_or_else(|| panic!("{flag} is not among {args:?}"));
    &args[at + 1]
}

/// Whether `flag` is one of `args`.
pub fn has(args: &[String], flag: &str) -> bool {
    args.iter().any(|arg| arg == flag)
}

/// A stand-in for starting a program: records what it was started with, and
/// answers with the script once the prompt has been written.
pub struct FakeSpawn {
    script: Mutex<Script>,
    /// Programs started from now on take no notice of being told to stop.
    pub deaf: AtomicBool,
    calls: Mutex<Vec<Arc<Call>>>,
}

impl FakeSpawn {
    fn new() -> Arc<Self> {
        Arc::new(Self { script: Mutex::new(Script::silent()), deaf: AtomicBool::new(false), calls: Mutex::default() })
    }

    /// What the next program started will do.
    pub fn script(&self, script: Script) {
        *self.script.lock().unwrap() = script;
    }

    /// Every start so far, in order.
    pub fn calls(&self) -> Vec<Arc<Call>> {
        self.calls.lock().unwrap().clone()
    }

    fn spawn_fn(self: &Arc<Self>) -> SpawnFn {
        let fake = self.clone();
        Arc::new(move |launch: Launch| {
            let (stdout, stdout_reader) = mpsc::unbounded_channel();
            let (stderr, stderr_reader) = mpsc::unbounded_channel();
            let (exit, exited) = oneshot::channel();
            let (closed, input) = oneshot::channel();
            let child = Arc::new(FakeChild {
                signals: Mutex::default(),
                deaf: fake.deaf.load(Ordering::SeqCst),
                pipes: Mutex::new(Some(Pipes { stdout, stderr, exit })),
            });
            let call = Arc::new(Call {
                program: launch.program,
                args: launch.args,
                cwd: launch.cwd,
                env: launch.env,
                stdin: Mutex::new(None),
                child: child.clone(),
            });
            fake.calls.lock().unwrap().push(call.clone());
            let script = fake.script.lock().unwrap().clone();
            let running = child.clone();
            tokio::spawn(async move {
                let Ok(input) = input.await else { return };
                *call.stdin.lock().unwrap() = Some(String::from_utf8(input).expect("the prompt is text"));
                for piece in script.stdout {
                    running.write_stdout(piece);
                }
                running.write_stderr(script.stderr);
                if let End::Code(code) = script.end {
                    running.end(Exit { code: Some(code), signal: None });
                }
            });
            Ok(Child {
                stdin: Box::new(Input { written: Vec::new(), closed: Some(closed) }),
                stdout: Box::new(Pieces { incoming: stdout_reader, left: Vec::new() }),
                stderr: Box::new(Pieces { incoming: stderr_reader, left: Vec::new() }),
                killer: child,
                exit: Box::pin(async move { exited.await.unwrap_or_else(|_| Ok(Exit::default())) }),
            })
        })
    }
}

/// Wait until the stand-in has been started `n` times, and return that start.
pub async fn started(fake: &FakeSpawn, n: usize) -> Arc<Call> {
    while fake.calls().len() < n {
        tokio::task::yield_now().await;
    }
    fake.calls()[n - 1].clone()
}

// ---------------------------------------------------- the "installed programs"

/// The file a program called `name` is in `dir`.
pub fn exe_in(dir: &Path, name: &str) -> PathBuf {
    dir.join(if cfg!(windows) { format!("{name}.exe") } else { name.to_owned() })
}

/// Linux refuses to start a file that anything has open for writing, and a
/// program that is being started holds, for a moment, every file its parent
/// has open. So with tests running side by side, one thing at a time: writing
/// a program's file, or starting a program.
static PROGRAMS: Mutex<()> = Mutex::new(());

pub fn alone() -> std::sync::MutexGuard<'static, ()> {
    PROGRAMS.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn install(dir: &Path, name: &str, contents: &str) {
    let _alone = alone();
    write_program(dir, name, contents);
}

/// Write a program's file and let it be run. For a test that is `alone()` already.
pub fn write_program(dir: &Path, name: &str, contents: &str) {
    let file = exe_in(dir, name);
    std::fs::write(&file, contents).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

// ------------------------------------------------------------------ the bench

/// What every test starts from: a data folder and a folder with the two
/// "installed programs" (empty files), the switches off, the stand-in spawn.
pub struct Bench {
    pub tmp: tempfile::TempDir,
    /// The folder the two programs are in, and the only one searched.
    pub bin: PathBuf,
    pub data: DataFolder,
    pub switches: Arc<MemorySwitches>,
    pub fake: Arc<FakeSpawn>,
    pub agents: Arc<CliAgents>,
}

pub fn bench() -> Bench {
    let tmp = tempfile::tempdir().unwrap();
    let bin = tmp.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    install(&bin, "claude", "");
    install(&bin, "codex", "");
    let data = DataFolder::new(tmp.path().join("data"));
    // What the settings store makes when it starts
    std::fs::create_dir_all(data.root().join("user")).unwrap();
    std::fs::create_dir_all(data.uploads_dir()).unwrap();
    let switches = Arc::new(MemorySwitches::default());
    let fake = FakeSpawn::new();
    let agents = Arc::new(CliAgents::new(data.clone(), switches.clone()).with_spawn(fake.spawn_fn()).with_search_dirs(vec![bin.clone()]));
    Bench { tmp, bin, data, switches, fake, agents }
}

impl Bench {
    /// The same, with the agents switched on.
    pub fn on() -> Self {
        let bench = bench();
        bench.switch(true, false);
        bench
    }

    pub fn switch(&self, enabled: bool, data_access: bool) {
        self.switches.set(SwitchState { enabled, data_access }).unwrap();
    }

    /// The file of the installed program called `name`.
    pub fn exe(&self, name: &str) -> PathBuf {
        exe_in(&self.bin, name)
    }

    /// The folder a program is started in.
    pub fn workspace(&self) -> PathBuf {
        self.data.root().join("agent-workspace")
    }

    /// The same agents, looking for the programs elsewhere.
    pub fn searching(&self, dirs: Vec<PathBuf>) -> CliAgents {
        CliAgents::new(self.data.clone(), self.switches.clone()).with_spawn(self.fake.spawn_fn()).with_search_dirs(dirs)
    }

    /// The same agents, starting the files in `bin` for real and not the stand-in.
    pub fn starting_for_real(&self) -> CliAgents {
        CliAgents::new(self.data.clone(), self.switches.clone()).with_search_dirs(vec![self.bin.clone()])
    }

    /// A one-shot request: nobody is watching.
    pub async fn ask(&self, messages: Value, config: Value) -> Result<String, SendError> {
        self.send(messages, config, &ReplyCallbacks::default()).await
    }

    pub async fn send(&self, messages: Value, config: Value, callbacks: &ReplyCallbacks) -> Result<String, SendError> {
        self.agents.send_message(messages.as_array().unwrap(), &config, callbacks, &CancellationToken::new()).await
    }
}

// ------------------------------------------------------- requests and replies

/// The shortest conversation: one message from the user.
pub fn hi() -> Value {
    json!([{ "role": "user", "content": "hi" }])
}

/// A JSON list of messages as the slice the crate takes.
pub fn messages(value: Value) -> Vec<Value> {
    value.as_array().unwrap().clone()
}

pub type Heard = Arc<Mutex<Vec<String>>>;

/// Callbacks of a streamed request that keep the pieces of the reply.
pub fn watching() -> (ReplyCallbacks, Heard) {
    let chunks = Heard::default();
    let heard = chunks.clone();
    let callbacks =
        ReplyCallbacks { on_chunk: Some(Arc::new(move |chunk: &str| heard.lock().unwrap().push(chunk.to_owned()))), ..Default::default() };
    (callbacks, chunks)
}

/// A callback that keeps the last usage it is given.
pub fn usage_seen(callbacks: &mut ReplyCallbacks) -> Arc<Mutex<Option<Value>>> {
    let usage = Arc::new(Mutex::new(None));
    let seen = usage.clone();
    callbacks.on_usage = Some(Arc::new(move |u: &Value| *seen.lock().unwrap() = Some(u.clone())));
    usage
}

/// One line of a program's output stream.
pub fn line(value: Value) -> String {
    format!("{value}\n")
}

/// A line of Claude Code's stream that carries a piece of text.
pub fn text_delta(text: &str) -> String {
    line(json!({ "type": "stream_event", "event": { "type": "content_block_delta", "delta": { "type": "text_delta", "text": text } } }))
}

/// Claude Code's whole stream for a reply of `text`, delivered six characters at a time.
pub fn claude_stream(text: &str) -> String {
    let usage = json!({ "input_tokens": 2, "cache_creation_input_tokens": 600, "cache_read_input_tokens": 10, "output_tokens": 4 });
    let chars: Vec<char> = text.chars().collect();
    let mut stream = line(json!({ "type": "system", "subtype": "init", "tools": [] }));
    for piece in chars.chunks(6) {
        stream.push_str(&text_delta(&piece.iter().collect::<String>()));
    }
    stream.push_str(&line(json!({ "type": "assistant", "message": { "content": [{ "type": "text", "text": text }] } })));
    stream.push_str(&line(
        json!({ "type": "result", "subtype": "success", "is_error": false, "result": text, "stop_reason": "end_turn", "usage": usage }),
    ));
    stream
}

/// The message of a request that failed (and was not stopped).
pub fn failed(result: Result<String, SendError>) -> String {
    match result {
        Err(SendError::Failed(message)) => message,
        other => panic!("expected a failure, got {other:?}"),
    }
}

pub fn strings(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_owned()).collect()
}
