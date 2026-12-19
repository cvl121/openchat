// End-to-end harness: starts the real app (this checkout's debug build, made
// with the `e2e` feature) on a data folder of its own and drives its window.
// No test-only dependency: Node brings sockets, fetch and an HTTP server for
// the stand-in provider.
//
// The way in is src-tauri/src/e2e.rs: a loopback port the app opens only in
// a build made with `--features e2e` (`npm run test:e2e` makes one), which
// runs JavaScript in the window. The webview has no remote debugging protocol
// on every platform, so the pointer and the keyboard are the events the page
// would get from them, dispatched in the page. What cannot be driven this way
// is a native dialog (file picker, folder picker); tests hand the app a
// picked path directly, see pickPath().

// Functions handed to evaluate() and waitFor() run in the app's window
/* global document, window, PointerEvent, KeyboardEvent */

import { spawn } from 'node:child_process';
import fs from 'node:fs';
import http from 'node:http';
import net from 'node:net';
import os from 'node:os';
import path from 'node:path';
import url from 'node:url';

export const APP_DIR = path.resolve(path.dirname(url.fileURLToPath(import.meta.url)), '..', '..');
const APP_BINARY = path.join(APP_DIR, 'src-tauri', 'target', 'debug', process.platform === 'win32' ? 'openchat.exe' : 'openchat');

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

/** A fresh, empty data folder. `seed(dir)` may put files in before the app starts. */
export function makeDataFolder(seed) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'openchat-e2e-'));
  // Past the first-run wizard: it covers the window and is not what these tests are about
  fs.mkdirSync(path.join(dir, 'user'), { recursive: true });
  fs.writeFileSync(path.join(dir, 'user', 'settings.json'), JSON.stringify({ onboardingComplete: true }));
  seed?.(dir);
  return dir;
}

/**
 * A stand-in for an OpenAI-compatible provider. `requests` collects the chat
 * request bodies; `reply` is the text the next streamed answer carries, and
 * `finishReason` why it says it stopped.
 */
export async function startProvider() {
  const provider = { requests: [], reply: 'Mock reply.', finishReason: 'stop' };
  const server = http.createServer((request, response) => {
    let body = '';
    request.on('data', (chunk) => (body += chunk));
    request.on('end', () => {
      if (request.url.endsWith('/models')) {
        response.writeHead(200, { 'Content-Type': 'application/json' });
        response.end(JSON.stringify({ data: [{ id: 'mock-model' }] }));
        return;
      }
      const parsed = JSON.parse(body || '{}');
      if (!parsed.stream) {
        // One-shot requests (the automatic title)
        response.writeHead(200, { 'Content-Type': 'application/json' });
        response.end(JSON.stringify({ choices: [{ message: { content: 'Mock title' }, finish_reason: 'stop' }] }));
        return;
      }
      provider.requests.push(parsed);
      response.writeHead(200, { 'Content-Type': 'text/event-stream' });
      response.write(`data: ${JSON.stringify({ choices: [{ delta: { content: provider.reply } }] })}\n\n`);
      response.write(`data: ${JSON.stringify({ choices: [{ delta: {}, finish_reason: provider.finishReason }] })}\n\n`);
      response.end('data: [DONE]\n\n');
    });
  });
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  provider.url = `http://127.0.0.1:${server.address().port}/v1`;
  provider.close = () => new Promise((resolve) => server.close(resolve));
  return provider;
}

/**
 * Stand-ins for the command-line agents, as programs in a folder of their own:
 * `claude` and `codex` scripts that answer in the real programs' stream
 * formats and write down how they were started (`calls()`). Put `dir` first
 * on the app's PATH (launchApp's `env`) and the app finds them as it would
 * find the real ones. POSIX only (a script with a #! line).
 */
export function makeAgentPrograms() {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'openchat-e2e-agents-'));
  const log = path.join(dir, 'calls.jsonl');
  const script = (name, version, answer) => `#!/usr/bin/env node
const fs = require('node:fs');
const args = process.argv.slice(2);
if (args[0] === '--version') {
  console.log(${JSON.stringify(version)});
  process.exit(0);
}
let input = '';
process.stdin.on('data', (chunk) => (input += chunk));
process.stdin.on('end', () => {
  fs.appendFileSync(${JSON.stringify(log)}, JSON.stringify({ program: ${JSON.stringify(name)}, args, stdin: input, cwd: process.cwd() }) + '\\n');
  const out = (value) => process.stdout.write(JSON.stringify(value) + '\\n');
  const asked = input.trim().split('\\n').pop();
  const text = /title/i.test(input) && /six words/.test(input) ? 'Stub title' : ${JSON.stringify(`${name} heard: `)} + asked;
  ${answer}
});
`;
  const claude = `
  out({ type: 'system', subtype: 'init', tools: [] });
  for (const piece of text.match(/.{1,8}/gs)) out({ type: 'stream_event', event: { type: 'content_block_delta', delta: { type: 'text_delta', text: piece } } });
  out({ type: 'result', subtype: 'success', is_error: false, result: text, stop_reason: 'end_turn', usage: { input_tokens: 5, output_tokens: 7 } });`;
  const codex = `
  out({ type: 'thread.started', thread_id: 'stub' });
  out({ type: 'turn.started' });
  out({ type: 'item.completed', item: { id: 'item_1', type: 'agent_message', text } });
  out({ type: 'turn.completed', usage: { input_tokens: 5, cached_input_tokens: 0, output_tokens: 7, reasoning_output_tokens: 0 } });`;
  fs.writeFileSync(path.join(dir, 'claude'), script('claude', '9.9.9 (Stub Claude Code)', claude), { mode: 0o755 });
  fs.writeFileSync(path.join(dir, 'codex'), script('codex', 'codex-cli 9.9.9-stub', codex), { mode: 0o755 });
  return {
    dir,
    calls: () =>
      fs.existsSync(log)
        ? fs
            .readFileSync(log, 'utf8')
            .split('\n')
            .filter(Boolean)
            .map((entry) => JSON.parse(entry))
        : [],
  };
}

/** Start the app on `dataDir` and connect to its window. `env` adds to (or replaces in) the environment the app starts with. */
export async function launchApp(dataDir, { env = {} } = {}) {
  if (!fs.existsSync(APP_BINARY)) {
    throw new Error(`No app to test at ${APP_BINARY}: run \`npm run test:e2e\`, which builds it first`);
  }
  const child = spawn(APP_BINARY, [`--user-data-dir=${dataDir}`], {
    cwd: APP_DIR,
    env: { ...process.env, ...env },
    stdio: ['ignore', 'ignore', 'pipe'],
  });
  let stderr = '';
  const port = await new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error(`The app did not open its test port:\n${stderr}`)), 30_000);
    child.stderr.on('data', (chunk) => {
      stderr += chunk;
      const found = /E2E listening on 127\.0\.0\.1:(\d+)/.exec(stderr);
      if (found) {
        clearTimeout(timer);
        resolve(Number(found[1]));
      }
    });
    child.once('exit', (code) => {
      clearTimeout(timer);
      reject(new Error(`The app exited (${code}) before it was ready:\n${stderr}`));
    });
  });

  // One JSON object per line each way; an answer carries its request's id
  const socket = net.connect(port, '127.0.0.1');
  await new Promise((resolve, reject) => {
    socket.once('connect', resolve);
    socket.once('error', () => reject(new Error('Could not connect to the app')));
  });
  let lastId = 0;
  let buffered = '';
  const pending = new Map();
  socket.setEncoding('utf8');
  socket.on('data', (chunk) => {
    buffered += chunk;
    let at;
    while ((at = buffered.indexOf('\n')) >= 0) {
      const message = JSON.parse(buffered.slice(0, at));
      buffered = buffered.slice(at + 1);
      const waiting = pending.get(message.id);
      if (!waiting) continue;
      pending.delete(message.id);
      if (message.ok) waiting.resolve(message.value);
      else waiting.reject(new Error(message.error));
    }
  });
  const closed = () => {
    for (const waiting of pending.values()) waiting.reject(new Error(`The app went away:\n${stderr}`));
    pending.clear();
  };
  socket.on('close', closed);
  socket.on('error', closed);
  const send = (op, params = {}) =>
    new Promise((resolve, reject) => {
      const id = ++lastId;
      pending.set(id, { resolve, reject });
      socket.write(`${JSON.stringify({ id, op, ...params })}\n`);
    });

  const app = {
    dataDir,
    /** The app's process id (to find its window from outside, for a screenshot). */
    pid: child.pid,

    /** Run `fn(arg)` in the window and return its (awaited, JSON-serializable) result. */
    evaluate(fn, arg) {
      return send('eval', { expression: `(${fn})(${JSON.stringify(arg ?? null)})` });
    },

    /** Wait until `fn(arg)` returns something truthy in the window, and return it. */
    async waitFor(fn, arg, { timeout = 15_000, what = String(fn), between = null } = {}) {
      const deadline = Date.now() + timeout;
      for (;;) {
        const value = await app.evaluate(fn, arg);
        if (value) return value;
        if (Date.now() > deadline) throw new Error(`Timed out waiting for: ${what}`);
        // `between` acts on the app after a failed check, before the next one
        if (between) await between();
        else await sleep(100);
      }
    },

    /** Click the first element matching `selector` (optionally: whose text contains `text`). */
    async click(selector, text = null) {
      await app.waitFor(
        ({ selector, text }) => {
          const element = [...document.querySelectorAll(selector)].find((el) => text === null || el.textContent.includes(text));
          if (!element) return false;
          element.click();
          return true;
        },
        { selector, text },
        { what: `${selector}${text ? ` with "${text}"` : ''}` }
      );
    },

    /** Rest the pointer on the first element matching `selector`: it leaves what it was on, and arrives. */
    async hover(selector) {
      await app.waitFor(
        (wanted) => {
          const element = document.querySelector(wanted);
          if (!element) return false;
          element.scrollIntoView({ block: 'center' });
          const rect = element.getBoundingClientRect();
          const at = { clientX: rect.left + rect.width / 2, clientY: rect.top + rect.height / 2, bubbles: true, pointerType: 'mouse' };
          const before = window.__e2eHovered;
          if (before?.isConnected) before.dispatchEvent(new PointerEvent('pointerout', { ...at, relatedTarget: element }));
          window.__e2eHovered = element;
          element.dispatchEvent(new PointerEvent('pointerover', { ...at, relatedTarget: before ?? null }));
          element.dispatchEvent(new PointerEvent('pointermove', at));
          return true;
        },
        selector,
        { what: selector }
      );
    },

    /** Type into whatever has focus, as the keyboard would. */
    async type(text) {
      await app.evaluate((typed) => document.execCommand('insertText', false, typed), text);
    },

    async press(key) {
      await app.evaluate((pressed) => {
        const codes = { Enter: 13, Escape: 27 };
        const target = document.activeElement ?? document.body;
        const event = { key: pressed, code: pressed, keyCode: codes[pressed], which: codes[pressed], bubbles: true, cancelable: true };
        target.dispatchEvent(new KeyboardEvent('keydown', event));
        target.dispatchEvent(new KeyboardEvent('keyup', event));
      }, key);
    },

    /** Type a message into the chat input and send it. */
    async sendMessage(text) {
      // The chat view can be drawn again at any moment (a title arriving for
      // the conversation before, the sidebar refreshing), which replaces the
      // input: type until the text is seen in the input that is there now
      await app.waitFor(
        async (wanted) => {
          const input = document.querySelector('#chat-input');
          if (!input) return false;
          if (input.value === wanted && document.activeElement === input) return true;
          input.focus();
          input.value = '';
          return false;
        },
        text,
        { what: 'the chat input to be ready', between: () => app.type(text) }
      );
      await app.press('Enter');
    },

    /**
     * Hand the app a path as the user would by choosing it in a file dialog:
     * the app accepts a path from the page only when the user picked it, and
     * the test port marks this one as picked. Returns the path.
     */
    pickPath(file) {
      return send('mint', { path: file });
    },

    /** Point the app at the stand-in provider (Settings → API, done directly). */
    async useProvider(provider) {
      await app.evaluate(async (base) => {
        const { state, saveSettingsNow } = await import('./js/state.js');
        const s = state.settings;
        s.activeAPI = 'openai';
        s.apiKeys.openai = 'e2e-key';
        s.models.openai = 'mock-model';
        s.baseURLs.openai = base;
        await saveSettingsNow();
      }, provider.url);
    },

    /** Quit the app the way the menu's Quit does: the page writes what it has pending, then the app leaves. */
    async close() {
      const exited = new Promise((resolve) => (child.exitCode === null ? child.once('exit', resolve) : resolve()));
      send('quit').catch(() => {});
      const timer = setTimeout(() => child.kill('SIGKILL'), 8000);
      await exited;
      clearTimeout(timer);
      socket.destroy();
    },
  };

  // The sidebar is in index.html from the first paint; the app is ready when
  // its settings are loaded and the chat view is drawn
  await app.waitFor(
    async () => {
      if (!window.tavern || !document.querySelector('#chat-input')) return false;
      return !!(await import('./js/state.js')).state.settings;
    },
    null,
    { what: 'the app to finish loading' }
  );
  return app;
}
