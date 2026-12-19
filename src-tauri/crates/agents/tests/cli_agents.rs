// Command-line agents: how a conversation becomes a prompt, what each program
// is started with, how its output is read, and the switches that guard it.
// The port of tests/cliAgents.test.js, test for test and in its order; what
// was added for the Rust side is at the end.
// No real program is started (but for the tests marked as doing so, which
// start a shell script of their own): the function that starts a program is
// replaced, and the "installed program" is an empty file in a folder of the
// test's own.

use openchat_agents::*;
use openchat_core::shared::{cli_agents, providers};
use openchat_core::{ASSISTANT_NAME, CancellationToken, DataFolder, ReplyCallbacks, t};
use serde_json::{Value, json};
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::sync::{mpsc, oneshot};

// ------------------------------------------------------------ the stand-ins

/// The switches, kept in memory the way the settings store keeps them.
#[derive(Default)]
struct MemorySwitches(Mutex<SwitchState>);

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
struct FakeChild {
    signals: Mutex<Vec<Signal>>,
    /// Takes no notice of being told to stop.
    deaf: bool,
    /// Its streams and its exit, until it has ended.
    pipes: Mutex<Option<Pipes>>,
}

impl FakeChild {
    fn signals(&self) -> Vec<Signal> {
        self.signals.lock().unwrap().clone()
    }

    fn killed(&self) -> bool {
        !self.deaf && !self.signals().is_empty()
    }

    fn write_stdout(&self, bytes: impl Into<Vec<u8>>) {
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

impl Killer for FakeChild {
    fn kill(&self, signal: Signal) {
        self.signals.lock().unwrap().push(signal);
        if !self.deaf {
            self.end(Exit { code: None, signal: Some(signal.name().to_owned()) });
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
struct Script {
    stdout: Vec<Vec<u8>>,
    stderr: String,
    end: End,
}

impl Script {
    fn says(stdout: impl Into<Vec<u8>>) -> Self {
        Self { stdout: vec![stdout.into()], stderr: String::new(), end: End::Code(0) }
    }

    fn silent() -> Self {
        Self { stdout: Vec::new(), stderr: String::new(), end: End::Code(0) }
    }

    fn in_pieces(pieces: Vec<Vec<u8>>) -> Self {
        Self { stdout: pieces, stderr: String::new(), end: End::Code(0) }
    }

    fn complains(mut self, stderr: &str) -> Self {
        self.stderr = stderr.to_owned();
        self
    }

    fn exits(mut self, code: i32) -> Self {
        self.end = End::Code(code);
        self
    }

    fn hangs(mut self) -> Self {
        self.end = End::Hang;
        self
    }
}

/// One start of the stand-in program: what it was started with, and what it was given.
struct Call {
    program: PathBuf,
    args: Vec<String>,
    cwd: Option<PathBuf>,
    env: Vec<(OsString, OsString)>,
    stdin: Mutex<Option<String>>,
    child: Arc<FakeChild>,
}

impl Call {
    fn stdin(&self) -> String {
        self.stdin.lock().unwrap().clone().expect("the prompt was written and standard input closed")
    }

    fn arg_after(&self, flag: &str) -> &str {
        let at = self.args.iter().position(|arg| arg == flag).unwrap_or_else(|| panic!("{flag} is not among {:?}", self.args));
        &self.args[at + 1]
    }

    fn has(&self, flag: &str) -> bool {
        self.args.iter().any(|arg| arg == flag)
    }
}

/// A stand-in for starting a program: records what it was started with, and
/// answers with the script once the prompt has been written.
struct FakeSpawn {
    script: Mutex<Script>,
    deaf: AtomicBool,
    calls: Mutex<Vec<Arc<Call>>>,
}

impl FakeSpawn {
    fn new() -> Arc<Self> {
        Arc::new(Self { script: Mutex::new(Script::silent()), deaf: AtomicBool::new(false), calls: Mutex::default() })
    }

    /// What the next program started will do.
    fn script(&self, script: Script) {
        *self.script.lock().unwrap() = script;
    }

    fn calls(&self) -> Vec<Arc<Call>> {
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
                    running.end(Exit::code(code));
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

/// What every test starts from: a data folder and a folder with the two
/// "installed programs" (empty files), the switches off, the stand-in spawn.
struct Bench {
    tmp: tempfile::TempDir,
    bin: PathBuf,
    data: DataFolder,
    switches: Arc<MemorySwitches>,
    fake: Arc<FakeSpawn>,
    agents: Arc<CliAgents>,
}

fn exe_in(dir: &Path, name: &str) -> PathBuf {
    dir.join(if cfg!(windows) { format!("{name}.exe") } else { name.to_owned() })
}

/// Linux refuses to start a file that anything has open for writing, and a
/// program that is being started holds, for a moment, every file its parent
/// has open. So with tests running side by side, one thing at a time: writing
/// a program's file, or starting a program.
static PROGRAMS: Mutex<()> = Mutex::new(());

fn alone() -> std::sync::MutexGuard<'static, ()> {
    PROGRAMS.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn install(dir: &Path, name: &str, contents: &str) {
    let _alone = alone();
    write_program(dir, name, contents);
}

/// `install`, for a test that is `alone()` already.
fn write_program(dir: &Path, name: &str, contents: &str) {
    let file = exe_in(dir, name);
    std::fs::write(&file, contents).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

fn bench() -> Bench {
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
    fn on() -> Self {
        let bench = bench();
        bench.switch(true, false);
        bench
    }

    fn switch(&self, enabled: bool, data_access: bool) {
        self.switches.set(SwitchState { enabled, data_access }).unwrap();
    }

    fn exe(&self, name: &str) -> PathBuf {
        exe_in(&self.bin, name)
    }

    fn workspace(&self) -> PathBuf {
        self.data.root().join("agent-workspace")
    }

    /// The same agents, looking for the programs elsewhere.
    fn searching(&self, dirs: Vec<PathBuf>) -> CliAgents {
        CliAgents::new(self.data.clone(), self.switches.clone()).with_spawn(self.fake.spawn_fn()).with_search_dirs(dirs)
    }

    /// A one-shot request: nobody is watching.
    async fn ask(&self, messages: Value, config: Value) -> Result<String, SendError> {
        self.send(messages, config, &ReplyCallbacks::default()).await
    }

    async fn send(&self, messages: Value, config: Value, callbacks: &ReplyCallbacks) -> Result<String, SendError> {
        self.agents.send_message(messages.as_array().unwrap(), &config, callbacks, &CancellationToken::new()).await
    }
}

fn hi() -> Value {
    json!([{ "role": "user", "content": "hi" }])
}

type Heard = Arc<Mutex<Vec<String>>>;

/// Callbacks of a streamed request that keep the pieces of the reply.
fn watching() -> (ReplyCallbacks, Heard) {
    let chunks = Heard::default();
    let heard = chunks.clone();
    let callbacks =
        ReplyCallbacks { on_chunk: Some(Arc::new(move |chunk: &str| heard.lock().unwrap().push(chunk.to_owned()))), ..Default::default() };
    (callbacks, chunks)
}

fn line(value: Value) -> String {
    format!("{value}\n")
}

fn text_delta(text: &str) -> String {
    line(json!({ "type": "stream_event", "event": { "type": "content_block_delta", "delta": { "type": "text_delta", "text": text } } }))
}

fn claude_stream(text: &str) -> String {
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

fn failed(result: Result<String, SendError>) -> String {
    match result {
        Err(SendError::Failed(message)) => message,
        other => panic!("expected a failure, got {other:?}"),
    }
}

fn strings(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_owned()).collect()
}

// ---------------------------------------------------------------- the table

#[test]
fn the_agents_are_a_table_of_their_own_shaped_like_providers_and_never_collide_with_one() {
    for (id, agent) in cli_agents() {
        assert!(!providers().contains_key(id), "{id} is also an API provider");
        assert!(!agent.requires_key);
        assert!(
            !agent.label.is_empty() && !agent.command.is_empty() && !agent.sign_in.is_empty() && agent.home_url.starts_with("https://")
        );
        assert!(agent.context > 0);
    }
    assert!(is_cli_agent("claude-code"));
    assert!(is_cli_agent("codex-cli"));
    assert!(!is_cli_agent("claude"));
    assert!(!is_cli_agent("toString"));
    // The JavaScript asks about `undefined` here. An id is text on this side;
    // one that is not text never gets this far (see the "openai"/missing
    // provider cases of send_message below).
    assert!(!is_cli_agent(""));
}

// --------------------------------------------------------------- the prompt

fn messages(value: Value) -> Vec<Value> {
    value.as_array().unwrap().clone()
}

#[test]
fn prompt_from_messages_a_first_message_is_the_prompt_the_system_message_the_system_prompt() {
    let Prompt { system, prompt } = prompt_from_messages(&messages(json!([
        { "role": "system", "content": "You are a helpful assistant." },
        { "role": "user", "content": "Hello there" },
    ])));
    assert_eq!(system, "You are a helpful assistant.");
    assert_eq!(prompt, "Hello there");
}

#[test]
fn prompt_from_messages_earlier_turns_are_given_as_context_the_latest_message_as_the_request() {
    let Prompt { prompt, .. } = prompt_from_messages(&messages(json!([
        { "role": "system", "content": "S" },
        { "role": "user", "content": "What is Flyway?" },
        { "role": "assistant", "content": "A migration tool." },
        { "role": "system", "content": "Excerpts found: [1] ...", "volatile": true },
        { "role": "user", "content": "And Sqitch?" },
    ])));
    assert!(
        prompt.contains(
            "<conversation>\nUser: What is Flyway?\n\nAssistant: A migration tool.\n\n[Note from the app]\nExcerpts found: [1] ...\n</conversation>"
        ),
        "{prompt}"
    );
    assert!(prompt.ends_with("Latest message from the user:\n\nAnd Sqitch?"));
    assert!(!prompt.contains("volatile"));
}

#[test]
fn prompt_from_messages_a_reply_to_be_continued_follows_the_request_attachments_are_named_not_sent() {
    let Prompt { prompt, .. } = prompt_from_messages(&messages(json!([
        { "role": "user", "content": "Describe this", "images": ["data:image/png;base64,AAAA"], "files": [{ "name": "a.pdf" }] },
        { "role": "assistant", "content": "It shows a" },
    ])));
    assert!(
        prompt.starts_with("Describe this\n[1 image and 1 file attached in the app; attachments are not passed to command-line agents]")
    );
    assert!(prompt.ends_with("Your reply so far, to be continued from where it stops:\nIt shows a"));
    assert!(!prompt.contains("base64"));
}

#[test]
fn prompt_from_messages_several_leading_system_messages_join_nothing_from_the_user_is_still_a_prompt() {
    let Prompt { system, prompt } = prompt_from_messages(&messages(json!([
        { "role": "system", "content": "One" },
        { "role": "system", "content": "Two" },
        { "role": "assistant", "content": "Hello." },
    ])));
    assert_eq!(system, "One\n\nTwo");
    assert_eq!(prompt, "Assistant: Hello.");
}

// ------------------------------------------------------------- the options

fn after<'a>(args: &'a [String], flag: &str) -> &'a str {
    &args[args.iter().position(|arg| arg == flag).unwrap() + 1]
}

fn has(args: &[String], flag: &str) -> bool {
    args.iter().any(|arg| arg == flag)
}

#[test]
fn claude_code_args_no_tools_unless_folders_are_named_then_only_the_reading_ones_inside_those_folders() {
    let plain = claude_code_args("sonnet", "Be brief", &[]);
    assert_eq!(plain[..5], ["-p", "--output-format", "stream-json", "--include-partial-messages", "--verbose"]);
    assert_eq!(after(&plain, "--tools"), "");
    assert!(!has(&plain, "--add-dir"));
    assert_eq!(after(&plain, "--system-prompt"), "Be brief");
    assert_eq!(after(&plain, "--model"), "sonnet");

    let reading = claude_code_args("", "", &strings(&["/data/documents", "/data/chats/Assistant"]));
    assert_eq!(after(&reading, "--tools"), "Read,Glob,Grep");
    let at = reading.iter().position(|arg| arg == "--add-dir").unwrap();
    assert_eq!(reading[at + 1..at + 3], ["/data/documents", "/data/chats/Assistant"]);
    assert!(!has(&reading, "--model") && !has(&reading, "--system-prompt"));
}

#[test]
fn claude_code_args_always_restricted_never_asking_never_widened() {
    for args in [claude_code_args("", "", &[]), claude_code_args("", "", &strings(&["/x"]))] {
        for flag in ["--restricted", "--safe-mode", "--strict-mcp-config", "--no-session-persistence", "--disable-slash-commands"] {
            assert!(has(&args, flag), "{flag}");
        }
        assert_eq!(after(&args, "--permission-prompts"), "none");
        let joined = args.join(" ");
        for never in ["dangerously", "bypassPermissions", "acceptEdits", "Bash", "Write", "Edit", "--bare"] {
            assert!(!joined.contains(never), "{never} in {joined}");
        }
    }
}

#[test]
fn codex_cli_args_exec_read_only_nothing_saved_the_prompt_from_standard_input() {
    let args = codex_cli_args("gpt-x", "/data/agent-workspace");
    assert_eq!(
        args,
        [
            "exec",
            "--json",
            "--skip-git-repo-check",
            "--sandbox",
            "read-only",
            "--ephemeral",
            "-C",
            "/data/agent-workspace",
            "-m",
            "gpt-x",
            "-"
        ]
    );
    assert_eq!(codex_cli_args("", ""), ["exec", "--json", "--skip-git-repo-check", "--sandbox", "read-only", "--ephemeral", "-"]);
    let joined = codex_cli_args("", "").join(" ");
    for never in ["danger", "workspace-write", "approve"] {
        assert!(!joined.contains(never), "{never} in {joined}");
    }
}

// -------------------------------------------------------------- the streams

fn text(text: &str) -> AgentEvent {
    AgentEvent::Text { text: text.to_owned(), whole: false }
}

#[test]
fn read_claude_code_line_text_and_thinking_as_they_come_usage_and_the_whole_reply_at_the_end() {
    let delta = |d: Value| json!({ "type": "stream_event", "event": { "type": "content_block_delta", "delta": d } }).to_string();
    assert_eq!(read_claude_code_line(&delta(json!({ "type": "text_delta", "text": "po" }))), [text("po")]);
    assert_eq!(read_claude_code_line(&delta(json!({ "type": "thinking_delta", "thinking": "hm" }))), [AgentEvent::Reasoning("hm".into())]);
    assert_eq!(read_claude_code_line(&json!({ "type": "stream_event", "event": { "type": "message_stop" } }).to_string()), []);
    assert_eq!(read_claude_code_line(&json!({ "type": "system", "subtype": "init" }).to_string()), []);
    assert_eq!(
        read_claude_code_line(&json!({ "type": "assistant", "message": { "content": [{ "type": "text", "text": "pong" }] } }).to_string()),
        []
    );
    assert_eq!(
        read_claude_code_line(
            &json!({
                "type": "result",
                "subtype": "success",
                "is_error": false,
                "result": "pong",
                "usage": { "input_tokens": 2, "cache_creation_input_tokens": 602, "cache_read_input_tokens": 0, "output_tokens": 4 },
            })
            .to_string()
        ),
        [AgentEvent::Usage(json!({ "inTokens": 604, "outTokens": 4 })), AgentEvent::Final("pong".into())]
    );
    assert_eq!(
        read_claude_code_line(&json!({ "type": "result", "subtype": "success", "result": "cut", "stop_reason": "max_tokens" }).to_string()),
        [AgentEvent::FinishReason("length".into()), AgentEvent::Final("cut".into())]
    );
}

#[test]
fn read_claude_code_line_an_error_result_is_an_error_and_noise_is_nothing() {
    assert_eq!(
        read_claude_code_line(
            &json!({ "type": "result", "subtype": "success", "is_error": true, "result": "Invalid API key · Please run /login" })
                .to_string()
        ),
        [AgentEvent::Error("Invalid API key · Please run /login".into())]
    );
    assert_eq!(
        read_claude_code_line(&json!({ "type": "result", "subtype": "error_max_turns" }).to_string()),
        [AgentEvent::Error("Claude Code stopped: error_max_turns".into())]
    );
    assert_eq!(read_claude_code_line(""), []);
    assert_eq!(read_claude_code_line("warning: something on stdout"), []);
    assert_eq!(read_claude_code_line("{\"type\":\"stream_event\",\"event\":"), []);
}

#[test]
fn read_codex_cli_line_the_documented_events() {
    assert_eq!(read_codex_cli_line(r#"{"type":"thread.started","thread_id":"0199a213"}"#), []);
    assert_eq!(read_codex_cli_line(r#"{"type":"turn.started"}"#), []);
    assert_eq!(
        read_codex_cli_line(
            r#"{"type":"item.started","item":{"id":"item_1","type":"command_execution","command":"bash -lc ls","status":"in_progress"}}"#
        ),
        []
    );
    assert_eq!(
        read_codex_cli_line(r#"{"type":"item.completed","item":{"id":"item_3","type":"agent_message","text":"Repo contains docs."}}"#),
        [AgentEvent::Text { text: "Repo contains docs.".into(), whole: true }]
    );
    assert_eq!(
        read_codex_cli_line(r#"{"type":"item.completed","item":{"id":"item_2","type":"reasoning","text":"Looking"}}"#),
        [AgentEvent::Reasoning("Looking\n".into())]
    );
    assert_eq!(
        read_codex_cli_line(
            r#"{"type":"turn.completed","usage":{"input_tokens":24763,"cached_input_tokens":24448,"output_tokens":122,"reasoning_output_tokens":0}}"#
        ),
        [AgentEvent::Usage(json!({ "inTokens": 24763, "outTokens": 122 })), AgentEvent::Completed]
    );
    assert_eq!(
        read_codex_cli_line(r#"{"type":"turn.failed","error":{"message":"usage limit reached"}}"#),
        [AgentEvent::Error("usage limit reached".into())]
    );
    assert_eq!(read_codex_cli_line(r#"{"type":"error","message":"not logged in"}"#), [AgentEvent::Error("not logged in".into())]);
}

// ------------------------------------------------------------- the switches

/// The JavaScript test of this name is mostly about the settings store (a
/// save from the page cannot turn the switches on, and with the agents off an
/// agent is not the provider the app starts on): that half is the store
/// crate's to keep. What is this crate's: the switches start off, and they
/// read and write as `{ enabled, dataAccess }`.
#[test]
fn the_switches_are_off_at_first() {
    assert_eq!(SwitchState::default(), SwitchState { enabled: false, data_access: false });
    assert_eq!(serde_json::to_value(SwitchState::default()).unwrap(), json!({ "enabled": false, "dataAccess": false }));
    let stored: SwitchState = serde_json::from_value(json!({ "enabled": true, "dataAccess": true })).unwrap();
    assert_eq!(stored, SwitchState { enabled: true, data_access: true });
    assert_eq!(bench().switches.state(), SwitchState { enabled: false, data_access: false });
}

const OFF: SwitchState = SwitchState { enabled: false, data_access: false };
const ON: SwitchState = SwitchState { enabled: true, data_access: false };
const ON_WITH_DATA: SwitchState = SwitchState { enabled: true, data_access: true };

#[tokio::test]
async fn configure_switching_on_asks_the_user_each_time_switching_off_never_does() {
    let bench = bench();
    let (agents, switches) = (&bench.agents, &bench.switches);
    let asked = Arc::new(Mutex::new(Vec::new()));
    let confirm = |answer: bool| {
        let asked = asked.clone();
        move |what: Question| {
            asked.lock().unwrap().push(what.as_str());
            async move { answer }
        }
    };
    assert_eq!(agents.configure(&json!({ "enabled": true }), confirm(false)).await.unwrap(), OFF);
    assert_eq!(*asked.lock().unwrap(), ["enable"]);
    assert_eq!(switches.state(), OFF);

    assert_eq!(agents.configure(&json!({ "enabled": true }), confirm(true)).await.unwrap(), ON);
    assert_eq!(switches.state(), ON);

    // Data access is its own question; "no" leaves the agents on and the data closed
    asked.lock().unwrap().clear();
    assert_eq!(agents.configure(&json!({ "enabled": true, "dataAccess": true }), confirm(false)).await.unwrap(), ON);
    assert_eq!(*asked.lock().unwrap(), ["dataAccess"]);
    assert_eq!(agents.configure(&json!({ "enabled": true, "dataAccess": true }), confirm(true)).await.unwrap(), ON_WITH_DATA);

    // (Here the JavaScript checks that a page save keeps what the user
    // confirmed: the settings store's business, tested in its crate.)
    assert_eq!(switches.state(), ON_WITH_DATA);

    // Off: no question, and data access goes with it (that the provider then
    // falls back is again the settings store's)
    asked.lock().unwrap().clear();
    assert_eq!(agents.configure(&json!({ "enabled": false, "dataAccess": true }), confirm(true)).await.unwrap(), OFF);
    assert!(asked.lock().unwrap().is_empty());
    assert_eq!(switches.state(), OFF);

    // Only `true` switches something on: what the page sends is not trusted to be a boolean
    assert_eq!(agents.configure(&json!({ "enabled": "true", "dataAccess": 1 }), confirm(true)).await.unwrap(), OFF);
    assert_eq!(agents.configure(&Value::Null, confirm(true)).await.unwrap(), OFF);
    assert!(asked.lock().unwrap().is_empty());
}

// ------------------------------------------------------------ the programs

#[test]
fn find_program_looks_in_the_given_folders_for_the_program_by_name() {
    let bench = bench();
    let nowhere = bench.tmp.path().join("nowhere");
    assert_eq!(bench.agents.find_program("claude"), Some(bench.exe("claude")));
    assert_eq!(find_program("claude", &[nowhere], cfg!(windows)), None);
    assert_eq!(bench.agents.find_program("not-installed"), None);
    // A folder with the program's name is not the program
    let other = bench.tmp.path().join("other");
    std::fs::create_dir_all(exe_in(&other, "claude")).unwrap();
    assert_eq!(find_program("claude", &[other], cfg!(windows)), None);
}

#[test]
fn search_dirs_path_first_then_the_places_these_programs_install_to_each_once() {
    // Without folders of the test's own, the real search is what is asked
    let path = std::env::join_paths(["/usr/bin", "/opt/homebrew/bin"]).unwrap();
    let dirs = search_dirs(&SearchEnv { path: Some(path), local_app_data: None, home: PathBuf::from("/home/u"), windows: false });
    assert_eq!(dirs[..2], [PathBuf::from("/usr/bin"), PathBuf::from("/opt/homebrew/bin")]);
    assert!(dirs.contains(&Path::new("/home/u").join(".local").join("bin")));
    assert_eq!(dirs.iter().filter(|d| *d == Path::new("/opt/homebrew/bin")).count(), 1);
    // With them, they are all that is searched
    let bench = bench();
    assert_eq!(bench.agents.search_dirs(), std::slice::from_ref(&bench.bin));
}

#[tokio::test]
async fn send_message_refuses_while_the_agents_are_off_and_says_when_the_program_is_missing() {
    let bench = bench();
    assert!(failed(bench.ask(hi(), json!({ "provider": "claude-code" })).await).contains("switched off"));
    assert!(failed(bench.ask(hi(), json!({ "provider": "openai" })).await).contains("Not a command-line agent"));
    bench.switch(true, false);
    let elsewhere = bench.searching(vec![bench.tmp.path().join("nowhere")]);
    let result = elsewhere
        .send_message(hi().as_array().unwrap(), &json!({ "provider": "codex-cli" }), &ReplyCallbacks::default(), &CancellationToken::new())
        .await;
    assert!(failed(result).contains("Codex CLI was not found"));
    assert_eq!(bench.fake.calls().len(), 0);
}

#[tokio::test]
async fn send_message_claude_code_streams_the_reply_passes_the_conversation_on_standard_input_reports_usage() {
    let bench = Bench::on();
    bench.fake.script(Script::says(claude_stream("Flyway, as decided.")));
    let (mut callbacks, chunks) = watching();
    let usage = Arc::new(Mutex::new(None));
    let seen = usage.clone();
    callbacks.on_usage = Some(Arc::new(move |u: &Value| *seen.lock().unwrap() = Some(u.clone())));
    let text = bench
        .send(
            json!([
                { "role": "system", "content": "You are a helpful assistant." },
                { "role": "user", "content": "Which tool?" },
                { "role": "assistant", "content": "Flyway." },
                { "role": "user", "content": "Are you sure?" },
            ]),
            json!({ "provider": "claude-code", "model": "sonnet", "apiKey": "must-not-be-used" }),
            &callbacks,
        )
        .await
        .unwrap();
    assert_eq!(text, "Flyway, as decided.");
    assert_eq!(chunks.lock().unwrap().concat(), "Flyway, as decided.");
    assert!(chunks.lock().unwrap().len() > 1, "the reply arrived in pieces");
    assert_eq!(*usage.lock().unwrap(), Some(json!({ "inTokens": 612, "outTokens": 4 })));

    let calls = bench.fake.calls();
    let call = &calls[0];
    assert_eq!(call.program, bench.exe("claude"));
    // (The JavaScript checks `shell: false` here. There is no such option on
    // this side: `Launch` has a program and its arguments, and nothing that
    // could ask for a shell.)
    assert_eq!(call.cwd, Some(bench.workspace()));
    assert!(bench.workspace().is_dir());
    assert_eq!(call.arg_after("--system-prompt"), "You are a helpful assistant.");
    assert_eq!(call.arg_after("--tools"), "");
    assert!(!call.has("--add-dir"));
    // The conversation is the prompt; no key and no message text travels as an argument
    assert!(call.stdin().contains("User: Which tool?\n\nAssistant: Flyway."));
    assert!(call.stdin().ends_with("Are you sure?"));
    assert!(!call.args.join(" ").contains("Are you sure"));
    assert!(!call.args.iter().any(|arg| arg.contains("must-not-be-used")));
    assert!(!call.env.iter().any(|(_, value)| value.to_string_lossy().contains("must-not-be-used")));
    // The folder the program is in is on its PATH (the variable is spelled Path on Windows)
    let (_, path) = call.env.iter().find(|(name, _)| name.to_string_lossy().eq_ignore_ascii_case("PATH")).unwrap();
    assert!(std::env::split_paths(path).any(|dir| dir == bench.bin));
}

#[tokio::test]
async fn send_message_claude_code_with_data_access_it_may_read_the_documents_the_conversations_and_their_attachments_and_is_told_where_they_are()
 {
    let bench = Bench::on();
    let root = bench.data.root().to_path_buf();
    std::fs::create_dir_all(root.join("documents")).unwrap();
    std::fs::create_dir_all(root.join("chats").join(ASSISTANT_NAME)).unwrap();
    bench.switch(true, true);
    bench.fake.script(Script::says(claude_stream("ok")));
    bench
        .ask(json!([{ "role": "system", "content": "S" }, { "role": "user", "content": "hi" }]), json!({ "provider": "claude-code" }))
        .await
        .unwrap();
    let calls = bench.fake.calls();
    let args = &calls[0].args;
    let text = |path: PathBuf| path.to_string_lossy().into_owned();
    let dirs = [text(root.join("documents")), text(root.join("chats").join(ASSISTANT_NAME)), text(root.join("uploads"))];
    assert_eq!(after(args, "--tools"), "Read,Glob,Grep");
    // Exactly these three: the option after the last of them is the next flag
    let at = args.iter().position(|arg| arg == "--add-dir").unwrap();
    assert_eq!(args[at + 1..at + 4], dirs);
    assert_eq!(args[at + 4], "--restricted");
    // The settings (and with them the API keys) are in user/: never handed over
    assert!(root.join("user").exists());
    assert!(!args.iter().any(|arg| *arg == text(root.join("user")) || *arg == text(root.clone())));
    let system = after(args, "--system-prompt");
    assert!(system.starts_with("S\n\nYou may read (never change)"));
    for dir in &dirs {
        assert!(system.contains(dir.as_str()));
    }
    assert!(!system.contains(&text(root.join("user"))));
    assert_eq!(data_access_note(&[]), "");

    // Without the switch, nothing of the kind
    bench.switch(true, false);
    bench.ask(hi(), json!({ "provider": "claude-code" })).await.unwrap();
    let calls = bench.fake.calls();
    assert_eq!(calls[1].arg_after("--tools"), "");
    assert!(!calls[1].has("--add-dir") && !calls[1].has("--system-prompt"));
}

#[tokio::test]
async fn send_message_claude_code_a_long_system_prompt_travels_in_the_prompt_not_as_an_argument() {
    let bench = Bench::on();
    bench.fake.script(Script::says(claude_stream("ok")));
    let long = "x".repeat(MAX_SYSTEM_ARG_CHARS + 1);
    bench
        .ask(json!([{ "role": "system", "content": long }, { "role": "user", "content": "hi" }]), json!({ "provider": "claude-code" }))
        .await
        .unwrap();
    let calls = bench.fake.calls();
    assert!(!calls[0].has("--system-prompt"));
    assert!(calls[0].stdin().starts_with(&format!("[Instructions for this conversation]\n{long}\n\nhi")));
}

#[tokio::test]
async fn send_message_claude_code_a_reply_that_was_not_streamed_is_still_delivered_once() {
    let bench = Bench::on();
    bench.fake.script(Script::says(line(json!({ "type": "result", "subtype": "success", "is_error": false, "result": "whole reply" }))));
    let (callbacks, chunks) = watching();
    assert_eq!(bench.send(hi(), json!({ "provider": "claude-code" }), &callbacks).await.unwrap(), "whole reply");
    assert_eq!(*chunks.lock().unwrap(), ["whole reply"]);
}

#[tokio::test]
async fn send_message_codex_cli_whole_messages_the_system_prompt_leading_the_prompt_usage() {
    let bench = Bench::on();
    bench.fake.script(Script::says(
        line(json!({ "type": "thread.started", "thread_id": "t1" }))
            + &line(json!({ "type": "turn.started" }))
            + &line(json!({ "type": "item.completed", "item": { "id": "i1", "type": "reasoning", "text": "Thinking it over" } }))
            + &line(json!({ "type": "item.completed", "item": { "id": "i2", "type": "agent_message", "text": "First part." } }))
            + &line(json!({ "type": "item.completed", "item": { "id": "i3", "type": "agent_message", "text": "Second part." } }))
            + &line(json!({
                "type": "turn.completed",
                "usage": { "input_tokens": 100, "cached_input_tokens": 80, "output_tokens": 9, "reasoning_output_tokens": 0 },
            })),
    ));
    let (mut callbacks, chunks) = watching();
    let thinking = Heard::default();
    let thought = thinking.clone();
    callbacks.on_reasoning = Some(Arc::new(move |r: &str| thought.lock().unwrap().push(r.to_owned())));
    let usage = Arc::new(Mutex::new(None));
    let seen = usage.clone();
    callbacks.on_usage = Some(Arc::new(move |u: &Value| *seen.lock().unwrap() = Some(u.clone())));
    let text = bench
        .send(
            json!([{ "role": "system", "content": "Be brief." }, { "role": "user", "content": "Explain" }]),
            json!({ "provider": "codex-cli", "model": "" }),
            &callbacks,
        )
        .await
        .unwrap();
    assert_eq!(text, "First part.\n\nSecond part.");
    assert_eq!(*chunks.lock().unwrap(), ["First part.", "\n\nSecond part."]);
    assert_eq!(*thinking.lock().unwrap(), ["Thinking it over\n"]);
    assert_eq!(*usage.lock().unwrap(), Some(json!({ "inTokens": 100, "outTokens": 9 })));
    let calls = bench.fake.calls();
    let call = &calls[0];
    assert_eq!(call.program, bench.exe("codex"));
    let workspace = bench.workspace().to_string_lossy().into_owned();
    assert_eq!(
        call.args,
        ["exec", "--json", "--skip-git-repo-check", "--sandbox", "read-only", "--ephemeral", "-C", workspace.as_str(), "-"]
    );
    assert_eq!(call.stdin(), "[Instructions for this conversation]\nBe brief.\n\nExplain");
}

#[tokio::test]
async fn send_message_what_the_program_reports_as_an_error_reaches_the_user_with_how_to_sign_in_when_that_is_the_trouble() {
    let bench = Bench::on();
    bench.fake.script(
        Script::says(line(
            json!({ "type": "result", "subtype": "success", "is_error": true, "result": "Invalid API key · Please run /login" }),
        ))
        .exits(1),
    );
    let message = failed(bench.ask(hi(), json!({ "provider": "claude-code" })).await);
    assert!(message.starts_with("Claude Code: Invalid API key · Please run /login"), "{message}");
    assert!(message.contains("run “claude” in a terminal"), "{message}");

    bench.fake.script(Script::silent().complains("error: unexpected argument --ephemeral\n").exits(2));
    let message = failed(bench.ask(hi(), json!({ "provider": "codex-cli" })).await);
    assert_eq!(message, "Codex CLI: error: unexpected argument --ephemeral");

    bench.fake.script(Script::silent());
    let message = failed(bench.ask(hi(), json!({ "provider": "codex-cli" })).await);
    assert!(message.contains("Codex CLI: the program ended without a reply"), "{message}");
}

#[tokio::test]
async fn send_message_stopping_kills_the_program_and_is_not_a_failure_of_its_own() {
    let bench = Bench::on();
    bench.fake.script(Script::says(text_delta("partial")).hangs());
    let cancel = CancellationToken::new();
    let chunks = Heard::default();
    let (heard, stop) = (chunks.clone(), cancel.clone());
    let callbacks = ReplyCallbacks {
        on_chunk: Some(Arc::new(move |chunk: &str| {
            heard.lock().unwrap().push(chunk.to_owned());
            stop.cancel();
        })),
        ..Default::default()
    };
    let result = bench.agents.send_message(hi().as_array().unwrap(), &json!({ "provider": "claude-code" }), &callbacks, &cancel).await;
    assert_eq!(result, Err(SendError::Stopped));
    assert!(result.unwrap_err().is_stopped());
    assert_eq!(*chunks.lock().unwrap(), ["partial"]);
    assert!(bench.fake.calls()[0].child.killed());

    let already = CancellationToken::new();
    already.cancel();
    let result = bench
        .agents
        .send_message(hi().as_array().unwrap(), &json!({ "provider": "claude-code" }), &ReplyCallbacks::default(), &already)
        .await;
    assert_eq!(result, Err(SendError::Stopped));
    assert_eq!(bench.fake.calls().len(), 1, "a request that was stopped before it began starts nothing");
}

#[tokio::test]
async fn list_models_and_test_connection_answer_like_a_provider() {
    let bench = Bench::on();
    let models = bench.agents.list_models(&json!({ "provider": "claude-code" }));
    assert_eq!(serde_json::to_value(&models).unwrap(), json!([{ "id": "sonnet" }, { "id": "opus" }, { "id": "haiku" }]));
    assert_eq!(bench.agents.list_models(&json!({ "provider": "codex-cli" })), []);
    assert_eq!(bench.agents.list_models(&json!({ "provider": "openai" })), []);
    assert_eq!(bench.agents.list_models(&Value::Null), []);
    bench.fake.script(Script::says(claude_stream("ok")));
    let result = bench.agents.test_connection(&json!({ "provider": "claude-code" })).await.unwrap();
    assert!(result.ok);
    assert_eq!(result.sample, "ok");
    let seen = serde_json::to_value(&result).unwrap();
    assert_eq!(seen["ok"], true);
    assert_eq!(seen["sample"], "ok");
    assert!(seen["latencyMs"].as_u64().is_some());
    assert_eq!(seen.as_object().unwrap().len(), 3);
}

#[tokio::test]
#[allow(clippy::await_holding_lock)] // on purpose, see `alone`: nothing else waits for it inside this test
async fn status_the_switches_and_each_program_found_or_not() {
    // The stand-in programs are empty files: no version comes back, which must
    // not be an error. As in the JavaScript, the files are run for real here.
    let bench = Bench::on();
    let _alone = alone();
    let agents = CliAgents::new(bench.data.clone(), bench.switches.clone()).with_search_dirs(vec![bench.bin.clone()]);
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

    // A program that is not there
    let none = CliAgents::new(bench.data.clone(), bench.switches.clone()).with_search_dirs(vec![bench.tmp.path().join("nowhere")]);
    let status = serde_json::to_value(none.status().await).unwrap();
    assert_eq!(status["agents"]["claude-code"], json!({ "found": false, "path": "", "version": "" }));
}

#[tokio::test]
async fn send_message_codex_cli_an_error_the_program_recovered_from_does_not_cost_the_reply_one_it_did_not_is_reported() {
    let bench = Bench::on();
    let reconnecting = line(json!({ "type": "error", "message": "Reconnecting... 1/5 (stream disconnected before completion)" }));
    let answer = line(json!({ "type": "item.completed", "item": { "type": "agent_message", "text": "The full answer." } }));
    let ask = || async {
        let (callbacks, _) = watching();
        bench.send(hi(), json!({ "provider": "codex-cli", "model": "" }), &callbacks).await
    };
    bench.fake.script(Script::says(
        reconnecting.clone() + &answer + &line(json!({ "type": "turn.completed", "usage": { "input_tokens": 1, "output_tokens": 1 } })),
    ));
    assert_eq!(ask().await.unwrap(), "The full answer.");
    // The turn never completed
    bench.fake.script(Script::says(answer.clone() + &reconnecting).exits(1));
    assert!(failed(ask().await).contains("Reconnecting"));
    // It completed with nothing to show for it: the error is the explanation
    bench.fake.script(Script::says(reconnecting.clone() + &line(json!({ "type": "turn.completed" }))));
    assert!(failed(ask().await).contains("Reconnecting"));
}

/// Wait until the stand-in has been started `n` times.
async fn started(fake: &FakeSpawn, n: usize) -> Arc<Call> {
    while fake.calls().len() < n {
        tokio::task::yield_now().await;
    }
    fake.calls()[n - 1].clone()
}

// Time is the test's own here (tokio's paused clock): the three seconds of
// grace pass at once.
#[tokio::test(start_paused = true)]
async fn send_message_a_stopped_request_is_over_at_once_even_when_the_program_does_not_exit() {
    let bench = Bench::on();
    bench.fake.script(Script::silent().hangs());
    bench.fake.deaf.store(true, Ordering::SeqCst); // deaf to being told to stop
    let (callbacks, chunks) = watching();
    let cancel = CancellationToken::new();
    let pending = {
        let (agents, cancel) = (bench.agents.clone(), cancel.clone());
        tokio::spawn(async move {
            agents.send_message(hi().as_array().unwrap(), &json!({ "provider": "claude-code" }), &callbacks, &cancel).await
        })
    };
    let call = started(&bench.fake, 1).await;
    cancel.cancel();
    assert_eq!(pending.await.unwrap(), Err(SendError::Stopped));
    assert_eq!(call.child.signals(), [Signal::Term]);
    // What it still says is nobody's reply
    call.child.write_stdout(claude_stream("too late"));
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert!(chunks.lock().unwrap().is_empty());
    // And it is not left running
    tokio::time::sleep(Duration::from_millis(3100)).await;
    assert_eq!(call.child.signals(), [Signal::Term, Signal::Kill]);
    assert_eq!([Signal::Term.name(), Signal::Kill.name()], ["SIGTERM", "SIGKILL"]);
}

#[test]
fn prompt_from_messages_and_invocation_for_volatile_system_stays_inline_and_leading_dash_system_routes_via_stdin() {
    let Prompt { system, prompt } = prompt_from_messages(&messages(json!([
        { "role": "system", "content": "Base system" },
        { "role": "system", "content": "Recalled excerpt", "volatile": true },
        { "role": "user", "content": "Question" },
    ])));
    assert_eq!(system, "Base system");
    assert!(prompt.contains("[Note from the app]\nRecalled excerpt"));

    let conversation = messages(json!([
        { "role": "system", "content": "- Be brief" },
        { "role": "user", "content": "Hi" },
    ]));
    let invocation = invocation_for("claude-code", &InvocationOptions { messages: &conversation, ..Default::default() });
    assert!(!has(&invocation.args, "--system-prompt"), "leading-dash system prompt must not be passed as an option value");
    assert!(invocation.prompt.contains("[Instructions for this conversation]\n- Be brief"));
}

#[tokio::test]
async fn send_message_rejects_invalid_model_names_non_zero_exit_after_partial_output_and_separates_multi_turn_text() {
    let bench = Bench::on();
    let (callbacks, _) = watching();
    let message =
        failed(bench.send(hi(), json!({ "provider": "claude-code", "model": "--dangerously-skip-permissions" }), &callbacks).await);
    assert!(message.contains("invalid model name"), "{message}");
    assert_eq!(bench.fake.calls().len(), 0);

    // Crash after partial text must reject instead of resolving a truncated reply
    bench.fake.script(Script::says(text_delta("Half")).complains("boom").exits(1));
    assert!(failed(bench.send(hi(), json!({ "provider": "claude-code" }), &callbacks).await).contains("boom"));

    // Multi-turn Claude Code text blocks (separated by content_block_start) get a blank line between them
    let block_start =
        line(json!({ "type": "stream_event", "event": { "type": "content_block_start", "content_block": { "type": "text" } } }));
    bench.fake.script(Script::says(
        block_start.clone()
            + &text_delta("First.")
            + &block_start
            + &text_delta("Second.")
            + &line(json!({ "type": "result", "subtype": "success", "is_error": false, "result": "First.\n\nSecond." })),
    ));
    assert_eq!(bench.send(hi(), json!({ "provider": "claude-code" }), &callbacks).await.unwrap(), "First.\n\nSecond.");
}

#[tokio::test]
async fn configure_serialized_so_concurrent_disable_cannot_be_overwritten_by_an_earlier_pending_confirm() {
    let bench = bench();
    let (agents, switches) = (&bench.agents, &bench.switches);
    // Start enabled, dataAccess off
    agents.configure(&json!({ "enabled": true, "dataAccess": false }), |_| async { true }).await.unwrap();
    let (release_confirm, first_confirm) = oneshot::channel::<bool>();
    let first_confirm = Arc::new(Mutex::new(Some(first_confirm)));
    let asked = Arc::new(Mutex::new(Vec::new()));
    let asking = AtomicBool::new(false);
    let request = json!({ "enabled": true, "dataAccess": true });
    let enable_data = agents.configure(&request, |what: Question| {
        asked.lock().unwrap().push(what.as_str());
        asking.store(true, Ordering::SeqCst);
        let answer = first_confirm.lock().unwrap().take().expect("asked once");
        async move { answer.await.unwrap() }
    });
    // Queue a disable while the first call is waiting on confirm
    let off = json!({ "enabled": false });
    let disable = agents.configure(&off, |_| async { true });
    let release = async {
        while !asking.load(Ordering::SeqCst) {
            tokio::task::yield_now().await;
        }
        // The disable has had its chance to run by now, and has not: it is behind the dialog
        tokio::task::yield_now().await;
        assert_eq!(switches.state(), ON);
        release_confirm.send(true).unwrap();
    };
    let (enabled, final_state, ()) = tokio::join!(enable_data, disable, release);
    assert_eq!(enabled.unwrap(), ON_WITH_DATA);
    assert_eq!(final_state.unwrap(), OFF);
    assert_eq!(switches.state(), OFF);
    assert_eq!(*asked.lock().unwrap(), ["dataAccess"]);
}

// ------------------------------------------- added for the Rust side

#[test]
fn the_agents_can_be_shared_between_threads() {
    fn shared<T: Send + Sync>() {}
    shared::<CliAgents>();
    shared::<SendError>();
    // A request can be awaited on any thread of the runtime
    fn sendable<T: Send>(_: T) {}
    let bench = bench();
    let (messages, config, callbacks, cancel) = (messages(hi()), json!({}), ReplyCallbacks::default(), CancellationToken::new());
    sendable(bench.agents.send_message(&messages, &config, &callbacks, &cancel));
    sendable(bench.agents.status());
    sendable(bench.agents.test_connection(&config));
    sendable(bench.agents.configure(&config, |_| async { true }));
}

#[test]
fn a_stopped_request_can_be_told_from_a_failure_and_both_are_an_error_the_app_can_show() {
    assert!(SendError::Stopped.is_stopped());
    assert!(!SendError::Failed("x".into()).is_stopped());
    assert_eq!(openchat_core::Error::from(SendError::Stopped).message(), "The request was stopped");
    assert_eq!(openchat_core::Error::from(SendError::Failed("Codex CLI: no".into())).message(), "Codex CLI: no");
    assert_eq!(SendError::Failed("Codex CLI: no".into()).to_string(), "Codex CLI: no");
    assert_eq!(serde_json::to_value(Question::DataAccess).unwrap(), json!("dataAccess"));
    assert_eq!(serde_json::to_value(Question::Enable).unwrap(), json!("enable"));
}

#[tokio::test]
async fn send_message_a_provider_that_is_not_text_is_not_an_agent() {
    let bench = Bench::on();
    assert_eq!(failed(bench.ask(hi(), json!({})).await), "Not a command-line agent: undefined");
    assert_eq!(failed(bench.ask(hi(), Value::Null).await), "Not a command-line agent: undefined");
    assert_eq!(failed(bench.ask(hi(), json!({ "provider": "toString" })).await), "Not a command-line agent: toString");
    assert_eq!(bench.fake.calls().len(), 0);
}

#[tokio::test]
async fn send_message_output_cut_inside_a_line_or_inside_a_character_is_put_back_together() {
    let bench = Bench::on();
    let stream =
        (text_delta("héllo ") + &text_delta("wörld 😀") + "{\"type\":\"result\",\"subtype\":\"success\",\"result\":\"x\"}").into_bytes();
    // One byte at a time: every line and every character longer than a byte is cut
    bench.fake.script(Script::in_pieces(stream.iter().map(|byte| vec![*byte]).collect()));
    let (callbacks, chunks) = watching();
    assert_eq!(bench.send(hi(), json!({ "provider": "claude-code" }), &callbacks).await.unwrap(), "héllo wörld 😀");
    assert_eq!(*chunks.lock().unwrap(), ["héllo ", "wörld 😀"]);
}

#[tokio::test]
async fn send_message_only_the_end_of_a_long_complaint_is_shown_and_no_character_is_cut() {
    let bench = Bench::on();
    // Far more than is kept, in a script whose characters are three bytes each
    let complaint = format!("{}the cause", "語".repeat(20_000));
    bench.fake.script(Script::silent().complains(&complaint).exits(1));
    let message = failed(bench.ask(hi(), json!({ "provider": "codex-cli" })).await);
    let shown = message.strip_prefix("Codex CLI: ").unwrap();
    assert_eq!(shown.chars().count(), 600);
    assert!(shown.ends_with("語語the cause"));
    assert!(!shown.contains('\u{fffd}'));
}

#[tokio::test(start_paused = true)]
async fn send_message_a_one_shot_request_that_produces_nothing_for_too_long_is_given_up_a_watched_one_is_not() {
    let bench = Bench::on();
    bench.fake.script(Script::says(text_delta("so far")).hangs());
    let began = tokio::time::Instant::now();
    let message = failed(bench.ask(hi(), json!({ "provider": "claude-code" })).await);
    assert_eq!(message, format!("Claude Code: {}", t!("errors.agentTimeout")));
    assert_eq!(began.elapsed(), QUIET_TIMEOUT);
    assert!(bench.fake.calls()[0].child.killed());

    // Somebody is watching: the wait is theirs to end
    let (callbacks, chunks) = watching();
    let cancel = CancellationToken::new();
    let pending = {
        let (agents, cancel) = (bench.agents.clone(), cancel.clone());
        tokio::spawn(async move {
            agents.send_message(hi().as_array().unwrap(), &json!({ "provider": "claude-code" }), &callbacks, &cancel).await
        })
    };
    tokio::time::sleep(QUIET_TIMEOUT * 10).await;
    assert!(!pending.is_finished());
    assert_eq!(*chunks.lock().unwrap(), ["so far"]);
    cancel.cancel();
    assert_eq!(pending.await.unwrap(), Err(SendError::Stopped));
}

#[tokio::test(start_paused = true)]
async fn kill_all_stops_every_running_program_and_ends_the_hard_way_what_does_not_listen() {
    let bench = Bench::on();
    bench.fake.script(Script::silent().hangs());
    let ask = |provider: &'static str| {
        let agents = bench.agents.clone();
        tokio::spawn(async move {
            let (callbacks, _) = watching();
            agents.send_message(hi().as_array().unwrap(), &json!({ "provider": provider }), &callbacks, &CancellationToken::new()).await
        })
    };
    let listening = ask("claude-code");
    let first = started(&bench.fake, 1).await;
    bench.fake.deaf.store(true, Ordering::SeqCst);
    let deaf = ask("codex-cli");
    let second = started(&bench.fake, 2).await;
    // Both have been handed the prompt and are "running"
    while first.stdin.lock().unwrap().is_none() || second.stdin.lock().unwrap().is_none() {
        tokio::task::yield_now().await;
    }

    bench.agents.kill_all();
    assert_eq!(first.child.signals(), [Signal::Term]);
    assert_eq!(second.child.signals(), [Signal::Term]);
    // The one that listened is over, and says how
    assert_eq!(failed(listening.await.unwrap()), "Claude Code: signal SIGTERM");
    tokio::time::sleep(KILL_GRACE + Duration::from_millis(100)).await;
    assert_eq!(second.child.signals(), [Signal::Term, Signal::Kill]);
    assert!(!deaf.is_finished());
    deaf.abort();
    // Nothing is left to stop
    bench.agents.kill_all();
    assert_eq!(second.child.signals(), [Signal::Term, Signal::Kill]);
}

#[tokio::test]
async fn status_reads_the_first_line_of_the_version() {
    let bench = Bench::on();
    bench.fake.script(Script::says(format!("  2.1.0 (Claude Code)\r\nsecond line\n{}", "x".repeat(100))));
    let status = bench.agents.status().await;
    assert_eq!(status.agents["claude-code"].version, "2.1.0 (Claude Code)");
    assert_eq!(status.agents["codex-cli"].version, "2.1.0 (Claude Code)");
    for call in bench.fake.calls() {
        assert_eq!(call.args, ["--version"]);
        assert_eq!(call.cwd, None);
    }
    // At most sixty characters of it
    bench.fake.script(Script::says("é".repeat(100)));
    assert_eq!(bench.agents.status().await.agents["claude-code"].version, "é".repeat(60));
    // A program that fails has no version
    bench.fake.script(Script::says("1.0").exits(1));
    assert_eq!(bench.agents.status().await.agents["claude-code"].version, "");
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
fn search_dirs_on_windows_adds_where_the_installers_put_them() {
    let env = SearchEnv { path: None, local_app_data: Some(OsString::from("L")), home: PathBuf::from("H"), windows: true };
    assert_eq!(
        search_dirs(&env),
        [
            Path::new("H").join(".local").join("bin"),
            Path::new("L").join("Programs").join("claude"),
            Path::new("L").join("Programs").join("codex"),
        ]
    );
    assert_eq!(search_dirs(&SearchEnv { local_app_data: None, ..env.clone() }), [Path::new("H").join(".local").join("bin")]);
    // Only a real executable counts there, never a .cmd shim (which needs a shell)
    let bench = bench();
    let shims = bench.tmp.path().join("shims");
    std::fs::create_dir(&shims).unwrap();
    std::fs::write(shims.join("claude.cmd"), "").unwrap();
    std::fs::write(shims.join("claude"), "").unwrap();
    assert_eq!(find_program("claude", std::slice::from_ref(&shims), true), None);
    std::fs::write(shims.join("claude.exe"), "").unwrap();
    assert_eq!(find_program("claude", std::slice::from_ref(&shims), true), Some(shims.join("claude.exe")));
}

// The three below start a real program: a shell script of the test's own,
// installed under the name of an agent. POSIX only by nature (a script is a
// program there; on Windows only an .exe is one, and the tests have none).
// The scripts name what they run by its full path: the PATH a program is
// given is the folders that were searched, which here is the test's own.

#[cfg(unix)]
fn real(bench: &Bench) -> CliAgents {
    CliAgents::new(bench.data.clone(), bench.switches.clone()).with_search_dirs(vec![bench.bin.clone()])
}

#[cfg(unix)]
#[tokio::test]
#[allow(clippy::await_holding_lock)] // on purpose, see `alone`
async fn a_real_program_is_given_the_prompt_on_standard_input_and_its_reply_is_read() {
    let bench = Bench::on();
    let _alone = alone();
    write_program(
        &bench.bin,
        "claude",
        r#"#!/bin/sh
if [ "$1" = "--version" ]; then echo "9.9.9 (stand-in)"; echo "more"; exit 0; fi
prompt=$(/bin/cat)
echo "a warning on standard error" >&2
printf '{"type":"result","subtype":"success","is_error":false,"result":"%s|%s|%s"}\n' "$prompt" "$(pwd -P)" "$#"
"#,
    );
    let agents = real(&bench);
    let text = agents
        .send_message(
            hi().as_array().unwrap(),
            &json!({ "provider": "claude-code" }),
            &ReplyCallbacks::default(),
            &CancellationToken::new(),
        )
        .await
        .unwrap();
    let parts: Vec<&str> = text.split('|').collect();
    assert_eq!(parts[0], "hi", "{text}");
    assert_eq!(Path::new(parts[1]), std::fs::canonicalize(bench.workspace()).unwrap());
    // Every option arrived as an argument of its own, the empty one (--tools "") included
    assert_eq!(parts[2], claude_code_args("", "", &[]).len().to_string());
    assert_eq!(agents.status().await.agents["claude-code"].version, "9.9.9 (stand-in)");
}

#[cfg(unix)]
#[tokio::test]
#[allow(clippy::await_holding_lock)] // on purpose, see `alone`
async fn a_real_program_that_fails_says_why() {
    let bench = Bench::on();
    let _alone = alone();
    write_program(&bench.bin, "codex", "#!/bin/sh\necho 'error: 401 Unauthorized' >&2\nexit 3\n");
    let agents = real(&bench);
    let result = agents
        .send_message(hi().as_array().unwrap(), &json!({ "provider": "codex-cli" }), &ReplyCallbacks::default(), &CancellationToken::new())
        .await;
    let message = failed(result);
    assert!(message.starts_with("Codex CLI: error: 401 Unauthorized"), "{message}");
    assert!(message.contains("run “codex login” in a terminal"), "{message}");
    // Without a word on standard error, the exit code is what there is to say
    write_program(&bench.bin, "codex", "#!/bin/sh\nexit 3\n");
    let result = agents
        .send_message(hi().as_array().unwrap(), &json!({ "provider": "codex-cli" }), &ReplyCallbacks::default(), &CancellationToken::new())
        .await;
    assert_eq!(failed(result), "Codex CLI: exit code 3");
}

#[cfg(unix)]
#[tokio::test]
#[allow(clippy::await_holding_lock)] // on purpose, see `alone`
async fn a_real_program_that_is_stopped_is_ended() {
    let bench = Bench::on();
    let _alone = alone();
    // `exec`: the sleep is the program itself, so ending the program ends it
    write_program(&bench.bin, "claude", "#!/bin/sh\necho $$ > pid\nexec /bin/sleep 30\n");
    let agents = Arc::new(real(&bench));
    let cancel = CancellationToken::new();
    let pending = {
        let (agents, cancel) = (agents.clone(), cancel.clone());
        tokio::spawn(async move {
            let (callbacks, _) = watching();
            agents.send_message(hi().as_array().unwrap(), &json!({ "provider": "claude-code" }), &callbacks, &cancel).await
        })
    };
    let pid_file = bench.workspace().join("pid");
    let pid = loop {
        match std::fs::read_to_string(&pid_file) {
            Ok(pid) if pid.ends_with('\n') => break pid.trim().to_owned(),
            _ => tokio::time::sleep(Duration::from_millis(10)).await,
        }
    };
    let running = || std::process::Command::new("kill").args(["-0", &pid]).stderr(std::process::Stdio::null()).status().unwrap().success();
    assert!(running());
    cancel.cancel();
    assert_eq!(pending.await.unwrap(), Err(SendError::Stopped));
    // It was asked to end, and did (well within the grace period)
    let asked = std::time::Instant::now();
    while running() {
        assert!(asked.elapsed() < Duration::from_secs(2), "the program is still running");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}
