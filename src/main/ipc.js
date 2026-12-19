// Everything the page can ask of the main process: one handler per channel,
// grouped by what it is about. preload.cjs is the other half (it exposes each
// channel as a function on `window.tavern`).
//
// What every handler keeps to:
// - Answers are { ok: true, data } or { ok: false, error } (see wrap);
//   preload.cjs turns the second into a thrown Error.
// - The page is not trusted. A path it sends is used only if the user picked
//   it (assertMinted); a conversation is always in chats/Assistant/, whatever
//   the page says; a destination for a saved file comes from a save dialog.
// - A reply being streamed is pushed to the page as `llm:chunk` /
//   `llm:reasoning` / `llm:done` / `llm:error` events that carry the request's
//   id.

import { app, ipcMain, dialog, BrowserWindow, shell, nativeTheme } from 'electron';
import fs from 'node:fs';
import path from 'node:path';
import crypto from 'node:crypto';
import * as storage from './storage.js';
import * as llm from './llm.js';
import { checkForUpdate } from './updates.js';
import * as autoUpdate from './autoUpdate.js';
import * as openrouterAuth from './openrouterAuth.js';
import * as memory from './memory.js';
import * as cliAgents from './cliAgents.js';
import { t, setLocale } from '../shared/i18n.js';
import { ASSISTANT_NAME } from '../shared/assistant.js';
import { sanitizeFilename } from '../shared/filenames.js';

// ----------------------------------------------------------------- helpers

/**
 * A handler for ipcMain.handle that answers { ok, data } or { ok: false,
 * error } instead of throwing. `fn` gets the page's arguments.
 */
function wrap(fn) {
  return wrapWithEvent((_event, ...args) => fn(...args));
}

/** The same, for the few handlers that need to know who is asking: `fn(event, ...args)`. */
function wrapWithEvent(fn) {
  return async (event, ...args) => {
    try {
      return { ok: true, data: await fn(event, ...args) };
    } catch (err) {
      return { ok: false, error: err.message ?? String(err) };
    }
  };
}

/** The app's window: the focused one, else the one there is (null with every window closed). */
export function mainWindow() {
  return BrowserWindow.getFocusedWindow() ?? BrowserWindow.getAllWindows()[0] ?? null;
}

/** Bring the app's window to the front. Resolves false when there is none. */
export function showMainWindow() {
  const win = BrowserWindow.getAllWindows()[0];
  if (!win) return false;
  if (win.isMinimized()) win.restore();
  win.show();
  win.focus();
  return true;
}

/**
 * Point the OS-level colour preference at the app's saved theme. The page's
 * stylesheet follows that preference until its script has loaded the
 * settings, so a light-theme user no longer gets a dark window at launch, and
 * native menus and dialogs match the app instead of the system.
 */
export function applyNativeTheme(theme) {
  nativeTheme.themeSource = theme === 'light' || theme === 'dark' ? theme : 'system';
}

// Paths the user actually picked (file dialogs, drag-and-drop via webUtils).
// Files and folders are kept in separate exact-match sets: picking a folder
// for data-folder import must never grant file-import handlers access to
// arbitrary descendants inside that tree.
const mintedFiles = new Set();
const mintedDirs = new Set();

function mintFile(p) {
  if (typeof p === 'string' && p) mintedFiles.add(path.resolve(p));
}

function mintDir(p) {
  if (typeof p === 'string' && p) mintedDirs.add(path.resolve(p));
}

function assertMintedFile(p) {
  const resolved = path.resolve(String(p));
  if (mintedFiles.has(resolved)) return resolved;
  throw new Error(t('errors.pathNotMinted'));
}

function assertMintedDir(p) {
  const resolved = path.resolve(String(p));
  if (mintedDirs.has(resolved)) return resolved;
  throw new Error(t('errors.pathNotMinted'));
}

function showSaveDialog(options) {
  const win = mainWindow();
  return win ? dialog.showSaveDialog(win, options) : dialog.showSaveDialog(options);
}

function showOpenDialog(options) {
  const win = mainWindow();
  return win ? dialog.showOpenDialog(win, options) : dialog.showOpenDialog(options);
}

// Requests to a model that are under way, so that llm:stop can end one.
const activeRequests = new Map(); // requestId -> AbortController

/**
 * Register a request under `id` and tie it to the window that asked: it is
 * aborted if that window goes away (nobody is left to receive it). Returns
 * the controller and `release()`, to be called when the request has ended.
 * Throws on an id that is already in use: a second request under it would
 * leave the first one unstoppable.
 */
function trackRequest(id, sender, channel) {
  if (typeof id !== 'string' || !id) throw new Error(`${channel} requires a string requestId`);
  if (activeRequests.has(id)) throw new Error(`${channel}: request ${id} is already active`);
  const controller = new AbortController();
  activeRequests.set(id, controller);
  const abort = () => controller.abort();
  sender.once('destroyed', abort);
  return {
    controller,
    release() {
      activeRequests.delete(id);
      if (!sender.isDestroyed()) sender.removeListener('destroyed', abort);
    },
  };
}

// A reply comes from a provider's API (llm.js) or from a command-line agent
// the user installed (cliAgents.js). Both answer the same calls.
const backendFor = (config) => (cliAgents.isCliAgent(config?.provider) ? cliAgents : llm);

// ---------------------------------------------------------------- settings

function registerSettings({ onLocaleChange }) {
  const save = (settings) => {
    const saved = storage.saveSettings(settings);
    applyNativeTheme(settings?.theme);
    return saved;
  };
  ipcMain.handle('settings:load', wrap(() => storage.loadSettings()));
  ipcMain.handle('settings:save', wrap(save));
  // Drop a key blob the keychain can no longer decrypt (Settings offers this
  // once apiKeysDecryptFailed is set); resolves to the freshly loaded settings
  ipcMain.handle('settings:discardStoredKeys', wrap(() => storage.discardStoredKeys()));
  // Synchronous save used on beforeunload so pending changes survive quit
  ipcMain.on('settings:saveSync', (event, settings) => {
    try {
      save(settings);
      event.returnValue = { ok: true };
    } catch (err) {
      event.returnValue = { ok: false, error: err.message ?? String(err) };
    }
  });
  // The page resolves the UI language (the setting, else the system's) at
  // startup and whenever the setting changes; menus and main-process messages
  // follow it
  ipcMain.on('i18n:setLocale', (_event, code) => {
    setLocale(code);
    onLocaleChange?.();
  });
}

// ----------------------------------------------------------- conversations

// Every conversation is in chats/Assistant/. The folder is named here and
// nowhere on the page's side, so no request can read, write or search any
// other folder under chats/ (an older install may hold character chats
// there, and they are not this app's to touch).
function registerChats() {
  ipcMain.handle('chats:list', wrap(() => storage.listChats(ASSISTANT_NAME)));
  ipcMain.handle('chats:create', wrap((userName) => storage.createChat(ASSISTANT_NAME, userName)));
  ipcMain.handle('chats:load', wrap((file) => storage.loadChat(ASSISTANT_NAME, file)));
  ipcMain.handle('chats:append', wrap((file, msg) => storage.appendMessage(ASSISTANT_NAME, file, msg)));
  ipcMain.handle('chats:rewrite', wrap((file, meta, msgs) => storage.rewriteChat(ASSISTANT_NAME, file, meta, msgs)));
  ipcMain.handle('chats:delete', wrap(async (file) => {
    const deleted = await storage.deleteChat(ASSISTANT_NAME, file);
    // A deleted conversation must not be recalled again, not even once
    try {
      memory.forgetChat(file);
    } catch (err) {
      console.warn(`[memory] could not forget ${file}: ${err?.message ?? err}`);
    }
    return deleted;
  }));
  ipcMain.handle('chats:search', wrap((query) => storage.searchChats(query, ASSISTANT_NAME)));
  ipcMain.handle('chats:import', wrap((sourcePath) => storage.importChatJSONL(ASSISTANT_NAME, assertMintedFile(sourcePath))));
  ipcMain.handle('chats:export', wrap(async (file, format) => {
    const ext = format === 'markdown' ? 'md' : 'jsonl';
    const { canceled, filePath } = await showSaveDialog({
      defaultPath: path.basename(String(file)).replace(/\.jsonl$/i, `.${ext}`),
      filters: [{ name: ext.toUpperCase(), extensions: [ext] }],
    });
    if (canceled || !filePath) return false;
    if (format === 'markdown') return storage.exportChatMarkdown(ASSISTANT_NAME, file, filePath);
    return storage.exportChatJSONL(ASSISTANT_NAME, file, filePath);
  }));
}

// ----------------------------------------------------- presets and uploads

function registerPresets() {
  ipcMain.handle('presets:list', wrap(() => storage.listPresets()));
  ipcMain.handle('presets:save', wrap((preset) => storage.savePreset(preset)));
  ipcMain.handle('presets:delete', wrap((name) => storage.deletePreset(name)));
  ipcMain.handle('presets:import', wrap((filePath) => storage.importPreset(assertMintedFile(filePath))));
  ipcMain.handle('presets:export', wrap(async (name) => {
    const { canceled, filePath } = await showSaveDialog({
      defaultPath: `${sanitizeFilename(String(name))}.json`,
      filters: [{ name: 'JSON', extensions: ['json'] }],
    });
    if (canceled || !filePath) return false;
    return storage.exportPreset(name, filePath);
  }));
}

// Uploads: what the user attached to a message, and images a model made
function registerUploads() {
  ipcMain.handle('files:importUpload', wrap((sourcePath) => storage.importUpload(assertMintedFile(sourcePath))));
  ipcMain.handle('files:saveUpload', wrap((name, dataURL) => storage.saveUploadData(name, dataURL)));
  ipcMain.handle('files:readUpload', wrap((file) => storage.readUploadData(file)));
  // Save an upload somewhere the user picks. The destination always comes
  // from the save dialog — never from the page, which would let a
  // compromised one write anywhere on disk.
  ipcMain.handle('files:exportUpload', wrap(async (file) => {
    const ext = path.extname(file);
    const { canceled, filePath } = await showSaveDialog({
      defaultPath: path.join(app.getPath('downloads'), path.basename(file)),
      filters: ext ? [{ name: ext.slice(1).toUpperCase(), extensions: [ext.slice(1)] }] : [],
    });
    if (canceled || !filePath) return null;
    storage.exportUpload(file, filePath);
    return filePath;
  }));
}

// ------------------------------------------------------------------ models

function registerModels() {
  // A reply, streamed. Unlike the other handlers this one answers
  // { ok: true } for a request the user stopped: that is a normal end.
  ipcMain.handle('llm:send', async (event, requestId, messages, config) => {
    let request;
    try {
      request = trackRequest(requestId, event.sender, 'llm:send');
    } catch (err) {
      return { ok: false, error: err.message };
    }
    const sender = event.sender;
    const send = (channel, payload) => {
      if (!sender.isDestroyed()) sender.send(channel, payload);
    };
    // Tokens can arrive far faster than the page paints; batch them into one
    // message per ~16ms instead of one per token.
    let pendingText = '';
    let pendingReasoning = '';
    let flushTimer = null;
    const flushChunks = () => {
      flushTimer = null;
      if (pendingReasoning) {
        send('llm:reasoning', { requestId, text: pendingReasoning });
        pendingReasoning = '';
      }
      if (pendingText) {
        send('llm:chunk', { requestId, text: pendingText });
        pendingText = '';
      }
    };
    const queueFlush = () => {
      if (!flushTimer) flushTimer = setTimeout(flushChunks, 16);
    };
    let finishReason = null;
    let usage = null;
    try {
      const full = await backendFor(config).sendMessage(
        messages,
        config,
        (text) => {
          pendingText += text;
          queueFlush();
        },
        {
          signal: request.controller.signal,
          onImage: (dataURL) => send('llm:image', { requestId, dataURL }),
          onReasoning: (text) => {
            pendingReasoning += text;
            queueFlush();
          },
          onFinishReason: (reason) => (finishReason = reason),
          onUsage: (u) => (usage = u),
        }
      );
      clearTimeout(flushTimer);
      flushChunks();
      send('llm:done', { requestId, text: full, finishReason, usage });
      return { ok: true };
    } catch (err) {
      clearTimeout(flushTimer);
      flushChunks();
      const aborted = err.name === 'AbortError' || request.controller.signal.aborted;
      send('llm:error', { requestId, error: err.message ?? String(err), aborted });
      // A user-initiated stop is a normal outcome, not a failure
      return { ok: aborted, error: err.message };
    } finally {
      request.release();
    }
  });
  ipcMain.handle('llm:stop', wrap((requestId) => {
    activeRequests.get(requestId)?.abort();
    return true;
  }));
  // A reply in one piece (a title, a summary, a background task); llm.js
  // bounds how long it may take. The caller may pass its own requestId so
  // that llm:stop can cancel it like a stream; without one the request
  // simply runs to its end.
  ipcMain.handle('llm:complete', wrapWithEvent(async (event, messages, config, requestId) => {
    const request = trackRequest(requestId ?? `complete-${crypto.randomUUID()}`, event.sender, 'llm:complete');
    try {
      return await backendFor(config).sendMessage(
        messages,
        { ...config, params: { ...config.params, stream_response: false } },
        null,
        { signal: request.controller.signal }
      );
    } finally {
      request.release();
    }
  }));
  ipcMain.handle('llm:models', wrap((config) => backendFor(config).listModels(config)));
  ipcMain.handle('llm:test', wrap((config) => backendFor(config).testConnection(config)));
  // A command-line agent runs on the user's own account with its maker: no balance to ask for
  ipcMain.handle('llm:credits', wrap((config) => (cliAgents.isCliAgent(config?.provider) ? null : llm.getCredits(config))));
}

// Command-line agents. The page can ask for them to be switched on; the
// answer comes from the user, in a dialog the page cannot draw or click.
function registerAgents() {
  const confirm = async (what) => {
    const options = {
      type: 'warning',
      buttons: [t('common.cancel'), t('agents.confirmAllow')],
      defaultId: 0,
      cancelId: 0,
      message: t(what === 'enable' ? 'agents.confirmEnableTitle' : 'agents.confirmDataTitle'),
      detail: t(what === 'enable' ? 'agents.confirmEnableDetail' : 'agents.confirmDataDetail', { dir: storage.dataDir() }),
    };
    const win = mainWindow();
    const { response } = win ? await dialog.showMessageBox(win, options) : await dialog.showMessageBox(options);
    return response === 1;
  };
  ipcMain.handle('agents:status', wrap(() => cliAgents.status()));
  ipcMain.handle('agents:configure', wrap((next) => cliAgents.configure(next, { confirm })));
}

// Browser sign-in for OpenRouter: resolves to the API key it issues. The
// authorization URL is built in the main process, never taken from the page.
function registerSignIn({ fetchImpl }) {
  ipcMain.handle('openrouter:signIn', wrap(async () => {
    const key = await openrouterAuth.signIn({ openExternal: (url) => shell.openExternal(url), fetchImpl });
    // The user is in their browser at this point: bring the app back
    showMainWindow();
    if (process.platform === 'darwin') app.focus({ steal: true });
    return key;
  }));
  ipcMain.handle('openrouter:cancelSignIn', wrap(() => openrouterAuth.cancelSignIn()));
}

// ------------------------------------------------------------------ recall

// The local index over conversations and the document library (memory.js).
// The index trails the files by design; a search brings it up to date first
// (memory.recall), so that it never works on a message the user has deleted.
function registerMemory() {
  ipcMain.handle('memory:search', wrap((options) => memory.recall(options)));
  ipcMain.handle('memory:status', wrap(() => memory.status()));
  ipcMain.handle('memory:sync', wrap(async () => {
    await memory.syncIndex();
    return memory.status();
  }));
  ipcMain.handle('memory:rebuild', wrap(() => memory.rebuildIndex()));
  ipcMain.handle('memory:listDocuments', wrap(() => memory.listDocuments()));
  ipcMain.handle('memory:documentExtensions', wrap(() => memory.documentExtensions()));
  ipcMain.handle('memory:addDocuments', wrap((paths) => {
    const added = [];
    const failed = [];
    for (const p of Array.isArray(paths) ? paths : []) {
      try {
        added.push(memory.addDocument(assertMintedFile(p)).file);
      } catch (err) {
        failed.push(err.message ?? String(err));
      }
    }
    return { added, failed };
  }));
  ipcMain.handle('memory:removeDocument', wrap((file) => memory.removeDocument(file)));
}

// ------------------------------------------- dialogs, the data folder, misc

function registerDialogsAndMisc() {
  // Preload mints drag-and-drop paths as it resolves them via webUtils;
  // synthetic File objects have no backing path, so this can't be forged.
  // Files and directories go into separate exact-match sets so a dropped
  // folder can never grant file-import access to files inside it.
  ipcMain.on('paths:mint', (_event, p) => {
    if (typeof p !== 'string' || !p) return;
    try {
      const st = fs.statSync(p);
      if (st.isFile()) mintFile(p);
      else if (st.isDirectory()) mintDir(p);
    } catch {}
  });
  ipcMain.handle('dialog:openFile', wrap(async (options) => {
    const { canceled, filePaths } = await showOpenDialog({
      properties: ['openFile', ...(options?.multi ? ['multiSelections'] : [])],
      filters: options?.filters ?? [],
    });
    if (canceled) return [];
    filePaths.forEach(mintFile);
    return filePaths;
  }));
  ipcMain.handle('dialog:openDirectory', wrap(async () => {
    const { canceled, filePaths } = await showOpenDialog({ properties: ['openDirectory'] });
    if (canceled) return null;
    mintDir(filePaths[0]);
    return filePaths[0];
  }));
  ipcMain.handle('misc:openExternal', wrap((url) => {
    if (!/^https?:\/\//.test(url)) throw new Error(t('errors.httpOnly'));
    return shell.openExternal(url);
  }));
  ipcMain.handle('misc:dataDir', wrap(() => storage.dataDir()));
  ipcMain.handle('misc:appVersion', wrap(() => app.getVersion()));
  ipcMain.handle('misc:importDataFolder', wrap(async (dir) => {
    const copied = await storage.importDataFolder(assertMintedDir(dir));
    // What came in is recalled from the next message on. Only where recall is
    // on: otherwise there is no index to bring up to date, and none is made.
    if (storage.loadSettings().memory?.enabled) memory.scheduleSync(0);
    return copied;
  }));
}

// ----------------------------------------------------------------- updates

function registerUpdates({ fetchImpl }) {
  // Manual update check (Settings → General). Deliberately ignores the
  // skipped version — an explicit check should always report what's newest.
  ipcMain.handle('updates:check', wrap(() => checkForUpdate({ currentVersion: app.getVersion(), fetchImpl })));
  // In-app update: download streams `updates:progress` percentages, install
  // quits and applies. `supported` is false when running unpackaged or from
  // a .deb — the banner links to the release page instead.
  ipcMain.handle('updates:supported', wrap(() => autoUpdate.isSupported()));
  ipcMain.handle('updates:download', wrap(() =>
    autoUpdate.downloadUpdate((percent) => BrowserWindow.getAllWindows()[0]?.webContents.send('updates:progress', percent))
  ));
  ipcMain.handle('updates:install', wrap(() => autoUpdate.installUpdate()));
}

/**
 * Register every channel. `fetchImpl` (main.js: the proxy-aware fetch) serves
 * the update check and the sign-in key exchange; `onLocaleChange` runs after
 * the page has set the UI language (main.js rebuilds the menu).
 */
export function registerIPC({ fetchImpl = fetch, onLocaleChange = null } = {}) {
  registerSettings({ onLocaleChange });
  registerChats();
  registerPresets();
  registerUploads();
  registerModels();
  registerAgents();
  registerSignIn({ fetchImpl });
  registerMemory();
  registerDialogsAndMisc();
  registerUpdates({ fetchImpl });
}
