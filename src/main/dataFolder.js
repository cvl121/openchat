// The data folder: where it is, the paths inside it, and the three file
// operations everything else is built on (a child path that cannot escape its
// folder, an atomic write, a delete that goes to the trash).
//
//   chats/Assistant/   conversations             (chatStore.js)
//   user/              settings.json             (settingsStore.js)
//   presets/, uploads/                           (storage.js)
//   documents/, index/ the document library and the recall index (memory.js)
//   agent-workspace/   where command-line agents are started (cliAgents.js)
//
// A data folder from an older version may also hold characters/, worlds/,
// "User Avatars/", user/personas.json and other folders under chats/. Nothing
// in this app reads, writes, moves or deletes any of them.
//
// Electron-free, so tests run it under plain Node: storage.initStorage(dir)
// names the folder before anything else is called.

import fs from 'node:fs';
import path from 'node:path';
import crypto from 'node:crypto';
import { ASSISTANT_NAME } from '../shared/assistant.js';
import { sanitizeFilename } from '../shared/filenames.js';

let DATA_DIR = null;

// OS-trash mover (Electron shell.trashItem), injected by main.js so that this
// module stays Electron-free. Null = hard delete.
let TRASH_ITEM = null;

/** Name the data folder. Called by storage.initStorage, and by nothing else. */
export function setDataDir(dir) {
  DATA_DIR = dir;
}

/** Hand in the function that moves a file to the OS trash (main.js: shell.trashItem). */
export function setTrashItem(fn) {
  TRASH_ITEM = fn;
}

/** The data folder's path. Throws before initStorage has run. */
export function dataDir() {
  if (!DATA_DIR) throw new Error('Storage not initialized');
  return DATA_DIR;
}

/** Where the conversations are: every one of them is with the built-in assistant. */
export function assistantChatsDir() {
  return path.join(dataDir(), 'chats', ASSISTANT_NAME);
}

/** Where message attachments and generated images are. */
export function uploadsDir() {
  return path.join(dataDir(), 'uploads');
}

/** Where the document library is (memory.js keeps it). */
export function documentsDir() {
  return path.join(dataDir(), 'documents');
}

/** A path given relative to the data folder, as an absolute one. Throws if it would leave the folder. */
export function resolveDataPath(relPath) {
  const resolved = path.resolve(dataDir(), relPath);
  if (!resolved.startsWith(path.resolve(dataDir()) + path.sep)) {
    throw new Error('Path escapes data directory');
  }
  return resolved;
}

/**
 * Join `name` onto `parent` and assert the result stays strictly inside it.
 * Every delete/rename/read path built from a caller-supplied name (chat folder,
 * chat, preset, upload, document filenames) goes through here, so a name that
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

// Characters that can be in no file name, or would make a name a path
const NOT_IN_A_NAME = process.platform === 'win32' ? /[/\\:*?"<>|]/ : /\//;

/**
 * The path of a file in `parent`, given the name the folder's own listing has
 * for it. Such a name is used as it is: a file that came from elsewhere (an
 * import, a copy by hand) may be called something sanitizeFilename would
 * change ("Is it 2:1?.jsonl"), and changing it would name a file that is not
 * there. Only a name no file can have goes through the sanitizer. Either way
 * the result is inside `parent`, or this throws.
 */
export function listedChild(parent, name) {
  const raw = String(name ?? '');
  return safeChild(parent, NOT_IN_A_NAME.test(raw) ? sanitizeFilename(raw) : raw);
}

/** Move a file to the OS trash (or delete it where there is none). A file that is not there is not an error. */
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
  fs.rmSync(full, { force: true });
}

// On Windows, MoveFileExW fails with EPERM/EBUSY when another handle (recall
// indexing, antivirus) briefly holds the target or temp file.
const WIN_RETRY_CODES = new Set(['EPERM', 'EBUSY', 'EACCES']);
const sleepBuf = new Int32Array(new SharedArrayBuffer(4));

function renameReplacingSync(tmp, dest) {
  if (process.platform !== 'win32') {
    fs.renameSync(tmp, dest);
    return;
  }
  for (let attempt = 0; ; attempt++) {
    try {
      fs.renameSync(tmp, dest);
      return;
    } catch (err) {
      if (attempt >= 5 || !WIN_RETRY_CODES.has(err?.code)) throw err;
      Atomics.wait(sleepBuf, 0, 0, 15 * (attempt + 1));
    }
  }
}

/**
 * Write a file atomically: write to a temp sibling, then rename over the target.
 * rename(2) is atomic within a filesystem, so a reader (or a crash) never sees a
 * half-written file — the destination is either the old contents or the new ones.
 */
export function writeFileAtomic(filePath, data) {
  const tmp = `${filePath}.${crypto.randomUUID().slice(0, 8)}.tmp`;
  try {
    // fsync before the rename: without it a power loss can leave the rename
    // durable while the temp file's data never reached the platter, so the
    // destination is renamed to an empty or truncated file.
    const fd = fs.openSync(tmp, 'w');
    try {
      // Not writeSync: on a disk that is filling up it writes what fits and
      // returns the count without an error, and the rename below would then put
      // a cut-off file in place of a whole one. This one writes all or throws.
      fs.writeFileSync(fd, data);
      fs.fsyncSync(fd);
    } finally {
      fs.closeSync(fd);
    }
    renameReplacingSync(tmp, filePath);
  } catch (err) {
    try { fs.rmSync(tmp, { force: true }); } catch {}
    throw err;
  }
}
