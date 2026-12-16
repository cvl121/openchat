// End-to-end harness: starts the real app (Electron, this checkout) on a data
// folder of its own and drives its window over the Chrome DevTools Protocol.
// No test-only dependency: Electron is already here, and Node brings fetch,
// WebSocket and an HTTP server for the stand-in provider.
//
// The app under test is the app as shipped: nothing in src/ knows about these
// tests. What cannot be driven this way is a native dialog (file picker,
// folder picker); tests hand the app a picked path the way a drop does, see
// pickPath().

// Functions handed to evaluate() and waitFor() run in the app's window
/* global document, window */

import { spawn } from 'node:child_process';
import fs from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';
import url from 'node:url';
import electronPath from 'electron';

export const APP_DIR = path.resolve(path.dirname(url.fileURLToPath(import.meta.url)), '..', '..');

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
  const child = spawn(electronPath, [APP_DIR, `--user-data-dir=${dataDir}`, '--remote-debugging-port=0'], {
    cwd: APP_DIR,
    env: { ...process.env, ...env },
    stdio: ['ignore', 'ignore', 'pipe'],
  });
  let stderr = '';
  const port = await new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error(`The app did not open a debugging port:\n${stderr}`)), 30_000);
    child.stderr.on('data', (chunk) => {
      stderr += chunk;
      const found = /DevTools listening on ws:\/\/127\.0\.0\.1:(\d+)\//.exec(stderr);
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

  // The window is a "page" target once it has loaded index.html
  let target = null;
  for (let attempt = 0; attempt < 150 && !target; attempt++) {
    try {
      const targets = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
      target = targets.find((entry) => entry.type === 'page' && entry.url.endsWith('index.html')) ?? null;
    } catch {}
    if (!target) await sleep(100);
  }
  if (!target) throw new Error('The app window did not appear');

  const socket = new WebSocket(target.webSocketDebuggerUrl);
  await new Promise((resolve, reject) => {
    socket.addEventListener('open', resolve, { once: true });
    socket.addEventListener('error', () => reject(new Error('Could not connect to the app window')), { once: true });
  });
  let lastId = 0;
  const pending = new Map();
  socket.addEventListener('message', (event) => {
    const message = JSON.parse(event.data);
    const waiting = pending.get(message.id);
    if (!waiting) return;
    pending.delete(message.id);
    if (message.error) waiting.reject(new Error(message.error.message));
    else waiting.resolve(message.result);
  });
  const send = (method, params = {}) =>
    new Promise((resolve, reject) => {
      const id = ++lastId;
      pending.set(id, { resolve, reject });
      socket.send(JSON.stringify({ id, method, params }));
    });

  const app = {
    dataDir,

    /** Run `fn(arg)` in the window and return its (awaited, JSON-serializable) result. */
    async evaluate(fn, arg) {
      const expression = `(${fn})(${JSON.stringify(arg ?? null)})`;
      const result = await send('Runtime.evaluate', { expression, awaitPromise: true, returnByValue: true });
      if (result.exceptionDetails) {
        throw new Error(result.exceptionDetails.exception?.description ?? result.exceptionDetails.text);
      }
      return result.result.value;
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

    /** Rest the pointer on the middle of the first element matching `selector`. */
    async hover(selector) {
      const at = await app.waitFor(
        (wanted) => {
          const element = document.querySelector(wanted);
          if (!element) return null;
          element.scrollIntoView({ block: 'center' });
          const rect = element.getBoundingClientRect();
          return { x: rect.left + rect.width / 2, y: rect.top + rect.height / 2 };
        },
        selector,
        { what: selector }
      );
      // Two moves: the first brings the pointer in, the second is the rest that follows
      await send('Input.dispatchMouseEvent', { type: 'mouseMoved', x: at.x - 1, y: at.y });
      await send('Input.dispatchMouseEvent', { type: 'mouseMoved', x: at.x, y: at.y });
    },

    /** Type into whatever has focus, as the keyboard would. */
    async type(text) {
      await send('Input.insertText', { text });
    },

    async press(key) {
      const codes = { Enter: 13, Escape: 27 };
      const event = { key, code: key, windowsVirtualKeyCode: codes[key], nativeVirtualKeyCode: codes[key] };
      await send('Input.dispatchKeyEvent', { type: 'rawKeyDown', ...event });
      await send('Input.dispatchKeyEvent', { type: 'keyUp', ...event });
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
     * Hand the app a path the way the user would by dropping it on the
     * window: the app accepts a path from the page only when it came out of a
     * real File (a native picker or a drop), and this makes one. Returns the
     * path as the page sees it.
     */
    async pickPath(file) {
      await app.evaluate(() => {
        document.getElementById('e2e-file')?.remove();
        const input = document.createElement('input');
        input.type = 'file';
        input.id = 'e2e-file';
        input.style.display = 'none';
        document.body.append(input);
      });
      const { root } = await send('DOM.getDocument');
      const { nodeId } = await send('DOM.querySelector', { nodeId: root.nodeId, selector: '#e2e-file' });
      await send('DOM.setFileInputFiles', { nodeId, files: [file] });
      return app.evaluate(() => {
        const input = document.getElementById('e2e-file');
        const picked = window.tavern.misc.pathForFile(input.files[0]);
        input.remove();
        return picked;
      });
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

    /** Quit the app, giving it the chance to write what it has pending. */
    async close() {
      try {
        await app.evaluate(async () => {
          const { saveSettingsNow } = await import('./js/state.js');
          await saveSettingsNow();
        });
      } catch {}
      try {
        socket.close();
      } catch {}
      if (child.exitCode === null) {
        const exited = new Promise((resolve) => child.once('exit', resolve));
        child.kill();
        const timer = setTimeout(() => child.kill('SIGKILL'), 5000);
        await exited;
        clearTimeout(timer);
      }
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
