// Starts a command-line agent (Claude Code, Codex CLI) for one reply and
// reads its answer back. The rules this module keeps are in
// src/shared/cliAgents.js; in short: the user's own installed program, as
// published, signed in by the user, asked for a reply and nothing else.
//
// Electron-free, like storage.js: the confirmation dialog is handed in by
// ipc.js, and tests swap the spawn function and the folders that are searched.

import { spawn as nodeSpawn, execFile } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import * as storage from './storage.js';
import { t } from '../shared/i18n.js';
import { CLI_AGENTS, dataAccessNote, invocationFor, isCliAgent } from '../shared/cliAgents.js';

export { isCliAgent };

let spawnImpl = nodeSpawn;
let searchOverride = null;

/** Tests: replace the function that starts a program (null restores the real one). */
export function setSpawn(fn) {
  spawnImpl = fn ?? nodeSpawn;
}

/** Tests: search these folders for the programs, and no others (null restores the real search). */
export function setSearchDirs(dirs) {
  searchOverride = dirs ?? null;
}

/** A one-shot request (a title, a summary) that produces nothing for this long is given up. */
const QUIET_TIMEOUT_MS = 180_000;
const VERSION_TIMEOUT_MS = 8000;
const STDERR_KEEP = 4000;
/** A program told to stop that is still running after this long is ended the hard way. */
const KILL_GRACE_MS = 3000;

/**
 * Where a program may be: PATH, then the places these programs install to. An
 * app started from the Dock or the Start menu does not get the PATH a
 * terminal has, so PATH alone misses most installs.
 */
export function searchDirs(env = process.env, home = os.homedir(), platform = process.platform) {
  if (searchOverride) return [...searchOverride];
  const fromPath = String(env.PATH ?? env.Path ?? '')
    .split(path.delimiter)
    .filter(Boolean);
  const known =
    platform === 'win32'
      ? [
          path.join(home, '.local', 'bin'),
          env.LOCALAPPDATA && path.join(env.LOCALAPPDATA, 'Programs', 'claude'),
          env.LOCALAPPDATA && path.join(env.LOCALAPPDATA, 'Programs', 'codex'),
        ]
      : [
          path.join(home, '.local', 'bin'),
          path.join(home, '.claude', 'local'),
          path.join(home, '.npm-global', 'bin'),
          path.join(home, '.bun', 'bin'),
          path.join(home, '.volta', 'bin'),
          '/opt/homebrew/bin',
          '/usr/local/bin',
        ];
  return [...new Set([...fromPath, ...known.filter(Boolean)])];
}

/**
 * The program's full path, or null. The name is one of the two in the table,
 * never text from the page. On Windows only a real executable is taken: a
 * .cmd shim can be started only through a shell, which this module never
 * uses (a shell would re-read the arguments).
 */
export function findProgram(command, dirs = searchDirs(), platform = process.platform) {
  const names = platform === 'win32' ? [`${command}.exe`] : [command];
  for (const dir of dirs) {
    for (const name of names) {
      const full = path.join(dir, name);
      try {
        if (!fs.statSync(full).isFile()) continue;
        if (platform !== 'win32') fs.accessSync(full, fs.constants.X_OK);
        return full;
      } catch {}
    }
  }
  return null;
}

function programVersion(program) {
  return new Promise((resolve) => {
    try {
      execFile(program, ['--version'], { timeout: VERSION_TIMEOUT_MS, windowsHide: true, env: childEnv(program) }, (err, stdout) => {
        if (err) return resolve('');
        resolve(String(stdout).trim().split(/\r?\n/)[0].slice(0, 60));
      });
    } catch {
      resolve(''); // a file that cannot be run at all: found, version unknown
    }
  });
}

/** What Settings shows: the two switches, and for each program whether it was found and its version. */
export async function status() {
  const agents = {};
  await Promise.all(
    Object.entries(CLI_AGENTS).map(async ([id, agent]) => {
      const program = findProgram(agent.command);
      agents[id] = { found: !!program, path: program ?? '', version: program ? await programVersion(program) : '' };
    })
  );
  return { ...storage.cliAgentsState(), agents };
}

// Serialize switch changes so an earlier confirmation dialog cannot overwrite
// a concurrent disable or re-enable agents without an 'enable' prompt.
let configureQueue = Promise.resolve();

/**
 * Change the switches. Switching something on is confirmed by the user in a
 * dialog the main process shows (`confirm(what)` resolves true or false);
 * switching off needs no question. Returns the switches as they now are.
 */
export function configure(next, { confirm }) {
  const run = async () => {
    const current = storage.cliAgentsState();
    const wanted = { enabled: next?.enabled === true, dataAccess: next?.enabled === true && next?.dataAccess === true };
    if (wanted.enabled && !current.enabled && !(await confirm('enable'))) return current;
    if (wanted.dataAccess && !current.dataAccess && !(await confirm('dataAccess'))) wanted.dataAccess = false;
    return storage.setCliAgents(wanted);
  };
  const result = configureQueue.then(run, run);
  configureQueue = result.catch(() => {});
  return result;
}

/** The folder a program is started in: empty, and the app's own. */
function workspaceDir() {
  const dir = path.join(storage.dataDir(), 'agent-workspace');
  fs.mkdirSync(dir, { recursive: true });
  return dir;
}

/**
 * The folders a program may read when the user has allowed it: the document
 * library, the conversations, and what was attached to them. Never user/
 * (the settings, with the API keys), presets/ or index/.
 */
function readableDirs() {
  return [
    { path: storage.documentsDir(), what: 'documents the user added to the app (plain text)' },
    {
      path: storage.assistantChatsDir(),
      what: 'earlier conversations, one .jsonl file each: the first line is a JSON header (its "title" is the conversation\'s title), every other line one message ("is_user", "mes")',
    },
    {
      path: storage.uploadsDir(),
      what: 'files attached to messages and images made in the app; a message names its attachments as "[Attached file: uploads/<name>]", with <name> the file in this folder',
    },
  ].filter((d) => fs.existsSync(d.path));
}

/** The environment a program gets: the app's, with the folders that were searched on PATH (a program installed by a package manager needs its runtime beside it). */
function childEnv(program) {
  const env = { ...process.env };
  const key = Object.keys(env).find((k) => k.toUpperCase() === 'PATH') ?? 'PATH';
  env[key] = [...new Set([path.dirname(program), ...searchDirs()])].join(path.delimiter);
  // Set by Electron in some launches; it would make a Node-based program misbehave
  delete env.ELECTRON_RUN_AS_NODE;
  return env;
}

const SIGN_IN_HINT = /log ?in|sign ?in|auth|credential|unauthori[sz]ed|\b401\b|api key/i;

function failure(id, message) {
  const agent = CLI_AGENTS[id];
  const text = String(message ?? '').trim().slice(-600) || t('errors.agentNoOutput');
  let full = t('errors.agentFailed', { label: agent.label, msg: text });
  if (SIGN_IN_HINT.test(text)) full += ` ${t('errors.agentSignIn', { label: agent.label, command: agent.signIn })}`;
  return new Error(full);
}

function abortError() {
  const err = new Error('The request was stopped');
  err.name = 'AbortError';
  return err;
}

const SAFE_MODEL_RE = /^[A-Za-z0-9][A-Za-z0-9._:/@-]*$/;
const liveChildren = new Set();

/** Stop every running CLI agent child process (called on app quit). */
export function killAll() {
  for (const child of liveChildren) {
    try {
      child.kill('SIGTERM');
    } catch {}
    const forced = setTimeout(() => {
      try {
        child.kill('SIGKILL');
      } catch {}
    }, KILL_GRACE_MS);
    forced.unref?.();
  }
  liveChildren.clear();
}

/**
 * Ask a command-line agent for a reply. Same contract as llm.sendMessage:
 * text arrives through onChunk as it is produced and the whole reply is the
 * resolved value; opts.signal stops the program. A stopped request is over at
 * once, whenever the program itself gets round to exiting.
 */
export async function sendMessage(messages, config, onChunk, { signal, onReasoning, onFinishReason, onUsage } = {}) {
  const id = config?.provider;
  if (!isCliAgent(id)) throw new Error(`Not a command-line agent: ${id}`);
  const agent = CLI_AGENTS[id];
  const switches = storage.cliAgentsState();
  if (!switches.enabled) throw new Error(t('errors.agentsOff'));
  const program = findProgram(agent.command);
  if (!program) throw new Error(t('errors.agentNotFound', { label: agent.label, command: agent.command }));
  if (signal?.aborted) throw abortError();

  const rawModel = typeof config.model === 'string' ? config.model.trim() : '';
  if (rawModel && !SAFE_MODEL_RE.test(rawModel)) {
    throw failure(id, `invalid model name: ${rawModel}`);
  }

  const cwd = workspaceDir();
  const dirs = switches.dataAccess ? readableDirs() : [];
  const { args, prompt, readLine } = invocationFor(id, {
    messages,
    model: rawModel,
    readDirs: dirs.map((d) => d.path),
    readNote: dataAccessNote(dirs),
    cwd,
  });

  return new Promise((resolve, reject) => {
    let child;
    try {
      child = spawnImpl(program, args, { cwd, env: childEnv(program), stdio: ['pipe', 'pipe', 'pipe'], windowsHide: true, shell: false });
    } catch (err) {
      reject(failure(id, err.message));
      return;
    }
    liveChildren.add(child);
    let full = '';
    let needBreak = false;
    let buffered = '';
    let stderr = '';
    let reported = null; // an error the program reported in its stream
    let settled = false;
    let quiet = null;
    let forced = null;

    const finish = (fn, value) => {
      if (settled) return;
      settled = true;
      clearTimeout(quiet);
      signal?.removeEventListener('abort', onAbort);
      fn(value);
    };
    const kill = () => {
      const end = (name) => {
        try {
          child.kill(name);
        } catch {}
      };
      end('SIGTERM');
      forced = setTimeout(() => end('SIGKILL'), KILL_GRACE_MS);
      forced.unref?.();
    };
    const onAbort = () => {
      finish(reject, abortError());
      kill();
    };
    signal?.addEventListener('abort', onAbort, { once: true });
    // Nobody is watching a one-shot request: do not wait on a stuck program for ever
    const touch = () => {
      if (onChunk) return;
      clearTimeout(quiet);
      quiet = setTimeout(() => {
        finish(reject, failure(id, t('errors.agentTimeout')));
        kill();
      }, QUIET_TIMEOUT_MS);
    };
    touch();

    const take = (line) => {
      for (const event of readLine(line)) {
        if (settled) return; // stopped: what still arrives belongs to nobody
        if (event.textBreak) {
          if (full) needBreak = true;
        } else if (event.text) {
          // A program that delivers whole messages or resumes after a tool call
          // may send several text blocks: keep them separated
          let sep = '';
          if (full && (event.whole || needBreak)) {
            if (!full.endsWith('\n\n')) sep = full.endsWith('\n') ? '\n' : '\n\n';
          }
          needBreak = false;
          const piece = sep ? `${sep}${event.text}` : event.text;
          full += piece;
          onChunk?.(piece);
        } else if (event.reasoning) {
          onReasoning?.(event.reasoning);
        } else if (event.usage) {
          onUsage?.(event.usage);
        } else if (event.finishReason) {
          onFinishReason?.(event.finishReason);
        } else if (event.error) {
          reported = event.error;
        } else if (event.completed) {
          // The turn ended well: an error on the way was one it recovered from
          if (full) reported = null;
        } else if (typeof event.final === 'string' && event.final && !full) {
          // Nothing was streamed (a program version without partial messages)
          full = event.final;
          onChunk?.(event.final);
        }
      }
    };

    child.stdout.setEncoding('utf8');
    child.stdout.on('data', (chunk) => {
      if (settled) return;
      touch();
      buffered += chunk;
      let at;
      while ((at = buffered.indexOf('\n')) >= 0) {
        take(buffered.slice(0, at));
        buffered = buffered.slice(at + 1);
      }
    });
    child.stderr.setEncoding('utf8');
    child.stderr.on('data', (chunk) => {
      stderr = (stderr + chunk).slice(-STDERR_KEEP);
    });
    child.on('error', (err) => {
      liveChildren.delete(child);
      finish(reject, failure(id, err.message));
    });
    child.on('exit', () => clearTimeout(forced));
    child.on('close', (code, exitSignal) => {
      liveChildren.delete(child);
      clearTimeout(forced);
      if (buffered.trim()) take(buffered);
      if (reported) return finish(reject, failure(id, reported));
      if (code !== 0) {
        const detail = stderr || (code != null ? `exit code ${code}` : `signal ${exitSignal}`);
        return finish(reject, failure(id, detail));
      }
      if (!full) return finish(reject, failure(id, stderr));
      finish(resolve, full);
    });
    // The program may exit before it has read everything (not signed in, bad option)
    child.stdin.on('error', () => {});
    child.stdin.end(prompt);
  });
}

/** The model names the program is known to accept; the user may type any other. */
export function listModels(config) {
  return (CLI_AGENTS[config?.provider]?.models ?? []).map((id) => ({ id }));
}

/** Settings → Test Connection: one short real question to the program. */
export async function testConnection(config) {
  const started = Date.now();
  const text = await sendMessage([{ role: 'user', content: 'Say "ok" and nothing else.' }], config, null, {
    signal: AbortSignal.timeout(90_000),
  });
  return { ok: true, latencyMs: Date.now() - started, sample: text.slice(0, 80) };
}
