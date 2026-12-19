// Local recall: a full-text index over the user's conversations and a small
// library of documents, searched on every send so the model can be handed the
// passages that bear on the question, whichever provider answers it.
//
// The index is derived data. The conversations (chats/Assistant/*.jsonl) and
// the files under documents/ are the truth; index/memory.db can be deleted at
// any time and is rebuilt from them. Nothing here talks to the network.
//
// Retrieval is lexical: SQLite FTS5 ranked by BM25, from the SQLite built into
// the runtime (node:sqlite), so there is no dependency and no model to
// download. Words are matched without regard to case or accents, and English
// ones by their stem ("migrations" finds "migration"). Text in scripts written
// without spaces (Japanese, Chinese, Thai) is split into words with
// Intl.Segmenter before it is indexed or searched.

import fs from 'node:fs';
import path from 'node:path';
import { dataDir, assistantChatsDir, documentsDir, safeChild, listedChild, removeFile } from './dataFolder.js';
import { sanitizeFilename } from '../shared/filenames.js';
import { truncateChars } from '../shared/text.js';
import { t } from '../shared/i18n.js';
import { DOCUMENT_EXTENSIONS, isDocumentFile } from '../shared/documentTypes.js';

const SCHEMA_VERSION = '1';
/** Target size of one indexed passage, in characters. */
export const CHUNK_CHARS = 1200;
const MAX_DOCUMENT_BYTES = 5 * 1024 * 1024;
const MAX_QUERY_TERMS = 24;
const CANDIDATES = 60; // ranked rows looked at before the relevance gate
const PER_SOURCE = 2; // passages one conversation or document may contribute
const CONTEXT_CHARS = 400; // of the reply shown with a question that was hit
const QUESTION_CHARS = 400; // of the question indexed with each passage of its reply
const TAIL_BYTES = 64;

/** File-dialog filter for the document picker. */
export function documentExtensions() {
  return [...DOCUMENT_EXTENSIONS];
}

// ---------------------------------------------------------------------------
// Text: segmentation, terms, chunking (pure functions)

// Kana, CJK ideographs, Thai: scripts with no spaces between words
const UNSPACED = /[฀-๿぀-ヿ㐀-䶿一-鿿豈-﫿]/;
const HAN = /^[㐀-䶿一-鿿豈-﫿]$/;
let segmenter = null;

/**
 * The text as the index sees it: unchanged where words are already separated,
 * with a space after each word in scripts that run them together.
 */
export function segmentText(text) {
  const s = String(text ?? '');
  if (!UNSPACED.test(s)) return s;
  segmenter ??= new Intl.Segmenter(undefined, { granularity: 'word' });
  let out = '';
  for (const part of segmenter.segment(s)) out += part.isWordLike ? `${part.segment} ` : part.segment;
  return out;
}

/**
 * Lower-cased words of a text, Latin accents removed ("José" → "jose"). Marks
 * of other scripts stay: a kana voicing mark is part of the letter. The FTS
 * tokenizer does its own folding on top; this one is for telling a question's
 * words apart and dropping the empty ones.
 */
export function tokens(text) {
  return segmentText(text)
    .normalize('NFD')
    .replace(/[\u0300-\u036f]+/g, '')
    .normalize('NFC')
    .toLowerCase()
    .split(/[^\p{L}\p{N}\p{M}]+/u)
    .filter(Boolean);
}

// Words that say nothing about the subject: function words, and the small
// talk a message is wrapped in ("thanks", "please", "ok"). A question made
// only of these searches for nothing. Without the small talk on the list,
// "thanks, and how about that?" would recall every passage with a "thanks".
const STOPWORDS = new Set(
  (
    'a an and are as at be been but by can could did do does for from had has have how i if in into is it its me my no not ' +
    'of on or our so than that the their them then there these they this to was we were what when where which who why will ' +
    'with would you your about also any just more most some such very ' +
    'thanks thank please ok okay yes yeah yep nope hi hello hey sure great good nice cool right well now here again ' +
    'tell give show explain help need want know think like make let get got going one thing things ' +
    'el la los las un una unos unas y o de del al en que es son por para con se su sus lo le les como mas pero si ya me mi te tu ' +
    'gracias favor hola vale bueno bien eso esto esta este hay muy ' +
    'ありがとう お願い ください です ます こと それ これ あれ ある いる する ' +
    '谢谢 请 什么 怎么 这个 那个 可以 一下'
  ).split(' ')
);

/** The distinct words of a question worth searching for, in order of appearance. */
export function queryTerms(text) {
  const out = [];
  const seen = new Set();
  for (const term of tokens(text)) {
    if (seen.has(term) || STOPWORDS.has(term)) continue;
    // A single letter or kana is a particle or noise; a single ideograph can be a word
    if ([...term].length === 1 && !HAN.test(term) && !/\p{N}/u.test(term)) continue;
    seen.add(term);
    out.push(term);
    if (out.length >= MAX_QUERY_TERMS) break;
  }
  return out;
}

/** Cut `s` at or before `max` characters without splitting a surrogate pair. */
function cutAt(s, max) {
  let end = max;
  const code = s.charCodeAt(end - 1);
  if (code >= 0xd800 && code <= 0xdbff) end--;
  return end;
}

/**
 * Split a text into passages of about `max` characters, on paragraph breaks
 * where there are any, then on line and sentence ends, and only then mid-text.
 */
export function chunkText(text, max = CHUNK_CHARS) {
  const chunks = [];
  let current = '';
  const flush = () => {
    if (current.trim()) chunks.push(current.trim());
    current = '';
  };
  const add = (piece, joiner) => {
    if (current && current.length + joiner.length + piece.length > max) flush();
    current = current ? current + joiner + piece : piece;
  };
  for (const paragraph of String(text ?? '').split(/\n\s*\n/)) {
    if (!paragraph.trim()) continue;
    if (paragraph.length <= max) {
      add(paragraph, '\n\n');
      continue;
    }
    // A paragraph longer than a passage: fill passages line by line, and
    // break a line that is itself too long at a sentence end or a space
    for (const line of paragraph.split('\n')) {
      let rest = line;
      while (rest.length > max) {
        const window = rest.slice(0, cutAt(rest, max));
        const sentence = Math.max(window.lastIndexOf('. '), window.lastIndexOf('。'), window.lastIndexOf('? '), window.lastIndexOf('! '));
        const space = window.lastIndexOf(' ');
        const at = sentence > max / 2 ? sentence + 1 : space > max / 2 ? space : window.length;
        add(rest.slice(0, at), '\n');
        flush();
        rest = rest.slice(at).trimStart();
      }
      if (rest.trim()) add(rest, '\n');
    }
  }
  flush();
  return chunks;
}

/**
 * Read a conversation file the way storage.js does (a header line, then one
 * message per line; a line that is no message object is skipped and takes no
 * index), and
 * keep what is worth indexing. `seq` is the message's index in the chat.
 */
export function parseChatLines(lines, { startSeq = 0, hasHeader = true } = {}) {
  let title = '';
  let seq = startSeq;
  const messages = [];
  const take = (m) => {
    if (!m || typeof m !== 'object' || Array.isArray(m)) return;
    if (typeof m.mes === 'string' && m.mes.trim() && !m.is_system) {
      messages.push({ seq, role: m.is_user ? 'user' : 'assistant', date: typeof m.send_date === 'string' ? m.send_date : '', text: m.mes });
    }
    seq++;
  };
  lines.forEach((line, i) => {
    let parsed;
    try {
      parsed = JSON.parse(line);
    } catch {
      return;
    }
    if (i === 0 && hasHeader) {
      if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) return;
      if (typeof parsed.mes === 'string') take(parsed); // no header: the file starts with a message
      else if (typeof parsed.title === 'string') title = parsed.title;
      return;
    }
    take(parsed);
  });
  return { title, messages, nextSeq: seq };
}

// ---------------------------------------------------------------------------
// Database

let db = null;
let dbFor = null; // the data folder `db` belongs to

function indexDir() {
  return path.join(dataDir(), 'index');
}
function dbPath() {
  return path.join(indexDir(), 'memory.db');
}

function openDatabase() {
  // Looked up at first use, not imported: a runtime without it must still
  // start, with recall reporting itself unavailable.
  const sqlite = process.getBuiltinModule?.('node:sqlite');
  if (!sqlite?.DatabaseSync) throw new Error(t('errors.memoryUnavailable'));
  fs.mkdirSync(indexDir(), { recursive: true });
  const open = () => {
    const handle = new sqlite.DatabaseSync(dbPath());
    try {
      handle.exec('PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL;');
      handle.exec(`
        CREATE TABLE IF NOT EXISTS meta(key TEXT PRIMARY KEY, value TEXT);
        CREATE TABLE IF NOT EXISTS sources(
          id INTEGER PRIMARY KEY,
          kind TEXT NOT NULL,
          ref TEXT NOT NULL,
          title TEXT NOT NULL DEFAULT '',
          size INTEGER NOT NULL DEFAULT 0,
          mtime REAL NOT NULL DEFAULT 0,
          tail TEXT NOT NULL DEFAULT '',
          next_seq INTEGER NOT NULL DEFAULT 0,
          UNIQUE(kind, ref)
        );
        CREATE TABLE IF NOT EXISTS chunks(
          id INTEGER PRIMARY KEY,
          source_id INTEGER NOT NULL,
          seq INTEGER NOT NULL,
          part INTEGER NOT NULL,
          role TEXT NOT NULL DEFAULT '',
          date TEXT NOT NULL DEFAULT '',
          body TEXT NOT NULL,
          raw TEXT,
          lead INTEGER NOT NULL DEFAULT 0
        );
        CREATE INDEX IF NOT EXISTS chunks_source ON chunks(source_id, seq, part);
        CREATE VIRTUAL TABLE IF NOT EXISTS fts USING fts5(
          body, content='chunks', content_rowid='id', tokenize='porter unicode61 remove_diacritics 2'
        );
      `);
      const version = handle.prepare("SELECT value FROM meta WHERE key = 'schema'").get()?.value;
      if (version && version !== SCHEMA_VERSION) throw new Error('schema changed');
      handle.prepare("INSERT OR REPLACE INTO meta(key, value) VALUES ('schema', ?)").run(SCHEMA_VERSION);
    } catch (err) {
      // Not usable (damaged, or another version's): let go of the file
      // before it is replaced. Windows will not delete a file that is open.
      try {
        handle.close();
      } catch {}
      throw err;
    }
    return handle;
  };
  try {
    return open();
  } catch (err) {
    if (err.message === t('errors.memoryUnavailable')) throw err;
    // Damaged, or written by another version: it is derived data, start over
    removeDatabaseFiles();
    return open();
  }
}

function removeDatabaseFiles() {
  // Retried: on Windows a file just closed can stay locked for a moment (a virus scanner, the indexer)
  for (const suffix of ['', '-wal', '-shm']) fs.rmSync(dbPath() + suffix, { force: true, maxRetries: 5, retryDelay: 100 });
}

function database() {
  if (db && dbFor !== dataDir()) closeMemory();
  if (!db) {
    db = openDatabase();
    dbFor = dataDir();
  }
  return db;
}

/** Release the index file (quit, tests). It reopens on the next use. */
export function closeMemory() {
  try {
    db?.close();
  } catch {}
  db = null;
  dbFor = null;
}

function transaction(fn) {
  const d = database();
  d.exec('BEGIN');
  try {
    const result = fn(d);
    d.exec('COMMIT');
    return result;
  } catch (err) {
    try {
      d.exec('ROLLBACK');
    } catch {}
    throw err;
  }
}

/** Remove a source's passages (all, or those of messages from `fromSeq` on). */
function deleteChunks(d, sourceId, fromSeq = 0) {
  const rows = d.prepare('SELECT id, body FROM chunks WHERE source_id = ? AND seq >= ?').all(sourceId, fromSeq);
  const unindex = d.prepare("INSERT INTO fts(fts, rowid, body) VALUES ('delete', ?, ?)");
  for (const row of rows) unindex.run(row.id, row.body);
  d.prepare('DELETE FROM chunks WHERE source_id = ? AND seq >= ?').run(sourceId, fromSeq);
}

/**
 * Index passages: [{ seq, role, date, text, question }]. A reply is indexed
 * together with the question it answers (`question`, shortened): the
 * question names the subject, the reply holds the answer, and a search has to
 * find the two as one. `lead` is where the passage's own text starts.
 */
function insertPassages(d, sourceId, passages) {
  const insert = d.prepare('INSERT INTO chunks(source_id, seq, part, role, date, body, raw, lead) VALUES (?, ?, ?, ?, ?, ?, ?, ?)');
  const index = d.prepare('INSERT INTO fts(rowid, body) VALUES (?, ?)');
  for (const p of passages) {
    const question = p.question ? truncateChars(p.question.replace(/\s+/g, ' ').trim(), QUESTION_CHARS) : '';
    const prefix = question ? `${question}\n\n` : '';
    chunkText(p.text).forEach((piece, part) => {
      const full = prefix + piece;
      const body = segmentText(full);
      // The original is kept only where segmentation changed the text
      const { lastInsertRowid } = insert.run(sourceId, p.seq, part, p.role ?? '', p.date ?? '', body, body === full ? null : full, prefix.length);
      index.run(lastInsertRowid, body);
    });
  }
}

/** A stored passage's parts: the question indexed with it (if any) and its own text. */
function passageText(row) {
  const full = row.raw ?? row.body;
  return { question: full.slice(0, row.lead).trim(), text: full.slice(row.lead) };
}

/**
 * Give each reply the question before it. `earlier(seq)` supplies a question
 * that is not among `messages` (it was indexed on an earlier pass).
 */
function withQuestions(messages, earlier = () => '') {
  const bySeq = new Map(messages.map((m) => [m.seq, m]));
  return messages.map((m) => {
    if (m.role !== 'assistant') return m;
    const asked = bySeq.get(m.seq - 1);
    const question = asked ? (asked.role === 'user' ? asked.text : '') : earlier(m.seq - 1);
    return question ? { ...m, question } : m;
  });
}

function sourceRow(d, kind, ref) {
  return d.prepare('SELECT * FROM sources WHERE kind = ? AND ref = ?').get(kind, ref);
}

function forget(kind, ref) {
  if (!db && !fs.existsSync(dbPath())) return;
  transaction((d) => {
    const row = sourceRow(d, kind, ref);
    if (!row) return;
    deleteChunks(d, row.id);
    d.prepare('DELETE FROM sources WHERE id = ?').run(row.id);
  });
}

/** Drop a deleted conversation from the index at once: it must not be recalled again. */
export function forgetChat(file) {
  forget('chat', String(file));
}

// ---------------------------------------------------------------------------
// Indexing

function tailOf(buffer) {
  return buffer.subarray(Math.max(0, buffer.length - TAIL_BYTES)).toString('hex');
}

function splitLines(text) {
  return text.split('\n').filter((line) => line.trim());
}

function isCorruptError(err) {
  return err?.errcode === 11 || /database disk image is malformed|corrupt/i.test(err?.message ?? '');
}

/** Bytes [from, to) of a file. */
function readRange(full, from, to) {
  const fd = fs.openSync(full, 'r');
  try {
    const length = Math.max(0, to - from);
    const buffer = Buffer.alloc(length);
    let offset = 0;
    while (offset < length) {
      const read = fs.readSync(fd, buffer, offset, length - offset, from + offset);
      if (read === 0) break;
      offset += read;
    }
    return offset === length ? buffer : buffer.subarray(0, offset);
  } finally {
    fs.closeSync(fd);
  }
}

/**
 * The end of the indexed part of a conversation that has only grown since: the
 * part that was indexed (`known`) is still there byte for byte. Null when it is
 * not, or when the file has not grown.
 */
function indexedEnd(full, known, stat) {
  if (!(known.size > 0 && stat.size > known.size)) return null;
  const end = readRange(full, known.size - Math.min(TAIL_BYTES, known.size), known.size);
  return end.toString('hex') === known.tail && end[end.length - 1] === 0x0a ? end : null;
}

/**
 * Bring one conversation's passages up to date. A conversation mostly grows
 * by appended lines: when the part already indexed is still there byte for
 * byte, only the new lines are read. Anything else (an edit, a delete, a
 * rewrite) re-reads the file.
 */
async function indexChat(file, stat) {
  const full = path.join(assistantChatsDir(), file);
  const d = database();
  const known = sourceRow(d, 'chat', file);
  if (known && known.size === stat.size && known.mtime === stat.mtimeMs) return false;

  if (known) {
    const before = indexedEnd(full, known, stat);
    if (before) {
      const added = readRange(full, known.size, stat.size);
      // A line still being written has no newline yet: leave it for next time
      const end = added.lastIndexOf(0x0a) + 1;
      if (end === 0) return false;
      const complete = added.subarray(0, end);
      const { messages, nextSeq } = parseChatLines(splitLines(complete.toString('utf8')), { startSeq: known.next_seq, hasHeader: false });
      const stored = d.prepare("SELECT body, raw, lead FROM chunks WHERE source_id = ? AND seq = ? AND part = 0 AND role = 'user'");
      const earlier = (seq) => {
        const row = stored.get(known.id, seq);
        return row ? passageText(row).text : '';
      };
      const firstUser = !known.title ? messages.find((m) => m.role === 'user') : null;
      const derivedTitle = firstUser ? truncateChars(firstUser.text.replace(/\s+/g, ' ').trim(), 64) : known.title;
      transaction((tx) => {
        insertPassages(tx, known.id, withQuestions(messages, earlier));
        tx.prepare('UPDATE sources SET title = ?, size = ?, mtime = ?, tail = ?, next_seq = ? WHERE id = ?').run(
          derivedTitle,
          known.size + end,
          end === added.length ? stat.mtimeMs : 0, // a partial line remains: look again
          tailOf(Buffer.concat([before, complete])),
          nextSeq,
          known.id
        );
      });
      return true;
    }
  }

  // The whole file, an unfinished last line included: a line still being
  // written does not parse and is skipped, and because the indexed part then
  // does not end in a newline, the next change re-reads the file.
  const buffer = await fs.promises.readFile(full);
  // The conversation may have been deleted while the file was being read (its
  // index entry went with it, see forgetChat): then there is nothing to index
  if (!fs.existsSync(full)) return false;
  const { title, messages, nextSeq } = parseChatLines(splitLines(buffer.toString('utf8')));
  const firstUser = messages.find((m) => m.role === 'user');
  transaction((tx) => {
    // Looked up again, not taken from before the read: an entry removed in
    // the meantime must not have passages written under its old id, which the
    // next new source could be given
    let id = sourceRow(tx, 'chat', file)?.id;
    if (id) deleteChunks(tx, id);
    else id = tx.prepare("INSERT INTO sources(kind, ref) VALUES ('chat', ?)").run(file).lastInsertRowid;
    insertPassages(tx, id, withQuestions(messages));
    tx.prepare('UPDATE sources SET title = ?, size = ?, mtime = ?, tail = ?, next_seq = ? WHERE id = ?').run(
      title || truncateChars(firstUser?.text.replace(/\s+/g, ' ').trim() ?? '', 64),
      buffer.length,
      stat.mtimeMs,
      tailOf(buffer),
      nextSeq,
      id
    );
  });
  return true;
}

function indexDocument(file, stat) {
  const d = database();
  const known = sourceRow(d, 'doc', file);
  if (known && known.size === stat.size && known.mtime === stat.mtimeMs) return false;
  const text = fs.readFileSync(path.join(documentsDir(), file), 'utf8');
  transaction((tx) => {
    let id = known?.id;
    if (id) deleteChunks(tx, id);
    else id = tx.prepare("INSERT INTO sources(kind, ref) VALUES ('doc', ?)").run(file).lastInsertRowid;
    insertPassages(tx, id, chunkText(text).map((piece, seq) => ({ seq, text: piece })));
    tx.prepare('UPDATE sources SET title = ?, size = ?, mtime = ? WHERE id = ?').run(file, stat.size, stat.mtimeMs, id);
  });
  return true;
}

/** Regular files of a folder that `accept` lets through, with their stats. */
function listFiles(dir, accept) {
  let entries;
  try {
    entries = fs.readdirSync(dir, { withFileTypes: true });
  } catch {
    return [];
  }
  const out = [];
  for (const entry of entries) {
    if (entry.name.startsWith('.') || !entry.isFile() || !accept(entry.name)) continue;
    try {
      out.push({ file: entry.name, stat: fs.statSync(path.join(dir, entry.name)) });
    } catch {}
  }
  return out;
}

const isChatFile = (name) => name.toLowerCase().endsWith('.jsonl');

let syncing = null;
let syncAgain = false;

async function runSync() {
  const d = database();
  const present = { chat: listFiles(assistantChatsDir(), isChatFile), doc: listFiles(documentsDir(), isDocumentFile) };
  // Files that are gone take their passages with them
  for (const kind of ['chat', 'doc']) {
    const names = new Set(present[kind].map((f) => f.file));
    for (const row of d.prepare('SELECT ref FROM sources WHERE kind = ?').all(kind)) {
      if (!names.has(row.ref)) forget(kind, row.ref);
    }
  }
  let changed = 0;
  for (const { file, stat } of present.chat) {
    try {
      if (await indexChat(file, stat)) {
        changed++;
        // One file per turn of the event loop: a first run over a long
        // history must not freeze the window or stall a streaming reply
        await new Promise((resolve) => setImmediate(resolve));
      }
    } catch (err) {
      console.warn(`[memory] could not index ${file}: ${err?.message ?? err}`);
    }
  }
  for (const { file, stat } of present.doc) {
    try {
      if (indexDocument(file, stat)) {
        changed++;
        await new Promise((resolve) => setImmediate(resolve));
      }
    } catch (err) {
      console.warn(`[memory] could not index ${file}: ${err?.message ?? err}`);
    }
  }
  return changed;
}

/**
 * Bring the index in line with the files on disk. Cheap when nothing changed
 * (one stat per file). Calls made while a run is under way are folded into
 * one follow-up run.
 */
export function syncIndex() {
  if (syncing) {
    syncAgain = true;
    return syncing;
  }
  syncing = (async () => {
    try {
      let changed;
      try {
        changed = await runSync();
      } catch (err) {
        if (!isCorruptError(err)) throw err;
        // Runtime corruption (e.g. damaged FTS5/leaf page): drop and rebuild once
        closeMemory();
        removeDatabaseFiles();
        changed = await runSync();
      }
      while (syncAgain) {
        syncAgain = false;
        changed += await runSync();
      }
      return changed;
    } finally {
      syncing = null;
      syncAgain = false;
    }
  })();
  return syncing;
}

let syncTimer = null;

/** Sync shortly, off the path of whatever asked (the start of the app, an import). */
export function scheduleSync(delayMs = 1500) {
  clearTimeout(syncTimer);
  syncTimer = setTimeout(() => {
    syncIndex().catch((err) => console.warn(`[memory] sync failed: ${err?.message ?? err}`));
  }, delayMs);
  syncTimer.unref?.();
}

/** Throw the index away and build it again from the files. */
export async function rebuildIndex() {
  clearTimeout(syncTimer);
  await syncing?.catch(() => {});
  closeMemory();
  removeDatabaseFiles();
  await syncIndex();
  return status();
}

export function status() {
  // Looking at the numbers must not create an index nobody asked for
  if (!db && !fs.existsSync(dbPath())) return { conversations: 0, documents: 0, passages: 0, indexing: !!syncing };
  const d = database();
  const count = (sql, ...args) => d.prepare(sql).get(...args).n;
  return {
    conversations: count("SELECT COUNT(*) n FROM sources WHERE kind = 'chat'"),
    documents: count("SELECT COUNT(*) n FROM sources WHERE kind = 'doc'"),
    passages: count('SELECT COUNT(*) n FROM chunks'),
    indexing: !!syncing,
  };
}

// ---------------------------------------------------------------------------
// Documents

export function listDocuments() {
  const indexed = new Map();
  if (db || fs.existsSync(dbPath())) {
    const rows = database()
      .prepare("SELECT s.ref, COUNT(c.id) n FROM sources s LEFT JOIN chunks c ON c.source_id = s.id WHERE s.kind = 'doc' GROUP BY s.id")
      .all();
    for (const row of rows) indexed.set(row.ref, row.n);
  }
  return listFiles(documentsDir(), isDocumentFile)
    .map(({ file, stat }) => ({ file, size: stat.size, mtime: stat.mtimeMs, passages: indexed.get(file) ?? 0 }))
    .sort((a, b) => a.file.localeCompare(b.file));
}

/** A name not yet taken in the documents folder: "notes.md", "notes (2).md", … */
function freeDocumentName(name) {
  const ext = path.extname(name);
  const stem = name.slice(0, name.length - ext.length);
  let candidate = name;
  for (let n = 2; fs.existsSync(path.join(documentsDir(), candidate)); n++) candidate = `${stem} (${n})${ext}`;
  return candidate;
}

/**
 * Copy a text file into the document library and index it. The copy is the
 * library's own: later changes to the original are not followed.
 */
export function addDocument(sourcePath) {
  // Leading dots are skipped by listFiles() (so .DS_Store / AppleDouble stay
  // hidden), so normalize dotfile documents like .eslintrc.json before storing.
  const name = sanitizeFilename(path.basename(sourcePath)).replace(/^\.+/, '_');
  if (!isDocumentFile(name)) throw new Error(t('errors.documentUnsupported', { name }));
  const stat = fs.statSync(sourcePath);
  if (!stat.isFile()) throw new Error(t('errors.documentUnsupported', { name }));
  if (stat.size > MAX_DOCUMENT_BYTES) throw new Error(t('errors.documentTooLarge', { name, mb: MAX_DOCUMENT_BYTES / 1024 / 1024 }));
  const buffer = fs.readFileSync(sourcePath);
  // A NUL byte means this is not text, whatever the extension says
  if (buffer.subarray(0, 8192).includes(0)) throw new Error(t('errors.documentUnsupported', { name }));
  fs.mkdirSync(documentsDir(), { recursive: true });
  const file = freeDocumentName(name);
  const dest = safeChild(documentsDir(), file);
  fs.writeFileSync(dest, buffer, { flag: 'wx' });
  indexDocument(file, fs.statSync(dest));
  return { file };
}

export async function removeDocument(file) {
  const full = listedChild(documentsDir(), file);
  if (fs.existsSync(full)) await removeFile(full);
  forget('doc', path.basename(full));
  return true;
}

// ---------------------------------------------------------------------------
// Search

/**
 * Whether the passages of a source can be used: true when its file is as it was
 * indexed (or has only grown), false when it has changed since (what was
 * indexed may be text the user has edited or deleted), null when it is gone.
 */
function sourceIsCurrent(row) {
  const full = path.join(row.kind === 'chat' ? assistantChatsDir() : documentsDir(), row.ref);
  try {
    const stat = fs.statSync(full);
    if (row.size === stat.size && row.mtime === stat.mtimeMs) return true;
    return row.kind === 'chat' && !!indexedEnd(full, row, stat);
  } catch {
    return null;
  }
}

/** How long a send waits for the index to catch up, at most. Only a first run over a long history needs more. */
const CATCH_UP_MS = 1500;

/**
 * search() on an index that has caught up with the files: a reply that has just
 * landed is found, and a message that was just deleted is not. When catching up
 * takes longer than `waitMs` it goes on in the background and the search runs on
 * what there is; search() itself leaves out whatever has changed since.
 */
export async function recall(options, { waitMs = CATCH_UP_MS } = {}) {
  let timer;
  const bound = new Promise((resolve) => {
    timer = setTimeout(resolve, waitMs);
  });
  try {
    await Promise.race([syncIndex(), bound]);
  } catch (err) {
    console.warn(`[memory] sync failed: ${err?.message ?? err}`);
  } finally {
    clearTimeout(timer);
  }
  try {
    return search(options);
  } catch (err) {
    if (!isCorruptError(err)) throw err;
    // Runtime corruption on a leaf/FTS page: rebuild the derived index once
    await rebuildIndex();
    return search(options);
  }
}

/**
 * Passages that bear on `query`, best first:
 * [{ kind: 'chat'|'doc', ref, title, seq, role, date, text, context }].
 * `ref` is the conversation or document file; `seq` the message index (or
 * the passage number in a document); `context` the other half of a
 * conversation hit ({ role, text }, shortened): the question a reply
 * answered, or the start of the reply to a question. `exclude` = { file, fromSeq } leaves out messages of one
 * conversation from that index on: the ones the prompt already carries.
 *
 * A passage has to cover an informative part of the question, not just share
 * a word with it: each term weighs as much as it is rare in the index, and a
 * passage needs half of the question's total weight, or two of its
 * distinctive words. Without that gate nearly every message would drag
 * something in.
 */
export function search({ query, conversations = true, documents = true, exclude = null, limit = 6 } = {}) {
  const kinds = [conversations && 'chat', documents && 'doc'].filter(Boolean);
  const terms = queryTerms(query);
  if (!kinds.length || !terms.length) return [];
  if (!db && !fs.existsSync(dbPath())) return [];
  const d = database();
  const excluded = exclude?.file ? String(exclude.file) : '';
  const excludedFrom = exclude?.fromSeq ?? 0;

  // What the prompt already carries is left out of the counts too. The question
  // itself is among it: counted, it would make every one of its words look like
  // one the index knows, and a rare one at that. Both corpus size and term
  // document frequencies are scoped to the enabled kinds so a disabled kind
  // cannot distort rarity or the small-index threshold.
  const kindPlaceholders = kinds.map(() => '?').join(', ');
  const carried = conversations && excluded ? sourceRow(d, 'chat', excluded)?.id : undefined;
  const isCarried = 'SELECT id FROM chunks WHERE source_id = ? AND seq >= ?';
  const total =
    d.prepare(`SELECT COUNT(*) n FROM chunks c JOIN sources s ON s.id = c.source_id WHERE s.kind IN (${kindPlaceholders})`).get(...kinds).n -
    (carried === undefined ? 0 : d.prepare(`SELECT COUNT(*) n FROM (${isCarried})`).get(carried, excludedFrom).n);
  if (!total) return [];
  // Every term goes through the index's own tokenizer (as a quoted MATCH
  // string), so what counts as "the same word" is decided in one place.
  const quoted = (term) => `"${term.replaceAll('"', '""')}"`;
  const allWith = d.prepare(
    `SELECT COUNT(*) n FROM fts JOIN chunks c ON c.id = fts.rowid JOIN sources s ON s.id = c.source_id WHERE fts MATCH ? AND s.kind IN (${kindPlaceholders})`
  );
  const carriedWith = d.prepare(`SELECT COUNT(*) n FROM fts WHERE fts MATCH ? AND rowid IN (${isCarried})`);
  const passagesWith = (term) =>
    allWith.get(quoted(term), ...kinds).n - (carried === undefined ? 0 : carriedWith.get(quoted(term), carried, excludedFrom).n);
  const rarity = (df) => Math.log(1 + (total - df + 0.5) / (df + 0.5));
  const found = new Map(terms.map((term) => [term, passagesWith(term)]));
  const present = terms.filter((term) => found.get(term) > 0);
  if (!present.length) return [];
  // A word the index has never seen cannot be matched, but it is still part
  // of the question: it counts like a typical word that was found, and at
  // least like a fairly uncommon one (in one passage of a hundred). So
  // "decide" missing does not sink a hit on "Flyway", while a passage that
  // only shares "report" with a question about something else stays out.
  const typical = present.reduce((sum, term) => sum + rarity(found.get(term)), 0) / present.length;
  const uncommon = rarity(Math.max(1, total / 100));
  const unseen = Math.max(typical, uncommon);
  const weight = new Map(terms.map((term) => [term, found.get(term) > 0 ? rarity(found.get(term)) : unseen]));
  const totalWeight = [...weight.values()].reduce((sum, w) => sum + w, 0);
  // A passage is "about this" when it covers half of the question by weight,
  // or, for a long question (one that asks two things, or is wordy), when it
  // holds two of its distinctive words. In a large index a word found in more
  // than a fifth of the passages distinguishes nothing; in a small one every
  // word of the question does (three conversations about one subject would
  // otherwise make that subject's own words "common").
  const enough = totalWeight / 2 - 1e-9;
  const distinctive = (term) => total < 50 || found.get(term) <= total / 5;

  const rows = d
    .prepare(
      `SELECT c.id, c.source_id, c.seq, c.part, c.role, c.date, c.body, c.raw, c.lead, s.kind, s.ref, s.title, s.size, s.mtime, s.tail
         FROM fts
         JOIN chunks c ON c.id = fts.rowid
         JOIN sources s ON s.id = c.source_id
        WHERE fts MATCH ?
          AND s.kind IN (${kinds.map(() => '?').join(', ')})
          AND NOT (s.kind = 'chat' AND s.ref = ? AND c.seq >= ?)
        ORDER BY bm25(fts)
        LIMIT ?`
    )
    .all(terms.map(quoted).join(' OR '), ...kinds, excluded, excludedFrom, CANDIDATES);
  if (!rows.length) return [];

  // How much of the question each candidate covers
  const covered = new Map(rows.map((row) => [row.id, 0]));
  const marks = new Map(rows.map((row) => [row.id, 0])); // distinctive words held
  const ids = rows.map((row) => row.id).join(', '); // integers from the database
  for (const term of present) {
    for (const hit of d.prepare(`SELECT rowid FROM fts WHERE fts MATCH ? AND rowid IN (${ids})`).all(quoted(term))) {
      covered.set(hit.rowid, covered.get(hit.rowid) + weight.get(term));
      if (distinctive(term)) marks.set(hit.rowid, marks.get(hit.rowid) + 1);
    }
  }

  const replyTo = d.prepare("SELECT body, raw, lead FROM chunks WHERE source_id = ? AND seq = ? AND part = 0 AND role = 'assistant'");
  const perSource = new Map();
  const current = new Map(); // source id -> sourceIsCurrent
  const results = [];
  const taken = new Map(); // "source:seq" -> its entry in results
  for (const row of rows) {
    if (results.length >= limit) break;
    if (covered.get(row.id) < enough && marks.get(row.id) < 2) continue;
    if ((perSource.get(row.source_id) ?? 0) >= PER_SOURCE) continue;
    // The file may have changed since the last sync, or gone (deleted outside the app)
    if (!current.has(row.source_id)) {
      const isCurrent = sourceIsCurrent(row);
      current.set(row.source_id, isCurrent);
      if (isCurrent === null) forget(row.kind, row.ref);
    }
    if (!current.get(row.source_id)) continue;
    const { question, text } = passageText(row);
    let context = null;
    if (row.kind === 'chat' && row.role === 'assistant') {
      if (question) context = { role: 'user', text: question };
      // The question on its own adds nothing once its reply is here
      const askedKey = `${row.source_id}:${row.seq - 1}`;
      const asked = taken.get(askedKey);
      if (asked?.role === 'user') {
        taken.delete(askedKey);
        const idx = results.indexOf(asked);
        if (idx !== -1) {
          results.splice(idx, 1);
          perSource.set(row.source_id, perSource.get(row.source_id) - 1);
        }
      }
    } else if (row.kind === 'chat') {
      if (taken.get(`${row.source_id}:${row.seq + 1}`)?.role === 'assistant') continue;
      const answer = replyTo.get(row.source_id, row.seq + 1);
      const inPrompt = excluded === row.ref && row.seq + 1 >= excludedFrom;
      if (answer && !inPrompt) context = { role: 'assistant', text: truncateChars(passageText(answer).text, CONTEXT_CHARS) };
    }
    const entry = { kind: row.kind, ref: row.ref, title: row.title, seq: row.seq, role: row.role, date: row.date, text, context };
    results.push(entry);
    taken.set(`${row.source_id}:${row.seq}`, entry);
    perSource.set(row.source_id, (perSource.get(row.source_id) ?? 0) + 1);
  }
  return results;
}
