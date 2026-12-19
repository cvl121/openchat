// Command-line agents: how a conversation becomes a prompt, what each program
// is started with, how its output is read, and the switches that guard it.
// No real program is started: spawn is replaced, and the "installed program"
// is an empty file in a folder of the test's own.

import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { EventEmitter } from 'node:events';
import { PassThrough } from 'node:stream';
import { initStorage, loadSettings, saveSettings, setCliAgents, cliAgentsState } from '../src/main/storage.js';
import {
  CLI_AGENTS,
  isCliAgent,
  promptFromMessages,
  dataAccessNote,
  attachmentForAgent,
  claudeCodeArgs,
  codexCliArgs,
  invocationFor,
  readClaudeCodeLine,
  readCodexCliLine,
  MAX_SYSTEM_ARG_CHARS,
} from '../src/shared/cliAgents.js';
import * as agents from '../src/main/cliAgents.js';
import { PROVIDERS } from '../src/shared/providers.js';
import { ASSISTANT_NAME } from '../src/shared/assistant.js';

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'openchat-agents-'));
const bin = path.join(tmp, 'bin');
const data = path.join(tmp, 'data');
fs.mkdirSync(bin);
initStorage(data);
const exe = (name) => path.join(bin, process.platform === 'win32' ? `${name}.exe` : name);
function install(name) {
  fs.writeFileSync(exe(name), '');
  if (process.platform !== 'win32') fs.chmodSync(exe(name), 0o755);
}
install('claude');
install('codex');
agents.setSearchDirs([bin]);
test.after(() => {
  agents.setSpawn(null);
  agents.setSearchDirs(null);
  fs.rmSync(tmp, { recursive: true, force: true });
});

const line = (value) => `${JSON.stringify(value)}\n`;

/**
 * A stand-in for spawn: records what it was started with, and answers with
 * `script(child, stdinText)` once the prompt has been written.
 */
function fakeSpawn(script) {
  const calls = [];
  agents.setSpawn((program, args, options) => {
    const child = new EventEmitter();
    child.stdout = new PassThrough();
    child.stderr = new PassThrough();
    child.stdin = new PassThrough();
    child.killed = false;
    child.kill = () => {
      child.killed = true;
      child.stdout.end();
      child.stderr.end();
      setImmediate(() => child.emit('close', null));
    };
    const call = { program, args, options, stdin: '', child };
    calls.push(call);
    let input = '';
    child.stdin.on('data', (chunk) => (input += chunk));
    child.stdin.on('end', () => {
      call.stdin = input;
      Promise.resolve(script(child, input)).then((code) => {
        if (child.killed || code === 'hang') return;
        child.stdout.end();
        child.stderr.end();
        setImmediate(() => child.emit('close', code ?? 0));
      });
    });
    return child;
  });
  return calls;
}

const claudeStream = (text, { usage = { input_tokens: 2, cache_creation_input_tokens: 600, cache_read_input_tokens: 10, output_tokens: 4 } } = {}) =>
  line({ type: 'system', subtype: 'init', tools: [] }) +
  text
    .match(/.{1,6}/gs)
    .map((piece) => line({ type: 'stream_event', event: { type: 'content_block_delta', delta: { type: 'text_delta', text: piece } } }))
    .join('') +
  line({ type: 'assistant', message: { content: [{ type: 'text', text }] } }) +
  line({ type: 'result', subtype: 'success', is_error: false, result: text, stop_reason: 'end_turn', usage });

// ---------------------------------------------------------------- the table

test('the agents are a table of their own, shaped like providers, and never collide with one', () => {
  for (const [id, agent] of Object.entries(CLI_AGENTS)) {
    assert.ok(!(id in PROVIDERS), `${id} is also an API provider`);
    assert.equal(agent.requiresKey, false);
    assert.ok(agent.label && agent.command && agent.signIn && /^https:\/\//.test(agent.homeURL));
    assert.ok(agent.context > 0);
  }
  assert.equal(isCliAgent('claude-code'), true);
  assert.equal(isCliAgent('codex-cli'), true);
  assert.equal(isCliAgent('claude'), false);
  assert.equal(isCliAgent('toString'), false);
  assert.equal(isCliAgent(undefined), false);
});

// --------------------------------------------------------------- the prompt

test('promptFromMessages: a first message is the prompt, the system message the system prompt', () => {
  const { system, prompt } = promptFromMessages([
    { role: 'system', content: 'You are a helpful assistant.' },
    { role: 'user', content: 'Hello there' },
  ]);
  assert.equal(system, 'You are a helpful assistant.');
  assert.equal(prompt, 'Hello there');
});

test('promptFromMessages: earlier turns are given as context, the latest message as the request', () => {
  const { prompt } = promptFromMessages([
    { role: 'system', content: 'S' },
    { role: 'user', content: 'What is Flyway?' },
    { role: 'assistant', content: 'A migration tool.' },
    { role: 'system', content: 'Excerpts found: [1] ...', volatile: true },
    { role: 'user', content: 'And Sqitch?' },
  ]);
  assert.match(prompt, /<conversation>\nUser: What is Flyway\?\n\nAssistant: A migration tool\.\n\n\[Note from the app\]\nExcerpts found: \[1\] \.\.\.\n<\/conversation>/);
  assert.ok(prompt.endsWith('Latest message from the user:\n\nAnd Sqitch?'));
  assert.ok(!prompt.includes('volatile'));
});

test('promptFromMessages: a reply to be continued follows the request; attachments are named, not sent', () => {
  const { prompt } = promptFromMessages([
    { role: 'user', content: 'Describe this', images: ['data:image/png;base64,AAAA'], files: [{ name: 'a.pdf' }] },
    { role: 'assistant', content: 'It shows a' },
  ]);
  assert.ok(prompt.startsWith('Describe this\n[1 image and 1 file attached in the app; attachments are not passed to command-line agents]'));
  assert.ok(prompt.endsWith('Your reply so far, to be continued from where it stops:\nIt shows a'));
  assert.ok(!prompt.includes('base64'));
});

test('promptFromMessages: several leading system messages join; nothing from the user is still a prompt', () => {
  const { system, prompt } = promptFromMessages([
    { role: 'system', content: 'One' },
    { role: 'system', content: 'Two' },
    { role: 'assistant', content: 'Hello.' },
  ]);
  assert.equal(system, 'One\n\nTwo');
  assert.equal(prompt, 'Assistant: Hello.');
});

test('attachmentForAgent: a file the program may read is named by where it is, one it may not by what it was called', () => {
  const picture = { file: 'a1b2-photo.png', name: 'photo.png', kind: 'image', mime: 'image/png' };
  assert.deepEqual(attachmentForAgent(picture, true), { kind: 'file', name: 'uploads/a1b2-photo.png' });
  assert.deepEqual(attachmentForAgent(picture, false), { kind: 'file', name: 'photo.png (not readable from here)' });
});

// ------------------------------------------------------------- the options

test('claudeCodeArgs: no tools unless folders are named, then only the reading ones, inside those folders', () => {
  const plain = claudeCodeArgs({ system: 'Be brief', model: 'sonnet' });
  assert.deepEqual(plain.slice(0, 5), ['-p', '--output-format', 'stream-json', '--include-partial-messages', '--verbose']);
  assert.equal(plain[plain.indexOf('--tools') + 1], '');
  assert.ok(!plain.includes('--add-dir'));
  assert.equal(plain[plain.indexOf('--system-prompt') + 1], 'Be brief');
  assert.equal(plain[plain.indexOf('--model') + 1], 'sonnet');

  const reading = claudeCodeArgs({ readDirs: ['/data/documents', '/data/chats/Assistant'] });
  assert.equal(reading[reading.indexOf('--tools') + 1], 'Read,Glob,Grep');
  assert.deepEqual(reading.slice(reading.indexOf('--add-dir') + 1, reading.indexOf('--add-dir') + 3), ['/data/documents', '/data/chats/Assistant']);
  assert.ok(!reading.includes('--model') && !reading.includes('--system-prompt'));
});

test('claudeCodeArgs: always restricted, never asking, never widened', () => {
  for (const args of [claudeCodeArgs(), claudeCodeArgs({ readDirs: ['/x'] })]) {
    for (const flag of ['--restricted', '--safe-mode', '--strict-mcp-config', '--no-session-persistence', '--disable-slash-commands']) {
      assert.ok(args.includes(flag), flag);
    }
    assert.equal(args[args.indexOf('--permission-prompts') + 1], 'none');
    const joined = args.join(' ');
    assert.doesNotMatch(joined, /dangerously|bypassPermissions|acceptEdits|Bash|Write|Edit|--bare/);
  }
});

test('codexCliArgs: exec, read-only, nothing saved, the prompt from standard input', () => {
  const args = codexCliArgs({ model: 'gpt-x', cwd: '/data/agent-workspace' });
  assert.deepEqual(args, ['exec', '--json', '--skip-git-repo-check', '--sandbox', 'read-only', '--ephemeral', '-C', '/data/agent-workspace', '-m', 'gpt-x', '-']);
  assert.deepEqual(codexCliArgs(), ['exec', '--json', '--skip-git-repo-check', '--sandbox', 'read-only', '--ephemeral', '-']);
  assert.doesNotMatch(codexCliArgs().join(' '), /danger|workspace-write|approve/);
});

// -------------------------------------------------------------- the streams

test('readClaudeCodeLine: text and thinking as they come, usage and the whole reply at the end', () => {
  const delta = (d) => JSON.stringify({ type: 'stream_event', event: { type: 'content_block_delta', delta: d } });
  assert.deepEqual(readClaudeCodeLine(delta({ type: 'text_delta', text: 'po' })), [{ text: 'po' }]);
  assert.deepEqual(readClaudeCodeLine(delta({ type: 'thinking_delta', thinking: 'hm' })), [{ reasoning: 'hm' }]);
  assert.deepEqual(readClaudeCodeLine(JSON.stringify({ type: 'stream_event', event: { type: 'message_stop' } })), []);
  assert.deepEqual(readClaudeCodeLine(JSON.stringify({ type: 'system', subtype: 'init' })), []);
  assert.deepEqual(readClaudeCodeLine(JSON.stringify({ type: 'assistant', message: { content: [{ type: 'text', text: 'pong' }] } })), []);
  assert.deepEqual(
    readClaudeCodeLine(
      JSON.stringify({
        type: 'result',
        subtype: 'success',
        is_error: false,
        result: 'pong',
        usage: { input_tokens: 2, cache_creation_input_tokens: 602, cache_read_input_tokens: 0, output_tokens: 4 },
      })
    ),
    [{ usage: { inTokens: 604, outTokens: 4 } }, { final: 'pong' }]
  );
  assert.deepEqual(readClaudeCodeLine(JSON.stringify({ type: 'result', subtype: 'success', result: 'cut', stop_reason: 'max_tokens' })), [
    { finishReason: 'length' },
    { final: 'cut' },
  ]);
});

test('readClaudeCodeLine: an error result is an error, and noise is nothing', () => {
  assert.deepEqual(readClaudeCodeLine(JSON.stringify({ type: 'result', subtype: 'success', is_error: true, result: 'Invalid API key · Please run /login' })), [
    { error: 'Invalid API key · Please run /login' },
  ]);
  assert.deepEqual(readClaudeCodeLine(JSON.stringify({ type: 'result', subtype: 'error_max_turns' })), [{ error: 'Claude Code stopped: error_max_turns' }]);
  assert.deepEqual(readClaudeCodeLine(''), []);
  assert.deepEqual(readClaudeCodeLine('warning: something on stdout'), []);
  assert.deepEqual(readClaudeCodeLine('{"type":"stream_event","event":'), []);
});

test('readCodexCliLine: the documented events', () => {
  assert.deepEqual(readCodexCliLine('{"type":"thread.started","thread_id":"0199a213"}'), []);
  assert.deepEqual(readCodexCliLine('{"type":"turn.started"}'), []);
  assert.deepEqual(readCodexCliLine('{"type":"item.started","item":{"id":"item_1","type":"command_execution","command":"bash -lc ls","status":"in_progress"}}'), []);
  assert.deepEqual(readCodexCliLine('{"type":"item.completed","item":{"id":"item_3","type":"agent_message","text":"Repo contains docs."}}'), [
    { text: 'Repo contains docs.', whole: true },
  ]);
  assert.deepEqual(readCodexCliLine('{"type":"item.completed","item":{"id":"item_2","type":"reasoning","text":"Looking"}}'), [{ reasoning: 'Looking\n' }]);
  assert.deepEqual(
    readCodexCliLine('{"type":"turn.completed","usage":{"input_tokens":24763,"cached_input_tokens":24448,"output_tokens":122,"reasoning_output_tokens":0}}'),
    [{ usage: { inTokens: 24763, outTokens: 122 } }, { completed: true }]
  );
  assert.deepEqual(readCodexCliLine('{"type":"turn.failed","error":{"message":"usage limit reached"}}'), [{ error: 'usage limit reached' }]);
  assert.deepEqual(readCodexCliLine('{"type":"error","message":"not logged in"}'), [{ error: 'not logged in' }]);
});

// ------------------------------------------------------------- the switches

test('the switches are off at first, and a save from the page cannot turn them on', () => {
  assert.deepEqual(loadSettings().cliAgents, { enabled: false, dataAccess: false });
  const fromPage = loadSettings();
  fromPage.cliAgents = { enabled: true, dataAccess: true };
  fromPage.activeAPI = 'claude-code';
  saveSettings(fromPage);
  const after = loadSettings();
  assert.deepEqual(after.cliAgents, { enabled: false, dataAccess: false });
  // ...and with the agents off, an agent is not a provider the app starts on
  assert.equal(after.activeAPI, 'openrouter');
  assert.deepEqual(cliAgentsState(), { enabled: false, dataAccess: false });
});

test('configure: switching on asks the user each time, switching off never does', async () => {
  const asked = [];
  const confirm = (answer) => async (what) => {
    asked.push(what);
    return answer;
  };
  assert.deepEqual(await agents.configure({ enabled: true }, { confirm: confirm(false) }), { enabled: false, dataAccess: false });
  assert.deepEqual(asked, ['enable']);
  assert.deepEqual(loadSettings().cliAgents, { enabled: false, dataAccess: false });

  assert.deepEqual(await agents.configure({ enabled: true }, { confirm: confirm(true) }), { enabled: true, dataAccess: false });
  assert.deepEqual(loadSettings().cliAgents, { enabled: true, dataAccess: false });

  // Data access is its own question; "no" leaves the agents on and the data closed
  asked.length = 0;
  assert.deepEqual(await agents.configure({ enabled: true, dataAccess: true }, { confirm: confirm(false) }), { enabled: true, dataAccess: false });
  assert.deepEqual(asked, ['dataAccess']);
  assert.deepEqual(await agents.configure({ enabled: true, dataAccess: true }, { confirm: confirm(true) }), { enabled: true, dataAccess: true });

  // A page save keeps what the user confirmed, whatever it sends
  const fromPage = loadSettings();
  fromPage.cliAgents = { enabled: false, dataAccess: false };
  fromPage.activeAPI = 'claude-code';
  saveSettings(fromPage);
  assert.deepEqual(loadSettings().cliAgents, { enabled: true, dataAccess: true });
  assert.equal(loadSettings().activeAPI, 'claude-code');

  // Off: no question, data access goes with it, and the provider falls back
  asked.length = 0;
  assert.deepEqual(await agents.configure({ enabled: false, dataAccess: true }, { confirm: confirm(true) }), { enabled: false, dataAccess: false });
  assert.deepEqual(asked, []);
  assert.equal(loadSettings().activeAPI, 'openrouter');
});

// ------------------------------------------------------------ the programs

test('findProgram: looks in the given folders for the program by name', () => {
  assert.equal(agents.findProgram('claude'), exe('claude'));
  assert.equal(agents.findProgram('claude', [path.join(tmp, 'nowhere')]), null);
  assert.equal(agents.findProgram('not-installed'), null);
  // A folder with the program's name is not the program
  fs.mkdirSync(path.join(tmp, 'other', process.platform === 'win32' ? 'claude.exe' : 'claude'), { recursive: true });
  assert.equal(agents.findProgram('claude', [path.join(tmp, 'other')]), null);
});

test('searchDirs: PATH first, then the places these programs install to, each once', () => {
  agents.setSearchDirs(null);
  try {
    const dirs = agents.searchDirs({ PATH: ['/usr/bin', '/opt/homebrew/bin'].join(path.delimiter) }, '/home/u', 'linux');
    assert.deepEqual(dirs.slice(0, 2), ['/usr/bin', '/opt/homebrew/bin']);
    assert.ok(dirs.includes(path.join('/home/u', '.local', 'bin')));
    assert.equal(dirs.filter((d) => d === '/opt/homebrew/bin').length, 1);
  } finally {
    agents.setSearchDirs([bin]);
  }
});

test('sendMessage: refuses while the agents are off, and says when the program is missing', async () => {
  setCliAgents({ enabled: false });
  const calls = fakeSpawn(() => 0);
  await assert.rejects(agents.sendMessage([{ role: 'user', content: 'hi' }], { provider: 'claude-code' }), /switched off/);
  await assert.rejects(agents.sendMessage([{ role: 'user', content: 'hi' }], { provider: 'openai' }), /Not a command-line agent/);
  setCliAgents({ enabled: true });
  agents.setSearchDirs([path.join(tmp, 'nowhere')]);
  try {
    await assert.rejects(agents.sendMessage([{ role: 'user', content: 'hi' }], { provider: 'codex-cli' }), /Codex CLI was not found/);
  } finally {
    agents.setSearchDirs([bin]);
  }
  assert.equal(calls.length, 0);
});

test('sendMessage (Claude Code): streams the reply, passes the conversation on standard input, reports usage', async () => {
  setCliAgents({ enabled: true });
  const calls = fakeSpawn((child) => {
    child.stdout.write(claudeStream('Flyway, as decided.'));
  });
  const chunks = [];
  let usage = null;
  const text = await agents.sendMessage(
    [
      { role: 'system', content: 'You are a helpful assistant.' },
      { role: 'user', content: 'Which tool?' },
      { role: 'assistant', content: 'Flyway.' },
      { role: 'user', content: 'Are you sure?' },
    ],
    { provider: 'claude-code', model: 'sonnet', apiKey: 'must-not-be-used' },
    (chunk) => chunks.push(chunk),
    { onUsage: (u) => (usage = u) }
  );
  assert.equal(text, 'Flyway, as decided.');
  assert.equal(chunks.join(''), 'Flyway, as decided.');
  assert.ok(chunks.length > 1, 'the reply arrived in pieces');
  assert.deepEqual(usage, { inTokens: 612, outTokens: 4 });

  const [call] = calls;
  assert.equal(call.program, exe('claude'));
  assert.equal(call.options.shell, false);
  assert.equal(call.options.cwd, path.join(data, 'agent-workspace'));
  assert.ok(fs.statSync(call.options.cwd).isDirectory());
  assert.equal(call.args[call.args.indexOf('--system-prompt') + 1], 'You are a helpful assistant.');
  assert.equal(call.args[call.args.indexOf('--tools') + 1], '');
  assert.ok(!call.args.includes('--add-dir'));
  // The conversation is the prompt; no key and no message text travels as an argument
  assert.match(call.stdin, /User: Which tool\?\n\nAssistant: Flyway\./);
  assert.ok(call.stdin.endsWith('Are you sure?'));
  assert.ok(!call.args.join(' ').includes('Are you sure'));
  assert.ok(!JSON.stringify(call.args).includes('must-not-be-used'));
  // The folder the program is in is on its PATH (the variable is spelled Path on Windows)
  const pathVar = Object.keys(call.options.env).find((key) => key.toUpperCase() === 'PATH');
  assert.ok(call.options.env[pathVar].split(path.delimiter).includes(bin));
});

test('sendMessage (Claude Code): with data access it may read the documents, the conversations and their attachments, and is told where they are', async () => {
  fs.mkdirSync(path.join(data, 'documents'), { recursive: true });
  fs.mkdirSync(path.join(data, 'chats', ASSISTANT_NAME), { recursive: true });
  setCliAgents({ enabled: true, dataAccess: true });
  const calls = fakeSpawn((child) => {
    child.stdout.write(claudeStream('ok'));
  });
  await agents.sendMessage([{ role: 'system', content: 'S' }, { role: 'user', content: 'hi' }], { provider: 'claude-code' }, null);
  const { args } = calls[0];
  const dirs = [path.join(data, 'documents'), path.join(data, 'chats', ASSISTANT_NAME), path.join(data, 'uploads')];
  assert.equal(args[args.indexOf('--tools') + 1], 'Read,Glob,Grep');
  // Exactly these three: the option after the last of them is the next flag
  assert.deepEqual(args.slice(args.indexOf('--add-dir') + 1, args.indexOf('--add-dir') + 4), dirs);
  assert.equal(args[args.indexOf('--add-dir') + 4], '--restricted');
  // The settings (and with them the API keys) are in user/: never handed over
  assert.ok(fs.existsSync(path.join(data, 'user')));
  assert.ok(!args.some((arg) => arg === path.join(data, 'user') || arg === data));
  const system = args[args.indexOf('--system-prompt') + 1];
  assert.ok(system.startsWith('S\n\nYou may read (never change)'));
  for (const dir of dirs) assert.ok(system.includes(dir));
  assert.equal(dataAccessNote([]), '');
  setCliAgents({ enabled: true, dataAccess: false });
});

test('sendMessage (Claude Code): a long system prompt travels in the prompt, not as an argument', async () => {
  const calls = fakeSpawn((child) => {
    child.stdout.write(claudeStream('ok'));
  });
  const long = 'x'.repeat(MAX_SYSTEM_ARG_CHARS + 1);
  await agents.sendMessage([{ role: 'system', content: long }, { role: 'user', content: 'hi' }], { provider: 'claude-code' }, null);
  assert.ok(!calls[0].args.includes('--system-prompt'));
  assert.ok(calls[0].stdin.startsWith(`[Instructions for this conversation]\n${long}\n\nhi`));
});

test('sendMessage (Claude Code): a reply that was not streamed is still delivered, once', async () => {
  fakeSpawn((child) => {
    child.stdout.write(line({ type: 'result', subtype: 'success', is_error: false, result: 'whole reply' }));
  });
  const chunks = [];
  assert.equal(await agents.sendMessage([{ role: 'user', content: 'hi' }], { provider: 'claude-code' }, (c) => chunks.push(c)), 'whole reply');
  assert.deepEqual(chunks, ['whole reply']);
});

test('sendMessage (Codex CLI): whole messages, the system prompt leading the prompt, usage', async () => {
  const calls = fakeSpawn((child) => {
    child.stdout.write(
      line({ type: 'thread.started', thread_id: 't1' }) +
        line({ type: 'turn.started' }) +
        line({ type: 'item.completed', item: { id: 'i1', type: 'reasoning', text: 'Thinking it over' } }) +
        line({ type: 'item.completed', item: { id: 'i2', type: 'agent_message', text: 'First part.' } }) +
        line({ type: 'item.completed', item: { id: 'i3', type: 'agent_message', text: 'Second part.' } }) +
        line({ type: 'turn.completed', usage: { input_tokens: 100, cached_input_tokens: 80, output_tokens: 9, reasoning_output_tokens: 0 } })
    );
  });
  const chunks = [];
  const thinking = [];
  let usage = null;
  const text = await agents.sendMessage(
    [{ role: 'system', content: 'Be brief.' }, { role: 'user', content: 'Explain' }],
    { provider: 'codex-cli', model: '' },
    (c) => chunks.push(c),
    { onReasoning: (r) => thinking.push(r), onUsage: (u) => (usage = u) }
  );
  assert.equal(text, 'First part.\n\nSecond part.');
  assert.deepEqual(chunks, ['First part.', '\n\nSecond part.']);
  assert.deepEqual(thinking, ['Thinking it over\n']);
  assert.deepEqual(usage, { inTokens: 100, outTokens: 9 });
  const [call] = calls;
  assert.equal(call.program, exe('codex'));
  assert.deepEqual(call.args, ['exec', '--json', '--skip-git-repo-check', '--sandbox', 'read-only', '--ephemeral', '-C', path.join(data, 'agent-workspace'), '-']);
  assert.equal(call.stdin, '[Instructions for this conversation]\nBe brief.\n\nExplain');
});

test('sendMessage: what the program reports as an error reaches the user, with how to sign in when that is the trouble', async () => {
  fakeSpawn((child) => {
    child.stdout.write(line({ type: 'result', subtype: 'success', is_error: true, result: 'Invalid API key · Please run /login' }));
    return 1;
  });
  await assert.rejects(agents.sendMessage([{ role: 'user', content: 'hi' }], { provider: 'claude-code' }, null), (err) => {
    assert.match(err.message, /^Claude Code: Invalid API key · Please run \/login/);
    assert.match(err.message, /run “claude” in a terminal/);
    return true;
  });
  fakeSpawn((child) => {
    child.stderr.write('error: unexpected argument --ephemeral\n');
    return 2;
  });
  await assert.rejects(agents.sendMessage([{ role: 'user', content: 'hi' }], { provider: 'codex-cli' }, null), /^Error: Codex CLI: error: unexpected argument --ephemeral$/);
  fakeSpawn(() => 0);
  await assert.rejects(agents.sendMessage([{ role: 'user', content: 'hi' }], { provider: 'codex-cli' }, null), /Codex CLI: the program ended without a reply/);
});

test('sendMessage: stopping kills the program and is not a failure of its own', async () => {
  const calls = fakeSpawn((child) => {
    child.stdout.write(line({ type: 'stream_event', event: { type: 'content_block_delta', delta: { type: 'text_delta', text: 'partial' } } }));
    return 'hang';
  });
  const controller = new AbortController();
  const chunks = [];
  const pending = agents.sendMessage([{ role: 'user', content: 'hi' }], { provider: 'claude-code' }, (c) => {
    chunks.push(c);
    controller.abort();
  }, { signal: controller.signal });
  await assert.rejects(pending, { name: 'AbortError' });
  assert.deepEqual(chunks, ['partial']);
  assert.equal(calls[0].child.killed, true);

  const already = new AbortController();
  already.abort();
  await assert.rejects(agents.sendMessage([{ role: 'user', content: 'hi' }], { provider: 'claude-code' }, null, { signal: already.signal }), { name: 'AbortError' });
});

test('listModels and testConnection answer like a provider', async () => {
  assert.deepEqual(agents.listModels({ provider: 'claude-code' }), [{ id: 'sonnet' }, { id: 'opus' }, { id: 'haiku' }]);
  assert.deepEqual(agents.listModels({ provider: 'codex-cli' }), []);
  fakeSpawn((child) => {
    child.stdout.write(claudeStream('ok'));
  });
  const result = await agents.testConnection({ provider: 'claude-code' });
  assert.equal(result.ok, true);
  assert.equal(result.sample, 'ok');
  assert.ok(result.latencyMs >= 0);
});

test('status: the switches, and each program found or not', async () => {
  // The stand-in programs are empty files: no version comes back, which must not be an error
  const status = await agents.status();
  assert.equal(status.enabled, true);
  assert.equal(status.dataAccess, false);
  assert.deepEqual(Object.keys(status.agents).sort(), ['claude-code', 'codex-cli']);
  assert.equal(status.agents['claude-code'].found, true);
  assert.equal(status.agents['claude-code'].path, exe('claude'));
  assert.equal(status.agents['claude-code'].version, '');
});

test('sendMessage (Codex CLI): an error the program recovered from does not cost the reply; one it did not is reported', async () => {
  const reconnecting = line({ type: 'error', message: 'Reconnecting... 1/5 (stream disconnected before completion)' });
  const answer = line({ type: 'item.completed', item: { type: 'agent_message', text: 'The full answer.' } });
  const ask = () => agents.sendMessage([{ role: 'user', content: 'hi' }], { provider: 'codex-cli', model: '' }, () => {});
  fakeSpawn((child) => {
    child.stdout.write(reconnecting + answer + line({ type: 'turn.completed', usage: { input_tokens: 1, output_tokens: 1 } }));
  });
  assert.equal(await ask(), 'The full answer.');
  // The turn never completed
  fakeSpawn((child) => {
    child.stdout.write(answer + reconnecting);
    return 1;
  });
  await assert.rejects(ask(), /Reconnecting/);
  // It completed with nothing to show for it: the error is the explanation
  fakeSpawn((child) => {
    child.stdout.write(reconnecting + line({ type: 'turn.completed' }));
  });
  await assert.rejects(ask(), /Reconnecting/);
});

test('sendMessage: a stopped request is over at once, even when the program does not exit', async () => {
  const signals = [];
  const chunks = [];
  const calls = fakeSpawn(() => 'hang');
  const controller = new AbortController();
  const pending = agents.sendMessage([{ role: 'user', content: 'hi' }], { provider: 'claude-code' }, (c) => chunks.push(c), { signal: controller.signal });
  calls[0].child.kill = (name) => signals.push(name); // deaf to it
  controller.abort();
  await assert.rejects(pending, { name: 'AbortError' });
  assert.deepEqual(signals, ['SIGTERM']);
  // What it still says is nobody's reply
  calls[0].child.stdout.write(claudeStream('too late'));
  await new Promise((resolve) => setTimeout(resolve, 20));
  assert.deepEqual(chunks, []);
  // And it is not left running
  await new Promise((resolve) => setTimeout(resolve, 3100));
  assert.deepEqual(signals, ['SIGTERM', 'SIGKILL']);
});

test('promptFromMessages & invocationFor: volatile system stays inline and leading-dash system routes via stdin', () => {
  const { system, prompt } = promptFromMessages([
    { role: 'system', content: 'Base system' },
    { role: 'system', content: 'Recalled excerpt', volatile: true },
    { role: 'user', content: 'Question' },
  ]);
  assert.equal(system, 'Base system');
  assert.match(prompt, /\[Note from the app\]\nRecalled excerpt/);

  const inv = invocationFor('claude-code', {
    messages: [
      { role: 'system', content: '- Be brief' },
      { role: 'user', content: 'Hi' },
    ],
  });
  assert.ok(!inv.args.includes('--system-prompt'), 'leading-dash system prompt must not be passed as an option value');
  assert.match(inv.prompt, /\[Instructions for this conversation\]\n- Be brief/);
});

test('sendMessage: rejects invalid model names, non-zero exit after partial output, and separates multi-turn text', async () => {
  await assert.rejects(
    agents.sendMessage([{ role: 'user', content: 'hi' }], { provider: 'claude-code', model: '--dangerously-skip-permissions' }, () => {}),
    /invalid model name/
  );

  // Crash after partial text must reject instead of resolving a truncated reply
  fakeSpawn((child) => {
    child.stdout.write(line({ type: 'stream_event', event: { type: 'content_block_delta', delta: { type: 'text_delta', text: 'Half' } } }));
    child.stderr.write('boom');
    return 1;
  });
  await assert.rejects(agents.sendMessage([{ role: 'user', content: 'hi' }], { provider: 'claude-code' }, () => {}), /boom/);

  // Multi-turn Claude Code text blocks (separated by content_block_start) get a blank line between them
  fakeSpawn((child) => {
    child.stdout.write(
      line({ type: 'stream_event', event: { type: 'content_block_start', content_block: { type: 'text' } } }) +
        line({ type: 'stream_event', event: { type: 'content_block_delta', delta: { type: 'text_delta', text: 'First.' } } }) +
        line({ type: 'stream_event', event: { type: 'content_block_start', content_block: { type: 'text' } } }) +
        line({ type: 'stream_event', event: { type: 'content_block_delta', delta: { type: 'text_delta', text: 'Second.' } } }) +
        line({ type: 'result', subtype: 'success', is_error: false, result: 'First.\n\nSecond.' })
    );
  });
  assert.equal(await agents.sendMessage([{ role: 'user', content: 'hi' }], { provider: 'claude-code' }, () => {}), 'First.\n\nSecond.');
});

test('configure: serialized so concurrent disable cannot be overwritten by an earlier pending confirm', async () => {
  // Start enabled, dataAccess off
  await agents.configure({ enabled: true, dataAccess: false }, { confirm: async () => true });
  let releaseConfirm;
  const firstConfirm = new Promise((resolve) => {
    releaseConfirm = resolve;
  });
  const asked = [];
  const enableData = agents.configure(
    { enabled: true, dataAccess: true },
    {
      confirm: async (what) => {
        asked.push(what);
        return firstConfirm;
      },
    }
  );
  // Queue a disable while the first call is waiting on confirm
  const disable = agents.configure({ enabled: false }, { confirm: async () => true });
  releaseConfirm(true);
  await enableData;
  const finalState = await disable;
  assert.deepEqual(finalState, { enabled: false, dataAccess: false });
  assert.deepEqual(loadSettings().cliAgents, { enabled: false, dataAccess: false });
  assert.deepEqual(asked, ['dataAccess']);
  // Restore enabled: true for any trailing cleanup
  await agents.configure({ enabled: true, dataAccess: false }, { confirm: async () => true });
});
