// Conversations on disk: chats/<folder>/<file>.jsonl. Line 1 is a JSON header
// (title, metadata), every other line one message: the SillyTavern chat
// format, which keeps files exchangeable with it.
//
// The app has one folder, chats/Assistant/ (ipc.js pins every call to it).
// The functions take the folder's name all the same: it is part of the file
// format's layout, and the tests use folders of their own.
//
// Reading and writing a conversation goes through one worker thread, in the
// order asked for (see "Chat I/O worker" below).

import fs from 'node:fs';
import path from 'node:path';
import crypto from 'node:crypto';
import { Worker } from 'node:worker_threads';
import { sanitizeFilename } from '../shared/filenames.js';
import { foldText, truncateChars } from '../shared/text.js';
import { t } from '../shared/i18n.js';
import { chatProviderIds } from '../shared/providers.js';
import { isCliAgent } from '../shared/cliAgents.js';
import { dataDir, safeChild, listedChild, removeFile, writeFileAtomic } from './dataFolder.js';


/** The folder `chats/<name>/`, the name made safe for a path. */
export function chatsDirFor(folder) {
  return safeChild(path.join(dataDir(), 'chats'), sanitizeFilename(folder));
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
const isRecord = (value) => !!value && typeof value === 'object' && !Array.isArray(value);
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
          if (isRecord(head)) {
            if (typeof head.mes === 'string') messages.push(head);
            else metadata = head;
          } else badLines++;
        } catch { badLines++; }
      }
      for (const line of lines.slice(1)) {
        // Everything after this point takes a message to be an object with a
        // text. A line that is valid JSON but no object (null, a number) is as
        // unreadable as a broken one; a message without a text gets an empty one.
        // memory.js (parseChatLines) counts messages by the same rule.
        try {
          const message = JSON.parse(line);
          if (!isRecord(message)) { badLines++; continue; }
          if (typeof message.mes !== 'string') message.mes = message.mes == null ? '' : JSON.stringify(message.mes);
          messages.push(message);
        } catch { badLines++; }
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
          if (isRecord(head)) {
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
          // Not writeSync, which can stop short without an error (see writeFileAtomic)
          fs.writeFileSync(fd, lines.join('\\n') + '\\n');
          fs.fsyncSync(fd);
        } finally {
          fs.closeSync(fd);
        }
        if (process.platform !== 'win32') {
          fs.renameSync(tmp, args.path);
        } else {
          const waitBuf = new Int32Array(new SharedArrayBuffer(4));
          for (let attempt = 0; ; attempt++) {
            try {
              fs.renameSync(tmp, args.path);
              break;
            } catch (err) {
              if (attempt >= 5 || (err?.code !== 'EPERM' && err?.code !== 'EBUSY' && err?.code !== 'EACCES')) throw err;
              Atomics.wait(waitBuf, 0, 0, 15 * (attempt + 1));
            }
          }
        }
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
        fs.writeFileSync(fd, lead + JSON.stringify(args.message) + '\\n');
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
    try {
      worker.postMessage({ id, op, args });
    } catch (err) {
      chatWorkerJobs.delete(id);
      if (!chatWorkerJobs.size) worker.unref();
      reject(err);
    }
  });
}

/** Resolves after every currently queued chat write has hit disk. */
function drainChatQueue() {
  return chatWorker && chatWorkerJobs.size ? chatWorkerCall('noop', {}) : Promise.resolve();
}

/** True while the worker has work queued or running (writes, and reads too: a quit waits for both). */
export function hasPendingChatWrites() {
  return !!chatWorker && chatWorkerJobs.size > 0;
}

/** How long quitting waits for queued chat writes, at most. */
export const QUIT_FLUSH_MS = 3000;

/**
 * Wait for every queued chat write to hit disk, for at most timeoutMs. Called
 * on the way out of the app (quit, update install), where the worker would
 * otherwise be killed mid-queue — so it never rejects and never waits longer
 * than the bound.
 */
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
// Refcount of in-flight deletes per path (file still on its way to the trash)
const deletesUnderWay = new Map();

/**
 * Whether a write to this conversation has to be dropped. A file that is there
 * although its delete has finished was put back by the user (out of the
 * trash): it is a conversation like any other again, and dropping what is
 * written in it would lose messages without a word.
 */
function isDeletedChat(full) {
  const key = tombstoneKey(full);
  if (!deletedChats.has(key)) return false;
  if ((deletesUnderWay.get(key) ?? 0) > 0 || !fs.existsSync(full)) return true;
  deletedChats.delete(key);
  return false;
}

/** A conversation file, whatever the case of its extension (a file copied from elsewhere may say .JSONL). */
const isChatFile = (name) => name.toLowerCase().endsWith('.jsonl');

/** How much of a conversation's last message the list shows. */
const PREVIEW_CHARS = 120;

// The chat list is rebuilt after every send/receive; without a cache that
// re-reads and re-parses every conversation file each time. Entries are keyed
// by mtime+size so any append or rewrite invalidates (mtime alone can collide
// within one millisecond under rapid writes). Uncached files are summarized
// by the chat worker: reading a multi-MB conversation would block the event
// loop, and going through the one FIFO queue means every cache update —
// summaries and the in-place refreshes after append/rewrite — is applied in
// the order the file actually changed.
const chatListCache = new Map(); // "<folder>/<file>" -> {stamp, entry}

/** The chats of one folder, newest first: [{ file, metadata, messageCount, mtime, preview }]. */
export async function listChats(folder) {
  const dir = chatsDirFor(folder);
  if (!fs.existsSync(dir)) return [];
  const out = [];
  for (const file of fs.readdirSync(dir)) {
    if (!isChatFile(file)) continue;
    try {
      const full = path.join(dir, file);
      if ((deletesUnderWay.get(tombstoneKey(full)) ?? 0) > 0) continue;
      const st = fs.statSync(full);
      const cacheKey = `${folder}/${file}`;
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
        preview: truncateChars(summary.preview, PREVIEW_CHARS),
      };
      chatListCache.set(cacheKey, { stamp: `${summary.mtimeMs}:${summary.size}`, entry });
      out.push(entry);
    } catch {}
  }
  out.sort((a, b) => b.mtime - a.mtime);
  return out;
}

/** Create an empty conversation in `folder` and return it: { file, metadata, messages: [] }. */
export function createChat(folder, userName) {
  const dir = chatsDirFor(folder);
  fs.mkdirSync(dir, { recursive: true });
  const file = `${sanitizeFilename(folder)} - ${chatTimestamp()}-${crypto.randomUUID().slice(0, 8)}.jsonl`;
  const metadata = {
    user_name: userName,
    character_name: folder,
    create_date: new Date().toISOString(),
    chat_metadata: {},
  };
  const full = path.join(dir, file);
  writeFileAtomic(full, JSON.stringify(metadata) + '\n');
  deletedChats.delete(tombstoneKey(full));
  return { file, metadata, messages: [] };
}

/** badLines counts message lines that could not be read as messages and were left out. */
export async function loadChat(folder, file) {
  const full = listedChild(chatsDirFor(folder), file);
  const { metadata, messages, badLines } = await chatWorkerCall('load', { path: full });
  return { file, metadata, messages, badLines };
}

/** Refresh a chat's list-cache entry in place from a completed write. */
function updateChatListCache(folder, file, st, apply) {
  const cached = chatListCache.get(`${folder}/${file}`);
  if (!cached) return;
  cached.stamp = `${st.mtimeMs}:${st.size}`;
  cached.entry.mtime = st.mtimeMs;
  apply(cached.entry);
}

/**
 * Add one message to the end of a conversation. Resolves true also when the
 * conversation was deleted this session: the write is dropped, not an error
 * (see deletedChats).
 */
export async function appendMessage(folder, file, message) {
  const full = listedChild(chatsDirFor(folder), file);
  if (isDeletedChat(full)) return true; // chat was deleted — nothing to write to
  const st = await chatWorkerCall('append', { path: full, message });
  // Update the list cache in place: the sidebar refreshes after every send,
  // and re-reading a multi-MB file just to bump the count and preview is the
  // hottest storage path in the app.
  updateChatListCache(folder, file, st, (entry) => {
    entry.messageCount += 1;
    entry.preview = truncateChars(message.mes ?? '', PREVIEW_CHARS);
  });
  return true;
}

/** Rewrite the whole chat file (used after edits, swipes, deletions). */
export async function rewriteChat(folder, file, metadata, messages) {
  const full = listedChild(chatsDirFor(folder), file);
  if (isDeletedChat(full)) return true; // chat was deleted — a rewrite would resurrect it
  const st = await chatWorkerCall('rewrite', { path: full, metadata, messages });
  updateChatListCache(folder, file, st, (entry) => {
    entry.metadata = metadata;
    entry.messageCount = messages.length;
    entry.preview = truncateChars(messages.at(-1)?.mes ?? '', PREVIEW_CHARS);
  });
  return true;
}

/** Delete a conversation (to the OS trash where there is one). Later writes to it are dropped. */
export async function deleteChat(folder, file) {
  const full = listedChild(chatsDirFor(folder), file);
  const key = tombstoneKey(full);
  // Tombstone first: writes arriving while the queue drains or the file is
  // on its way to the trash are dropped rather than recreating it
  deletedChats.add(key);
  deletesUnderWay.set(key, (deletesUnderWay.get(key) ?? 0) + 1);
  try {
    await drainChatQueue(); // a queued rewrite must not resurrect the file
    await removeFile(full);
  } catch (err) {
    // Still on disk — it must stay writable (unless another delete succeeded)
    if (fs.existsSync(full)) deletedChats.delete(key);
    throw err;
  } finally {
    const remaining = (deletesUnderWay.get(key) ?? 1) - 1;
    if (remaining > 0) deletesUnderWay.set(key, remaining);
    else deletesUnderWay.delete(key);
  }
  chatListCache.delete(`${folder}/${file}`);
  return true;
}

/**
 * A conversation file was put in place by something other than this module
 * (a data folder import): it is a conversation like any other again, even if
 * one of the same name was deleted earlier in this session.
 */
export function chatFileArrived(folder, file) {
  deletedChats.delete(tombstoneKey(listedChild(chatsDirFor(folder), file)));
  chatListCache.delete(`${folder}/${file}`);
}

const SEARCH_LIMIT = 200;
let searchGeneration = 0; // a newer search supersedes any still-running one

/**
 * Search the messages of every chat in one folder (nothing is searched
 * without a folder name). Case- and accent-insensitive ("jose" matches
 * "José"). Results: [{ file, index, title, name, isUser, snippet }], at most
 * SEARCH_LIMIT. Note the argument order: the query comes first here.
 *
 * Asynchronous and chunked: the corpus can be arbitrarily large, so the scan
 * yields to the event loop between files (streams and other IPC keep flowing)
 * and stops as soon as a newer search starts (searches arrive per keystroke).
 */
export async function searchChats(query, folder) {
  const generation = ++searchGeneration;
  const q = foldText(query);
  const results = [];
  if (!folder) return results;
  const dir = sanitizeFilename(folder);
  const dirPath = path.join(dataDir(), 'chats', dir);
  if (!fs.existsSync(dirPath)) return results;
  for (const file of fs.readdirSync(dirPath)) {
    if (!isChatFile(file)) continue;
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
            file,
            index,
            // The conversation's own title, when it has one
            title: typeof metadata.title === 'string' ? metadata.title : '',
            name: m.name,
            isUser: !!m.is_user,
            snippet: snippetAround(m.mes, q),
          });
          if (results.length >= SEARCH_LIMIT) return results;
        }
      }
    } catch {}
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

export async function exportChatMarkdown(folder, file, destPath) {
  const { metadata, messages } = await loadChat(folder, file);
  // Array + join, not += — string concat over a huge chat is quadratic
  const parts = [`# ${metadata.character_name ?? folder}\n\n`];
  for (const m of messages) {
    parts.push(`**${m.name}** (${m.send_date ?? ''})\n\n${m.mes}\n\n---\n\n`);
  }
  fs.writeFileSync(destPath, parts.join(''));
  return true;
}

export async function exportChatJSONL(folder, file, destPath) {
  await drainChatQueue(); // the copy must include any write still in flight
  fs.copyFileSync(listedChild(chatsDirFor(folder), file), destPath);
  return true;
}

/**
 * What this app itself keeps in a conversation's header (title, instructions,
 * model, compression summary), taken from an imported one: an exported
 * conversation comes back as it was. Anything of another shape is left out.
 * The summary stands in for messages by their index, so it is only good when
 * every message of the file was read (`complete`).
 */
function ownMetadata(header, messageCount, complete) {
  const own = {};
  if (typeof header.title === 'string' && header.title.trim()) own.title = header.title;
  const note = header.authorsNote;
  if (typeof note?.text === 'string' && note.text.trim()) {
    own.authorsNote = { text: note.text, depth: Number.isInteger(note.depth) && note.depth >= 0 ? note.depth : 4 };
  }
  const { provider, model } = header.model ?? {};
  const canChat = isCliAgent(provider) || (typeof provider === 'string' && chatProviderIds().includes(provider));
  if (canChat && typeof model === 'string') own.model = { provider, model };
  const { text, upToIndex } = header.summary ?? {};
  if (complete && typeof text === 'string' && text.trim() && Number.isInteger(upToIndex) && upToIndex > 0 && upToIndex <= messageCount) {
    own.summary = { text, upToIndex };
  }
  return own;
}

/**
 * Import a SillyTavern-format JSONL chat. Line 1 is the metadata header
 * (headerless files — every line a message — are tolerated). Returns
 * { file, badLines }: the new chat's file name, and how many lines could not
 * be read as messages and were left out.
 */
export function importChatJSONL(folder, sourcePath) {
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
      name: m.name ?? (m.is_user ? header.user_name ?? 'User' : folder),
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
  const dir = chatsDirFor(folder);
  fs.mkdirSync(dir, { recursive: true });
  const file = `${sanitizeFilename(folder)} - imported ${chatTimestamp()}-${crypto.randomUUID().slice(0, 8)}.jsonl`;
  const metadata = {
    user_name: header.user_name ?? 'User',
    character_name: folder,
    create_date: header.create_date ?? new Date().toISOString(),
    chat_metadata: header.chat_metadata ?? {},
    ...ownMetadata(header, messages.length, badLines === 0),
  };
  const lines = [JSON.stringify(metadata), ...messages.map((m) => JSON.stringify(m))];
  const full = path.join(dir, file);
  writeFileAtomic(full, lines.join('\n') + '\n');
  deletedChats.delete(tombstoneKey(full));
  return { file, badLines };
}
