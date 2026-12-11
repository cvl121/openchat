// All on-disk persistence:
//   chats/Assistant/  JSONL files (line 1 = metadata, lines 2+ = messages;
//                     the SillyTavern chat format)
//   presets/     JSON generation-parameter presets
//   uploads/     chat attachments and generated images
//   user/        settings.json
//
// A data folder from an older version may also hold characters/, worlds/,
// "User Avatars/", user/personas.json and other folders under chats/. This
// module never reads, writes, moves or deletes any of them.
//
// This module is Electron-free so tests can exercise it under plain Node:
// call initStorage(dataDir) before use.

import fs from 'node:fs';
import path from 'node:path';
import crypto from 'node:crypto';
import { Worker } from 'node:worker_threads';
import { sanitizeFilename } from '../shared/filenames.js';
import { PROVIDERS, NOVELAI_DEFAULTS, NOVELAI_SIZES, NOVELAI_SAMPLERS } from '../shared/providers.js';
import { foldText, truncateChars } from '../shared/text.js';
import { IMAGE_MIME, parseDataURL } from '../shared/dataurl.js';
import { t } from '../shared/i18n.js';
import { isDocumentFile } from '../shared/documentTypes.js';
import { ASSISTANT_NAME } from '../shared/assistant.js';

export { sanitizeFilename };

let DATA_DIR = null;

// OS-keychain string encryption (Electron safeStorage), injected by main.js so
// this module stays Electron-free for tests. Null = store secrets in plaintext.
let SECRETS = { encryptString: null, decryptString: null };

// OS-trash mover (Electron shell.trashItem), injected by main.js for the same
// reason. Null = hard delete.
let TRASH_ITEM = null;

export function setTrashItem(fn) {
  TRASH_ITEM = fn;
}

/** Move a file to the OS trash (or delete it where there is none). */
export async function removeFile(full) {
  if (!fs.existsSync(full)) return;
  if (TRASH_ITEM) {
    try {
      await TRASH_ITEM(full);
      return;
    } catch {
      // e.g. no trash on this filesystem — fall through to hard delete
    }
  }
  fs.unlinkSync(full);
}

const SUBDIRS = ['chats', 'user', 'presets', 'uploads'];

export function initStorage(dataDir, secrets = {}) {
  DATA_DIR = dataDir;
  SECRETS = {
    encryptString: secrets.encryptString ?? null,
    decryptString: secrets.decryptString ?? null,
  };
  fs.mkdirSync(dataDir, { recursive: true });
  for (const sub of SUBDIRS) {
    fs.mkdirSync(path.join(dataDir, sub), { recursive: true });
  }
  // Startup must never fail over a cosmetic rename
  try {
    migrateLegacyNames();
  } catch (err) {
    console.warn(`[storage] legacy name migration failed: ${err?.message ?? err}`);
  }
}

export function dataDir() {
  if (!DATA_DIR) throw new Error('Storage not initialized');
  return DATA_DIR;
}

export function resolveDataPath(relPath) {
  const resolved = path.resolve(dataDir(), relPath);
  if (!resolved.startsWith(path.resolve(dataDir()) + path.sep)) {
    throw new Error('Path escapes data directory');
  }
  return resolved;
}

/**
 * Join `name` onto `parent` and assert the result stays strictly inside it.
 * Every delete/rename/read path built from a caller-supplied name (character,
 * chat, world, preset, upload filenames) goes through here, so a name that
 * survives sanitizeFilename but still resolves outside its folder ("..", an
 * absolute path, a symlink-free traversal) throws instead of touching the
 * wrong file.
 */
export function safeChild(parent, name) {
  const root = path.resolve(parent);
  const full = path.resolve(root, String(name ?? ''));
  if (full === root || !full.startsWith(root + path.sep)) {
    throw new Error('Path escapes its directory');
  }
  return full;
}

/**
 * One-time rename of preset files created under an older, looser
 * sanitizeFilename (trailing dots, Windows device names): lookups go through
 * today's sanitizer, so a file still called "Dr..json" would never be found
 * again. Runs at every startup and is a no-op once the names agree. Never
 * overwrites — a preset whose target is taken stays where it is.
 */
export function migrateLegacyNames() {
  for (const file of fs.readdirSync(presetsDir())) {
    if (!file.endsWith('.json')) continue;
    const wanted = `${sanitizeFilename(file.slice(0, -'.json'.length))}.json`;
    if (wanted === file) continue;
    try {
      const dest = safeChild(presetsDir(), wanted);
      if (fs.existsSync(dest)) {
        console.warn(`[storage] preset "${file}" not renamed: "${wanted}" already exists`);
        continue;
      }
      fs.renameSync(path.join(presetsDir(), file), dest);
    } catch (err) {
      console.warn(`[storage] could not migrate preset "${file}": ${err?.message ?? err}`);
    }
  }
}

/**
 * Write a file atomically: write to a temp sibling, then rename over the target.
 * rename(2) is atomic within a filesystem, so a reader (or a crash) never sees a
 * half-written file — the destination is either the old contents or the new ones.
 */
function writeFileAtomic(filePath, data) {
  const tmp = `${filePath}.${crypto.randomUUID().slice(0, 8)}.tmp`;
  try {
    // fsync before the rename: without it a power loss can leave the rename
    // durable while the temp file's data never reached the platter, so the
    // destination is renamed to an empty or truncated file.
    const fd = fs.openSync(tmp, 'w');
    try {
      fs.writeSync(fd, data);
      fs.fsyncSync(fd);
    } finally {
      fs.closeSync(fd);
    }
    fs.renameSync(tmp, filePath);
  } catch (err) {
    try { fs.rmSync(tmp, { force: true }); } catch {}
    throw err;
  }
}

// ---------------------------------------------------------------------------
// Settings

export const DEFAULT_GENERATION_PARAMS = {
  // Reasoning models spend part of this thinking before the reply starts; a
  // smaller default cut ordinary answers off mid-sentence. Still within the
  // output limit of every model in the fallback lists.
  max_tokens: 4096,
  context_size: 16384,
  // Match the selected model's advertised max context when the provider
  // reports one; context_size is the fallback for models that don't.
  context_size_auto: true,
  temperature: 0.7,
  top_p: 1.0,
  top_k: 0,
  frequency_penalty: 0.0,
  presence_penalty: 0.0,
  repetition_penalty: 1.0,
  stop_sequences: [],
  stream_response: true,
  // Reasoning-model thinking: 'auto' (model default) | 'none' | 'low' | 'medium' | 'high'
  reasoning_effort: 'auto',
  min_p: 0.0,
  top_a: 0.0,
  typical_p: 1.0,
  tfs: 1.0,
  mirostat_mode: 0,
  mirostat_tau: 5.0,
  mirostat_eta: 0.1,
  seed: -1,
};

export const DEFAULT_SETTINGS = {
  language: 'system', // UI language: system | en | es | zh-CN | ja
  lastSeenVersion: '', // last app version launched; drives the What's New dialog
  chatSystemPrompt: '', // the assistant's system prompt ('' = built-in default)
  requestImageOutput: false, // ask the chat model itself for image responses (advanced)
  // Dedicated image generation (🎨 button): provider '' = same as chat.
  // Per-provider options live alongside, keyed by provider id.
  imageGen: { enabled: false, provider: '', model: '', novelai: { ...NOVELAI_DEFAULTS } },
  // Summarize older messages so long chats stop resending the full history
  chatCompression: { enabled: true, afterMessages: 60, prompt: '' },
  // Recall (memory.js): passages from earlier conversations and from the
  // document library that bear on the question are added to the prompt. Off
  // until the user turns it on: it sends text from other conversations to
  // whichever provider answers.
  memory: { enabled: false, conversations: true, documents: true },
  appFontSize: 13, // base UI font size (px)
  appFontFamily: 'system', // system | serif | rounded | mono
  activeAPI: 'openrouter',
  userName: 'User',
  theme: 'system', // system | light | dark
  uiMode: 'regular', // regular | advanced
  uiScale: 1.0,
  apiKeys: {},
  models: {}, // per-provider selected model
  baseURLs: {}, // per-provider base URL overrides (advanced)
  generationParams: { ...DEFAULT_GENERATION_PARAMS },
  activePresetName: 'Default',
  // Chat text size (px). Settings saved before the role-play split may also
  // carry quote/action/narrative colours here; they are no longer used.
  chatStyle: { fontSize: 14 },
  sendOnEnter: true,
  textButtons: false, // short text labels instead of emoji/glyph icon buttons
  unreadConversations: {}, // "CharName/chatfile.jsonl" -> true (reply finished while backgrounded)
  modelContextCache: {}, // "provider|modelId" -> advertised max context (0 = provider doesn't report one)
  modelPricingCache: {}, // "provider|modelId" -> {inPerM, outPerM} USD per million tokens
  pinnedConversations: [], // conversation files pinned to the top of the sidebar
  showCostEstimates: true, // estimate per-reply cost from token counts and known model pricing
  showThinking: true, // display reasoning-model thinking blocks above replies
  updateCheck: true, // daily version check against GitHub Releases
  skippedUpdateVersion: '', // release the user chose to ignore
  developerMode: false,
  onboardingComplete: false,
  sidebarWidth: 280,
  chatInputHeight: 38, // user-resizable input bar base height (px; the renderer clamps to >= 38)
};

function settingsPath() {
  return path.join(dataDir(), 'user', 'settings.json');
}

/**
 * Salvage what we can from a settings.json that failed to parse: the file is
 * copied aside (never silently replaced by defaults on the next save) and the
 * encrypted API-key blob is pulled out by regex so the user's keys survive
 * even when the surrounding JSON is damaged.
 */
let quarantinedText = null; // the corrupt contents already copied aside this session

function quarantineCorruptSettings(text, err) {
  const file = settingsPath();
  // Settings are re-read several times per session (startup, update checks);
  // one backup per distinct corrupt file is enough
  if (text !== quarantinedText) {
    const backup = `${file}.corrupt-${Date.now()}`;
    try {
      fs.copyFileSync(file, backup);
    } catch {}
    quarantinedText = text;
    console.warn(`[storage] settings.json is corrupt (${err?.message ?? err}); copied to ${backup}`);
  }
  const m = /"apiKeysEncrypted"\s*:\s*"((?:[^"\\]|\\.)*)"/.exec(text);
  if (!m) return null;
  try {
    return JSON.parse(`"${m[1]}"`);
  } catch {
    return m[1];
  }
}

/**
 * Decrypt the stored key blob into settings.apiKeys. API keys are encrypted
 * at rest via the OS keychain; when decryption is unavailable or fails the
 * opaque blob is kept verbatim and apiKeysDecryptFailed is set, so a later
 * save can't wipe the keys it still holds.
 */
function applyStoredKeys(settings) {
  delete settings.apiKeysDecryptFailed;
  if (!settings.apiKeysEncrypted) return;
  let decrypted = null;
  if (SECRETS.decryptString) {
    try {
      decrypted = JSON.parse(SECRETS.decryptString(settings.apiKeysEncrypted));
    } catch (err) {
      console.warn(`[storage] could not decrypt stored API keys: ${err?.message ?? err}`);
    }
  }
  if (decrypted && typeof decrypted === 'object') {
    settings.apiKeys = { ...settings.apiKeys, ...decrypted };
    delete settings.apiKeysEncrypted;
  } else {
    // Blob kept verbatim; saveSettings must not re-encrypt over it
    settings.apiKeysDecryptFailed = true;
  }
}

export function loadSettings() {
  // Deep-clone defaults so callers can never mutate the shared DEFAULT_SETTINGS
  // objects through nested fields (apiKeys, models, pinnedCharacters, …)
  const base = structuredClone(DEFAULT_SETTINGS);
  let text;
  try {
    text = fs.readFileSync(settingsPath(), 'utf8');
  } catch {
    return base; // no settings file yet
  }
  let raw;
  try {
    raw = JSON.parse(text);
    if (!raw || typeof raw !== 'object' || Array.isArray(raw)) throw new Error('not an object');
  } catch (err) {
    const blob = quarantineCorruptSettings(text, err);
    if (blob) {
      // The salvaged blob is usually intact: decrypt it so the keys keep
      // working. If that fails it stays marked undecrypted, and saveSettings
      // refuses to overwrite it.
      base.apiKeysEncrypted = blob;
      applyStoredKeys(base);
    }
    return base;
  }
  try {
    const settings = {
      ...base,
      ...raw,
      generationParams: { ...base.generationParams, ...(raw.generationParams ?? {}) },
      chatStyle: { ...base.chatStyle, ...(raw.chatStyle ?? {}) },
      chatCompression: { ...base.chatCompression, ...(raw.chatCompression ?? {}) },
      memory: { ...base.memory, ...(raw.memory ?? {}) },
      imageGen: {
        ...base.imageGen,
        ...(raw.imageGen ?? {}),
        novelai: { ...base.imageGen.novelai, ...(raw.imageGen?.novelai ?? {}) },
      },
    };
    // Settings saved by older versions may reference a provider that no
    // longer exists — fall back to the default rather than crash the UI.
    // Image-only providers (NovelAI) can't chat, so they never qualify.
    if (!PROVIDERS[settings.activeAPI] || PROVIDERS[settings.activeAPI].imageOnly) {
      settings.activeAPI = base.activeAPI;
    }
    if (settings.imageGen.provider && !PROVIDERS[settings.imageGen.provider]) {
      settings.imageGen.provider = '';
    }
    // A size or sampler NovelAI dropped would 400 every generation
    const nai = settings.imageGen.novelai;
    if (!NOVELAI_SIZES[nai.size]) nai.size = NOVELAI_DEFAULTS.size;
    if (!NOVELAI_SAMPLERS[nai.sampler]) nai.sampler = NOVELAI_DEFAULTS.sampler;
    applyStoredKeys(settings);
    return settings;
  } catch (err) {
    console.warn(`[storage] settings.json could not be applied: ${err?.message ?? err}`);
    return base;
  }
}

export function saveSettings(settings) {
  const { apiKeys, apiKeysEncrypted, apiKeysDecryptFailed, ...rest } = settings;
  let out = { ...rest, apiKeys };
  if (SECRETS.encryptString) {
    if (apiKeysEncrypted && (apiKeysDecryptFailed || !Object.keys(apiKeys ?? {}).length)) {
      // loadSettings could not decrypt the blob (keychain locked/denied, or
      // the file was corrupt). Re-encrypting whatever keys are in memory would
      // replace every key the blob still holds — keep it verbatim, and log
      // any keys entered this session so the user knows they were not stored.
      if (Object.keys(apiKeys ?? {}).length) {
        console.warn(
          `[storage] refusing to overwrite the undecryptable API-key blob; keys for ${Object.keys(apiKeys).join(', ')} were not saved`
        );
      }
      out = { ...rest, apiKeysEncrypted };
    } else if (Object.keys(apiKeys ?? {}).length) {
      out = { ...rest, apiKeysEncrypted: SECRETS.encryptString(JSON.stringify(apiKeys)) };
    } else {
      // No keys, no blob: an encrypted empty map would only be one more thing
      // that can fail to decrypt later and flag keys that never existed
      out = { ...rest };
    }
  } else if (apiKeysEncrypted) {
    // Plaintext mode with a leftover blob: keep it so a future keychain-enabled
    // run can still recover those keys.
    out.apiKeysEncrypted = apiKeysEncrypted;
  }
  writeFileAtomic(settingsPath(), JSON.stringify(out, null, 2));
  return true;
}

/**
 * Give up on a key blob that can no longer be decrypted (keychain entry
 * reset, data folder moved to another machine or OS user). Until it is gone
 * saveSettings keeps it and drops every newly typed key, so this is the only
 * way back to working key storage. A blob that still decrypts is left alone.
 * Returns the settings as loadSettings() now reports them.
 */
export function discardStoredKeys() {
  const settings = loadSettings();
  if (settings.apiKeysDecryptFailed) {
    delete settings.apiKeysEncrypted;
    delete settings.apiKeysDecryptFailed;
    saveSettings(settings);
  }
  return loadSettings();
}

// ---------------------------------------------------------------------------
// Chats (JSONL: first line metadata, then one message per line)

function chatsDirFor(characterName) {
  return safeChild(path.join(dataDir(), 'chats'), sanitizeFilename(characterName));
}

function chatTimestamp(d = new Date()) {
  const pad = (n) => String(n).padStart(2, '0');
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}@${pad(d.getHours())}h${pad(d.getMinutes())}m${pad(d.getSeconds())}s`;
}

// --- Chat I/O worker --------------------------------------------------------
// JSON.parse/stringify of a multi-MB chat is CPU work that would otherwise run
// on the main process event loop — where IPC and in-flight SSE streams live.
// A single FIFO worker serializes load/append/rewrite so operations apply in
// arrival order (an append can never land between a queued rewrite's snapshot
// and its write). The source is eval'd so packaged (asar) builds need no
// worker-file path resolution.

const CHAT_WORKER_SOURCE = `
const { parentPort } = require('node:worker_threads');
const fs = require('node:fs');
parentPort.on('message', ({ id, op, args }) => {
  try {
    let result = null;
    if (op === 'load') {
      const lines = fs.readFileSync(args.path, 'utf8').split('\\n').filter((l) => l.trim());
      // The first line is the header. A damaged one must not take the
      // conversation with it (the file would then fail to open and drop out
      // of the list for good), and a file with no header at all starts
      // straight with a message.
      let metadata = {};
      const messages = [];
      let badLines = 0;
      if (lines.length) {
        try {
          const head = JSON.parse(lines[0]);
          if (head && typeof head === 'object' && !Array.isArray(head)) {
            if (typeof head.mes === 'string') messages.push(head);
            else metadata = head;
          } else badLines++;
        } catch { badLines++; }
      }
      for (const line of lines.slice(1)) {
        try { messages.push(JSON.parse(line)); } catch { badLines++; }
      }
      result = { metadata, messages, badLines };
    } else if (op === 'summarize') {
      // List-row data without parsing every message. The stat comes first so
      // the stamp can only be older than the content read, never newer.
      const st = fs.statSync(args.path);
      // Lines are counted on the raw bytes and only the first and the last
      // are decoded: every conversation is summarized at launch, and
      // decoding and splitting each file whole is most of that cost.
      const buf = fs.readFileSync(args.path);
      const blank = (from, to) => {
        for (let i = from; i < to; i++) {
          const c = buf[i];
          if (c !== 32 && c !== 9 && c !== 13) return false;
        }
        return true;
      };
      let count = 0;
      let first = null;
      let last = null;
      for (let start = 0; start < buf.length; ) {
        let end = buf.indexOf(10, start);
        if (end === -1) end = buf.length;
        if (!blank(start, end)) {
          last = [start, end];
          first ??= last;
          count++;
        }
        start = end + 1;
      }
      // Same tolerance as 'load': an unreadable header is an empty one
      let metadata = {};
      let headerless = false;
      if (first) {
        try {
          const head = JSON.parse(buf.toString('utf8', first[0], first[1]));
          if (head && typeof head === 'object' && !Array.isArray(head)) {
            if (typeof head.mes === 'string') headerless = true;
            else metadata = head;
          }
        } catch {}
      }
      if (headerless) count++;
      let preview = '';
      if (count > 1) {
        // Only the head travels back; the caller truncates by code point
        try { preview = String(JSON.parse(buf.toString('utf8', last[0], last[1])).mes ?? '').slice(0, 512); } catch {}
      }
      result = { mtimeMs: st.mtimeMs, size: st.size, metadata, messageCount: Math.max(0, count - 1), preview };
    } else if (op === 'rewrite') {
      const lines = [JSON.stringify(args.metadata), ...args.messages.map((m) => JSON.stringify(m))];
      const tmp = args.path + '.tmp-' + process.pid + '-' + Math.random().toString(36).slice(2);
      try {
        // fsync before rename so a crash can't leave an empty file in place
        const fd = fs.openSync(tmp, 'w');
        try {
          fs.writeSync(fd, lines.join('\\n') + '\\n');
          fs.fsyncSync(fd);
        } finally {
          fs.closeSync(fd);
        }
        fs.renameSync(tmp, args.path);
      } catch (err) {
        try { fs.rmSync(tmp, { force: true }); } catch {}
        throw err;
      }
      const st = fs.statSync(args.path);
      result = { mtimeMs: st.mtimeMs, size: st.size };
    } else if (op === 'append') {
      // 'a+': every write lands at the end, and the tail can be inspected first
      const fd = fs.openSync(args.path, 'a+');
      let st;
      try {
        const size = fs.fstatSync(fd).size;
        let lead = '';
        if (size === 0) {
          // A missing or empty file has no header line — without one the
          // first message would be read back as the chat's metadata
          lead = '{}\\n';
        } else {
          // A crash mid-append leaves a partial last line; start a fresh one
          // so this message is not fused onto it and lost with it
          const last = Buffer.alloc(1);
          fs.readSync(fd, last, 0, 1, size - 1);
          if (last[0] !== 0x0a) lead = '\\n';
        }
        fs.writeSync(fd, lead + JSON.stringify(args.message) + '\\n');
        st = fs.fstatSync(fd);
      } finally {
        fs.closeSync(fd);
      }
      result = { mtimeMs: st.mtimeMs, size: st.size };
    } // op 'noop': drain barrier — nothing to do
    parentPort.postMessage({ id, result });
  } catch (err) {
    parentPort.postMessage({ id, error: String((err && err.message) || err) });
  }
});
`;

let chatWorker = null;
const chatWorkerJobs = new Map();
let chatWorkerSeq = 0;

function getChatWorker() {
  if (!chatWorker) {
    const worker = new Worker(CHAT_WORKER_SOURCE, { eval: true });
    chatWorker = worker;
    worker.unref(); // idle worker must not hold the process open (tests)
    worker.on('message', ({ id, result, error }) => {
      const job = chatWorkerJobs.get(id);
      if (!job) return;
      chatWorkerJobs.delete(id);
      if (!chatWorkerJobs.size) worker.unref();
      error != null ? job.reject(new Error(error)) : job.resolve(result);
    });
    const failAll = (err) => {
      // 'error' is followed by 'exit', and by then a replacement worker may
      // own the job table — only the current worker may fail its jobs
      if (chatWorker !== worker) return;
      for (const job of chatWorkerJobs.values()) job.reject(err);
      chatWorkerJobs.clear();
      chatWorker = null; // next call restarts it
    };
    worker.on('error', failAll);
    // A worker that dies without an 'error' (OOM kill, terminate()) would
    // otherwise leave every pending promise hanging forever.
    worker.on('exit', (code) => {
      failAll(new Error(`Chat worker exited (code ${code})`));
    });
  }
  return chatWorker;
}

function chatWorkerCall(op, args) {
  return new Promise((resolve, reject) => {
    const worker = getChatWorker();
    const id = ++chatWorkerSeq;
    chatWorkerJobs.set(id, { resolve, reject });
    worker.ref(); // keep the process alive while a job is pending
    worker.postMessage({ id, op, args });
  });
}

/** Resolves after every currently queued chat write has hit disk. */
function drainChatQueue() {
  return chatWorker && chatWorkerJobs.size ? chatWorkerCall('noop', {}) : Promise.resolve();
}

/** True while chat reads or writes are queued or running in the worker. */
export function hasPendingChatWrites() {
  return !!chatWorker && chatWorkerJobs.size > 0;
}

/**
 * Wait for every queued chat write to hit disk, for at most timeoutMs. Called
 * on the way out of the app (quit, update install), where the worker would
 * otherwise be killed mid-queue — so it never rejects and never waits longer
 * than the bound (QUIT_FLUSH_MS by default).
 */
export const QUIT_FLUSH_MS = 3000;

export async function flushChatWrites(timeoutMs = QUIT_FLUSH_MS) {
  if (!hasPendingChatWrites()) return;
  let timer;
  const timeout = new Promise((resolve) => {
    timer = setTimeout(resolve, timeoutMs);
  });
  try {
    await Promise.race([drainChatQueue().catch(() => {}), timeout]);
  } finally {
    clearTimeout(timer);
  }
}

// Chats deleted this session, by path. A generation, compression or rename
// still in flight when its chat is deleted finishes by persisting — and a
// rewrite or append to the missing path would bring the file straight back.
// Writes to a tombstoned path are dropped instead. Lower-cased so a
// different spelling of the same path on a case-insensitive filesystem
// matches (chat filenames carry a random id, so no two chats collide).
const deletedChats = new Set();
const tombstoneKey = (full) => full.toLowerCase();

/** List chats for a character, newest first: [{ file, metadata, messageCount, mtime, preview }] */
// The chat list is rebuilt after every send/receive; without a cache that
// re-reads and re-parses every conversation file each time. Entries are keyed
// by mtime+size so any append or rewrite invalidates (mtime alone can collide
// within one millisecond under rapid writes). Uncached files are summarized
// by the chat worker: reading a multi-MB conversation would block the event
// loop, and going through the one FIFO queue means every cache update —
// summaries and the in-place refreshes after append/rewrite — is applied in
// the order the file actually changed.
const chatListCache = new Map(); // "CharName/file" -> {stamp, entry}

export async function listChats(characterName) {
  const dir = chatsDirFor(characterName);
  if (!fs.existsSync(dir)) return [];
  const out = [];
  for (const file of fs.readdirSync(dir)) {
    if (!file.endsWith('.jsonl')) continue;
    try {
      const full = path.join(dir, file);
      const st = fs.statSync(full);
      const cacheKey = `${characterName}/${file}`;
      const cached = chatListCache.get(cacheKey);
      if (cached?.stamp === `${st.mtimeMs}:${st.size}`) {
        out.push(cached.entry);
        continue;
      }
      const summary = await chatWorkerCall('summarize', { path: full });
      const entry = {
        file,
        metadata: summary.metadata,
        messageCount: summary.messageCount,
        mtime: summary.mtimeMs,
        // Code-point truncation: .slice could split an astral CJK char/emoji
        preview: truncateChars(summary.preview, 120),
      };
      chatListCache.set(cacheKey, { stamp: `${summary.mtimeMs}:${summary.size}`, entry });
      out.push(entry);
    } catch {}
  }
  out.sort((a, b) => b.mtime - a.mtime);
  return out;
}

export function createChat(characterName, userName) {
  const dir = chatsDirFor(characterName);
  fs.mkdirSync(dir, { recursive: true });
  const file = `${sanitizeFilename(characterName)} - ${chatTimestamp()}-${crypto.randomUUID().slice(0, 8)}.jsonl`;
  const metadata = {
    user_name: userName,
    character_name: characterName,
    create_date: new Date().toISOString(),
    chat_metadata: {},
  };
  const full = path.join(dir, file);
  writeFileAtomic(full, JSON.stringify(metadata) + '\n');
  deletedChats.delete(tombstoneKey(full));
  return { file, metadata, messages: [] };
}

/** badLines counts message lines that could not be parsed and were left out. */
export async function loadChat(characterName, file) {
  const full = safeChild(chatsDirFor(characterName), sanitizeFilename(file));
  const { metadata, messages, badLines } = await chatWorkerCall('load', { path: full });
  return { file, metadata, messages, badLines };
}

/** Refresh a chat's list-cache entry in place from a completed write. */
function updateChatListCache(characterName, file, st, apply) {
  const cached = chatListCache.get(`${characterName}/${file}`);
  if (!cached) return;
  cached.stamp = `${st.mtimeMs}:${st.size}`;
  cached.entry.mtime = st.mtimeMs;
  apply(cached.entry);
}

export async function appendMessage(characterName, file, message) {
  const full = safeChild(chatsDirFor(characterName), sanitizeFilename(file));
  if (deletedChats.has(tombstoneKey(full))) return true; // chat was deleted — nothing to write to
  const st = await chatWorkerCall('append', { path: full, message });
  // Update the list cache in place: the sidebar refreshes after every send,
  // and re-reading a multi-MB file just to bump the count and preview is the
  // hottest storage path in the app.
  updateChatListCache(characterName, file, st, (entry) => {
    entry.messageCount += 1;
    entry.preview = truncateChars(message.mes ?? '', 120);
  });
  return true;
}

/** Rewrite the whole chat file (used after edits, swipes, deletions). */
export async function rewriteChat(characterName, file, metadata, messages) {
  const full = safeChild(chatsDirFor(characterName), sanitizeFilename(file));
  if (deletedChats.has(tombstoneKey(full))) return true; // chat was deleted — a rewrite would resurrect it
  const st = await chatWorkerCall('rewrite', { path: full, metadata, messages });
  updateChatListCache(characterName, file, st, (entry) => {
    entry.metadata = metadata;
    entry.messageCount = messages.length;
    entry.preview = truncateChars(messages.at(-1)?.mes ?? '', 120);
  });
  return true;
}

export async function deleteChat(characterName, file) {
  const full = safeChild(chatsDirFor(characterName), sanitizeFilename(file));
  // Tombstone first: writes arriving while the queue drains or the file is
  // on its way to the trash are dropped rather than recreating it
  deletedChats.add(tombstoneKey(full));
  try {
    await drainChatQueue(); // a queued rewrite must not resurrect the file
    await removeFile(full);
  } catch (err) {
    // Still on disk — it must stay writable
    deletedChats.delete(tombstoneKey(full));
    throw err;
  }
  chatListCache.delete(`${characterName}/${file}`);
  return true;
}

const SEARCH_LIMIT = 200;
let searchGeneration = 0; // a newer search supersedes any still-running one

/** Search all chats of one chat folder (`characterName`; nothing is searched
 *  without one). Case- and accent-insensitive ("jose" matches "José"). Asynchronous and
 *  chunked: the corpus can be arbitrarily large, so the scan yields to the
 *  event loop between files (streams and other IPC keep flowing) and aborts
 *  as soon as a newer search starts (searches arrive per keystroke). */
export async function searchChats(query, characterName) {
  const generation = ++searchGeneration;
  const q = foldText(query);
  const results = [];
  const chatsRoot = path.join(dataDir(), 'chats');
  if (!characterName || !fs.existsSync(chatsRoot)) return results;
  const dirs = [sanitizeFilename(characterName)];
  for (const dir of dirs) {
    const dirPath = path.join(chatsRoot, dir);
    if (!fs.existsSync(dirPath)) continue;
    for (const file of fs.readdirSync(dirPath)) {
      if (!file.endsWith('.jsonl')) continue;
      // The worker round-trip is the yield point; heavy parsing runs off-loop
      if (generation !== searchGeneration) return results; // superseded
      try {
        const { metadata, messages } = await loadChat(dir, file);
        for (let index = 0; index < messages.length; index++) {
          const m = messages[index];
          // A line that is not a message (null, a bare string, no text) is
          // skipped on its own: throwing here would end the scan of this
          // conversation and hide every later hit in it
          if (!m || typeof m.mes !== 'string') continue;
          if (foldText(m.mes).includes(q)) {
            results.push({
              characterName: metadata.character_name ?? dir,
              // The directory the chat lives in. The header name above can be
              // stale; the folder is what chat operations are addressed by.
              folder: dir,
              file,
              index,
              name: m.name,
              isUser: !!m.is_user,
              snippet: snippetAround(m.mes, q),
            });
            if (results.length >= SEARCH_LIMIT) return results;
          }
        }
      } catch {}
    }
  }
  return results;
}

function snippetAround(text, q) {
  // foldText is length-preserving, so the folded index maps onto the original
  const idx = foldText(text).indexOf(q);
  const start = Math.max(0, idx - 60);
  const end = Math.min(text.length, idx + q.length + 60);
  return (start > 0 ? '…' : '') + text.slice(start, end) + (end < text.length ? '…' : '');
}

export async function exportChatMarkdown(characterName, file, destPath) {
  const { metadata, messages } = await loadChat(characterName, file);
  // Array + join, not += — string concat over a huge chat is quadratic
  const parts = [`# ${metadata.character_name ?? characterName}\n\n`];
  for (const m of messages) {
    parts.push(`**${m.name}** (${m.send_date ?? ''})\n\n${m.mes}\n\n---\n\n`);
  }
  fs.writeFileSync(destPath, parts.join(''));
  return true;
}

export async function exportChatJSONL(characterName, file, destPath) {
  await drainChatQueue(); // the copy must include any write still in flight
  fs.copyFileSync(safeChild(chatsDirFor(characterName), sanitizeFilename(file)), destPath);
  return true;
}

/**
 * Import a SillyTavern-format JSONL chat. Line 1 is the metadata header
 * (headerless files — every line a message — are tolerated). Returns the new
 * chat file name.
 */
export function importChatJSONL(characterName, sourcePath) {
  const rawLines = fs
    .readFileSync(sourcePath, 'utf8')
    .split('\n')
    .filter((l) => l.trim());
  if (!rawLines.length) throw new Error(t('errors.chatFileEmpty'));
  // Tolerate malformed lines instead of discarding the whole chat: truncated
  // or interrupted files are common in large SillyTavern exports, and one bad
  // line shouldn't cost the other thousand messages.
  const parsed = [];
  let badLines = 0;
  for (const line of rawLines) {
    try {
      parsed.push(JSON.parse(line));
    } catch {
      badLines++;
    }
  }
  if (!parsed.length) throw new Error(t('errors.notJSONLLine', { line: 1 }));
  let header = parsed[0];
  let messageLines = parsed.slice(1);
  if (typeof header !== 'object' || header === null || header.mes !== undefined) {
    messageLines = parsed;
    header = {};
  }
  messageLines = messageLines.filter((m) => {
    if (typeof m?.mes === 'string') return true;
    badLines++;
    return false;
  });
  if (!messageLines.length) throw new Error(t('errors.notJSONLNoText', { line: 2 }));
  const messages = messageLines.map((m) => {
    const out = {
      name: m.name ?? (m.is_user ? header.user_name ?? 'User' : characterName),
      is_user: !!m.is_user,
      mes: m.mes,
      send_date: m.send_date ?? '',
    };
    if (Array.isArray(m.swipes) && m.swipes.length) {
      out.swipes = m.swipes.map(String);
      out.swipe_id =
        Number.isInteger(m.swipe_id) && m.swipe_id >= 0 && m.swipe_id < m.swipes.length ? m.swipe_id : 0;
    }
    if (m.extra && typeof m.extra === 'object') out.extra = m.extra;
    return out;
  });
  const dir = chatsDirFor(characterName);
  fs.mkdirSync(dir, { recursive: true });
  const file = `${sanitizeFilename(characterName)} - imported ${chatTimestamp()}-${crypto.randomUUID().slice(0, 8)}.jsonl`;
  const metadata = {
    user_name: header.user_name ?? 'User',
    character_name: characterName,
    create_date: header.create_date ?? new Date().toISOString(),
    chat_metadata: header.chat_metadata ?? {},
  };
  const lines = [JSON.stringify(metadata), ...messages.map((m) => JSON.stringify(m))];
  const full = path.join(dir, file);
  writeFileAtomic(full, lines.join('\n') + '\n');
  deletedChats.delete(tombstoneKey(full));
  return { file, badLines };
}

// ---------------------------------------------------------------------------
// Uploads (chat attachments + model-generated images)

const UPLOAD_MIMES = {
  ...IMAGE_MIME, bmp: 'image/bmp', svg: 'image/svg+xml',
  txt: 'text/plain', md: 'text/markdown', csv: 'text/csv', log: 'text/plain',
  json: 'application/json', xml: 'application/xml', yaml: 'text/yaml', yml: 'text/yaml',
  html: 'text/html', css: 'text/css', js: 'text/javascript', ts: 'text/typescript', py: 'text/x-python',
  pdf: 'application/pdf',
};
// SVG is markup: a model reads its source, and no provider takes it as an image
const TEXT_KINDS = new Set(['txt', 'md', 'csv', 'log', 'json', 'xml', 'yaml', 'yml', 'html', 'css', 'js', 'ts', 'py', 'svg']);
const MAX_UPLOAD_BYTES = 25 * 1024 * 1024;

function uploadsDir() {
  return path.join(dataDir(), 'uploads');
}

function uploadKind(ext) {
  // Only the formats providers accept as image input (IMAGE_MIME). An SVG
  // or BMP sent as an image is refused with a 400, and because attachments
  // are resent with the history, so is every later turn of that chat.
  if (IMAGE_MIME[ext]) return 'image';
  if (TEXT_KINDS.has(ext)) return 'text';
  return 'file';
}

function storeUpload(name, buffer) {
  if (buffer.length > MAX_UPLOAD_BYTES) throw new Error(t('errors.fileTooLarge'));
  const ext = (path.extname(name).slice(1) || 'bin').toLowerCase();
  const base = sanitizeFilename(path.basename(name, path.extname(name))).slice(0, 60) || 'file';
  const file = `${base}-${crypto.randomUUID().slice(0, 8)}.${ext}`;
  writeFileAtomic(safeChild(uploadsDir(), file), buffer);
  return {
    file,
    name: path.basename(name),
    mime: UPLOAD_MIMES[ext] ?? 'application/octet-stream',
    kind: uploadKind(ext),
    size: buffer.length,
  };
}

/** Copy a user-picked file into uploads/. Returns { file, name, mime, kind, size }. */
export function importUpload(sourcePath) {
  // Check the size before reading: a multi-GB pick would otherwise be pulled
  // into memory just to be rejected
  if (fs.statSync(sourcePath).size > MAX_UPLOAD_BYTES) throw new Error(t('errors.fileTooLarge'));
  return storeUpload(path.basename(sourcePath), fs.readFileSync(sourcePath));
}

/** Save in-memory data (a data: URL — pasted or model-generated) into uploads/. */
export function saveUploadData(name, dataURL) {
  const parsed = parseDataURL(dataURL);
  if (!parsed) throw new Error(t('errors.expectedDataURL'));
  const { mime, data: b64 } = parsed;
  const extFromMime = Object.entries(UPLOAD_MIMES).find(([, m]) => m === mime)?.[0];
  const named = path.extname(name) ? name : `${name}.${extFromMime ?? 'bin'}`;
  return storeUpload(named, Buffer.from(b64, 'base64'));
}

/** Copy an upload (e.g. a generated image) out of the data dir. */
export function exportUpload(file, destPath) {
  fs.copyFileSync(safeChild(uploadsDir(), sanitizeFilename(file)), destPath);
  return true;
}

/** Read an upload back for prompt building: images and PDFs → dataURL, text → text. */
export function readUploadData(file) {
  const full = safeChild(uploadsDir(), sanitizeFilename(file));
  const ext = (path.extname(file).slice(1) || 'bin').toLowerCase();
  const kind = uploadKind(ext);
  const buffer = fs.readFileSync(full);
  if (kind === 'image') {
    return { kind, dataURL: `data:${UPLOAD_MIMES[ext]};base64,${buffer.toString('base64')}` };
  }
  if (kind === 'text') return { kind, text: buffer.toString('utf8') };
  // Sent as a file to providers that read PDFs (PROVIDERS[id].pdfInput)
  if (ext === 'pdf') return { kind: 'pdf', dataURL: `data:application/pdf;base64,${buffer.toString('base64')}` };
  return { kind };
}

// ---------------------------------------------------------------------------
// Presets

function presetsDir() {
  return path.join(dataDir(), 'presets');
}

export function listPresets() {
  const out = [{ name: 'Default', generationParams: { ...DEFAULT_GENERATION_PARAMS } }];
  for (const file of fs.readdirSync(presetsDir())) {
    if (!file.endsWith('.json')) continue;
    try {
      const raw = JSON.parse(fs.readFileSync(path.join(presetsDir(), file), 'utf8'));
      const name = raw.name ?? file.replace(/\.json$/, '');
      if (name === 'Default') continue;
      out.push({
        name,
        generationParams: { ...DEFAULT_GENERATION_PARAMS, ...(raw.generationParams ?? mapSTPreset(raw)) },
      });
    } catch {}
  }
  return out;
}

export function savePreset(preset) {
  if (preset.name === 'Default') throw new Error(t('errors.defaultPresetReadonly'));
  writeFileAtomic(
    safeChild(presetsDir(), `${sanitizeFilename(preset.name)}.json`),
    JSON.stringify(preset, null, 2)
  );
  return true;
}

export async function deletePreset(name) {
  await removeFile(safeChild(presetsDir(), `${sanitizeFilename(name)}.json`));
  return true;
}

/** Map SillyTavern preset field names to our GenerationParameters. */
export function mapSTPreset(raw) {
  const p = { ...DEFAULT_GENERATION_PARAMS };
  const map = {
    temp: 'temperature',
    temperature: 'temperature',
    top_p: 'top_p',
    top_k: 'top_k',
    top_a: 'top_a',
    min_p: 'min_p',
    typical_p: 'typical_p',
    tfs: 'tfs',
    rep_pen: 'repetition_penalty',
    repetition_penalty: 'repetition_penalty',
    freq_pen: 'frequency_penalty',
    frequency_penalty: 'frequency_penalty',
    presence_pen: 'presence_penalty',
    presence_penalty: 'presence_penalty',
    max_length: 'max_tokens',
    genamt: 'max_tokens',
    openai_max_tokens: 'max_tokens',
    max_context: 'context_size',
    openai_max_context: 'context_size',
    mirostat_mode: 'mirostat_mode',
    mirostat_tau: 'mirostat_tau',
    mirostat_eta: 'mirostat_eta',
    seed: 'seed',
  };
  for (const [stKey, ourKey] of Object.entries(map)) {
    if (raw[stKey] !== undefined && raw[stKey] !== null) p[ourKey] = raw[stKey];
  }
  // A preset that sets an explicit context wants that context, not auto
  if (raw.max_context != null || raw.openai_max_context != null) p.context_size_auto = false;
  if (Array.isArray(raw.stop_sequence)) p.stop_sequences = raw.stop_sequence;
  if (raw.stream !== undefined) p.stream_response = !!raw.stream;
  return p;
}

export function importPreset(filePath) {
  const raw = JSON.parse(fs.readFileSync(filePath, 'utf8'));
  const name = raw.name ?? path.basename(filePath, '.json');
  const preset = {
    name: name === 'Default' ? `${name} (imported)` : name,
    generationParams: raw.generationParams
      ? { ...DEFAULT_GENERATION_PARAMS, ...raw.generationParams }
      : mapSTPreset(raw),
  };
  savePreset(preset);
  return preset;
}

export function exportPreset(name, destPath) {
  const preset = listPresets().find((p) => p.name === name);
  if (!preset) throw new Error(t('errors.presetNotFound', { name }));
  fs.writeFileSync(destPath, JSON.stringify(preset, null, 2));
  return true;
}

// ---------------------------------------------------------------------------
// Data folder import

/** Upload file names the conversations in `chatDir` attach (extra.attachments[].file). */
async function referencedUploads(chatDir) {
  const names = new Set();
  for (const entry of fs.readdirSync(chatDir, { withFileTypes: true })) {
    if (entry.name.startsWith('.') || !entry.isFile() || !entry.name.toLowerCase().endsWith('.jsonl')) continue;
    let text;
    try {
      text = await fs.promises.readFile(path.join(chatDir, entry.name), 'utf8');
    } catch {
      continue;
    }
    for (const line of text.split('\n')) {
      if (!line.includes('"attachments"')) continue; // most lines carry none
      try {
        for (const a of JSON.parse(line)?.extra?.attachments ?? []) {
          if (typeof a?.file === 'string' && a.file) names.add(a.file);
        }
      } catch {}
    }
  }
  return names;
}

/**
 * Copy conversations, presets and library documents from another data
 * directory with the same layout, along with the uploads (attachments,
 * generated images) those conversations point at. Only chats/Assistant/*.jsonl,
 * presets/*.json, the text files under documents/ and the named files under
 * uploads/ are read; whatever else the folder holds is not this app's (its
 * index/ is derived data and is rebuilt here, never copied). Files that
 * already exist locally are left untouched (the local copy may be newer);
 * conversations, presets and documents among them are counted in `skipped`.
 * Returns { chats, presets, uploads, documents, skipped }.
 */
export async function importDataFolder(sourceDir) {
  const copied = { chats: 0, presets: 0, uploads: 0, documents: 0, skipped: 0 };
  // Asynchronous copies: a synchronous loop over many files would freeze the
  // window and stall in-flight streams for as long as it runs.
  const copyDir = async (src, dest, accept, counterKey) => {
    if (!fs.existsSync(src)) return;
    fs.mkdirSync(dest, { recursive: true });
    for (const entry of fs.readdirSync(src, { withFileTypes: true })) {
      if (entry.name.startsWith('.')) continue; // skip .DS_Store and friends
      if (!entry.isFile() || !accept(entry.name)) continue;
      try {
        await fs.promises.copyFile(path.join(src, entry.name), path.join(dest, entry.name), fs.constants.COPYFILE_EXCL);
        copied[counterKey]++;
      } catch (err) {
        if (err?.code !== 'EEXIST') throw err;
        copied.skipped++;
      }
    }
  };
  const sourceChats = path.join(sourceDir, 'chats', ASSISTANT_NAME);
  const withExtension = (ext) => (name) => name.toLowerCase().endsWith(ext);
  await copyDir(sourceChats, chatsDirFor(ASSISTANT_NAME), withExtension('.jsonl'), 'chats');
  await copyDir(path.join(sourceDir, 'presets'), presetsDir(), withExtension('.json'), 'presets');
  // The document library (memory.js): the same kinds of file it accepts itself
  await copyDir(path.join(sourceDir, 'documents'), path.join(dataDir(), 'documents'), isDocumentFile, 'documents');
  // Uploads of every conversation in the source, including the ones skipped
  // above: an earlier import may have brought the conversation without its
  // files. Best effort: a missing or unreadable upload leaves a broken image
  // in one message, which is no reason to fail the import.
  const sourceUploads = path.join(sourceDir, 'uploads');
  if (fs.existsSync(sourceChats) && fs.existsSync(sourceUploads)) {
    for (const name of await referencedUploads(sourceChats)) {
      if (name !== path.basename(name)) continue; // uploads are a flat folder
      try {
        const from = safeChild(sourceUploads, name);
        if (!(await fs.promises.lstat(from)).isFile()) continue;
        await fs.promises.copyFile(from, safeChild(uploadsDir(), name), fs.constants.COPYFILE_EXCL);
        copied.uploads++;
      } catch {}
    }
  }
  return copied;
}
