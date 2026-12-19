// The main process's store, in one import: the data folder (dataFolder.js),
// settings (settingsStore.js) and conversations (chatStore.js) are re-exported
// from here, and this file adds what is left: uploads, presets, and the import
// of another data folder.
//
// Electron-free, so tests run it under plain Node: call initStorage(dataDir)
// before anything else.

import fs from 'node:fs';
import path from 'node:path';
import crypto from 'node:crypto';
import { sanitizeFilename } from '../shared/filenames.js';
import { IMAGE_MIME, parseDataURL } from '../shared/dataurl.js';
import { t } from '../shared/i18n.js';
import { isDocumentFile } from '../shared/documentTypes.js';
import { ASSISTANT_NAME } from '../shared/assistant.js';
import { dataDir, documentsDir, uploadsDir, setDataDir, safeChild, writeFileAtomic, removeFile } from './dataFolder.js';
import { resetSettingsStore, DEFAULT_GENERATION_PARAMS } from './settingsStore.js';
import { chatsDirFor, chatFileArrived } from './chatStore.js';

export * from './dataFolder.js';
export * from './settingsStore.js';
export * from './chatStore.js';
export { sanitizeFilename };

const SUBDIRS = ['chats', 'user', 'presets', 'uploads'];

/**
 * Point the store at a data folder and create what is missing in it.
 * `secrets` are the OS keychain's { encryptString, decryptString } (Electron
 * safeStorage, handed in by main.js); without them API keys are kept in plain
 * text. Tests call this with a temporary folder.
 */
export function initStorage(dataDir, secrets = {}) {
  setDataDir(dataDir);
  resetSettingsStore(secrets);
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

/**
 * One-time rename of preset files created under an older, looser
 * sanitizeFilename (trailing dots, Windows device names): lookups go through
 * today's sanitizer, so a file still called "Dr..json" would never be found
 * again. Runs at every startup and is a no-op once the names agree. Never
 * overwrites — a preset whose target is taken stays where it is.
 */
export function migrateLegacyNames() {
  for (const file of fs.readdirSync(presetsDir())) {
    if (!file.toLowerCase().endsWith('.json')) continue;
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
  const rawExt = path.extname(name);
  const ext = (rawExt.slice(1).toLowerCase().replace(/[^a-z0-9]/g, '') || 'bin').slice(0, 16);
  const base = sanitizeFilename(path.basename(name, rawExt)).slice(0, 60) || 'file';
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
    if (!file.toLowerCase().endsWith('.json')) continue;
    try {
      const raw = JSON.parse(fs.readFileSync(path.join(presetsDir(), file), 'utf8'));
      const name = raw.name ?? file.replace(/\.json$/i, '');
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
  const safeName = sanitizeFilename(preset.name);
  if (preset.name === 'Default' || safeName === 'Default') throw new Error(t('errors.defaultPresetReadonly'));
  writeFileAtomic(
    safeChild(presetsDir(), `${safeName}.json`),
    JSON.stringify(preset, null, 2)
  );
  return true;
}

export async function deletePreset(name) {
  const dir = presetsDir();
  const direct = safeChild(dir, `${sanitizeFilename(name)}.json`);
  if (fs.existsSync(direct)) {
    await removeFile(direct);
    return true;
  }
  // An imported preset file may not be named after raw.name — find it by content.
  for (const file of fs.readdirSync(dir)) {
    if (!file.toLowerCase().endsWith('.json')) continue;
    try {
      const raw = JSON.parse(fs.readFileSync(path.join(dir, file), 'utf8'));
      if (raw?.name === name) {
        await removeFile(safeChild(dir, file));
        return true;
      }
    } catch {}
  }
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
  const copyDir = async (src, dest, accept, counterKey, onCopied = null) => {
    if (!fs.existsSync(src)) return;
    fs.mkdirSync(dest, { recursive: true });
    for (const entry of fs.readdirSync(src, { withFileTypes: true })) {
      if (entry.name.startsWith('.')) continue; // skip .DS_Store and friends
      if (!entry.isFile() || !accept(entry.name)) continue;
      try {
        await fs.promises.copyFile(path.join(src, entry.name), path.join(dest, entry.name), fs.constants.COPYFILE_EXCL);
        copied[counterKey]++;
        onCopied?.(entry.name);
      } catch (err) {
        if (err?.code !== 'EEXIST') throw err;
        copied.skipped++;
      }
    }
  };
  const sourceChats = path.join(sourceDir, 'chats', ASSISTANT_NAME);
  const withExtension = (ext) => (name) => name.toLowerCase().endsWith(ext);
  // A conversation deleted earlier in this session and now brought back must take writes again
  await copyDir(sourceChats, chatsDirFor(ASSISTANT_NAME), withExtension('.jsonl'), 'chats', (file) => chatFileArrived(ASSISTANT_NAME, file));
  await copyDir(path.join(sourceDir, 'presets'), presetsDir(), withExtension('.json'), 'presets');
  // The document library (memory.js): the same kinds of file it accepts itself
  await copyDir(path.join(sourceDir, 'documents'), documentsDir(), isDocumentFile, 'documents');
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
