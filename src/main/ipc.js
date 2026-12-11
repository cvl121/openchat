// IPC wiring between renderer and main-process services.
// Streaming LLM responses are pushed to the renderer as `llm:chunk` /
// `llm:done` / `llm:error` events keyed by requestId.

import { app, ipcMain, dialog, BrowserWindow, shell, nativeTheme } from 'electron';
import path from 'node:path';
import crypto from 'node:crypto';
import * as storage from './storage.js';
import * as llm from './llm.js';
import { checkForUpdate } from './updates.js';
import * as autoUpdate from './autoUpdate.js';
import * as openrouterAuth from './openrouterAuth.js';
import * as memory from './memory.js';
import { t } from '../shared/i18n.js';
import { ASSISTANT_NAME } from '../shared/assistant.js';

const activeRequests = new Map(); // requestId -> AbortController

// Paths the user actually picked (file dialogs, drag-and-drop via webUtils).
// Handlers that read renderer-supplied paths only accept minted ones, so a
// compromised renderer can't turn an import channel into arbitrary file reads.
const mintedPaths = new Set();

function mintPath(p) {
  if (typeof p === 'string' && p) mintedPaths.add(path.resolve(p));
}

function assertMinted(p) {
  const resolved = path.resolve(String(p));
  for (const minted of mintedPaths) {
    if (resolved === minted || resolved.startsWith(minted + path.sep)) return resolved;
  }
  throw new Error(t('errors.pathNotMinted'));
}

function wrap(handler) {
  return async (_event, ...args) => {
    try {
      return { ok: true, data: await handler(...args) };
    } catch (err) {
      return { ok: false, error: err.message ?? String(err) };
    }
  };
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

/** `fetchImpl` (main.js: the proxy-aware fetch) serves the update check and the sign-in key exchange. */
export function registerIPC({ fetchImpl = fetch } = {}) {
  // Settings
  ipcMain.handle('settings:load', wrap(() => storage.loadSettings()));
  ipcMain.handle('settings:save', wrap((settings) => {
    const saved = storage.saveSettings(settings);
    applyNativeTheme(settings?.theme);
    return saved;
  }));
  // Drop a key blob the keychain can no longer decrypt (Settings offers this
  // once apiKeysDecryptFailed is set); resolves to the freshly loaded settings
  ipcMain.handle('settings:discardStoredKeys', wrap(() => storage.discardStoredKeys()));
  // Synchronous save used on beforeunload so pending changes survive quit
  ipcMain.on('settings:saveSync', (event, settings) => {
    try {
      storage.saveSettings(settings);
      applyNativeTheme(settings?.theme);
      event.returnValue = { ok: true };
    } catch (err) {
      event.returnValue = { ok: false, error: err.message ?? String(err) };
    }
  });

  // Preload mints drag-and-drop paths as it resolves them via webUtils;
  // synthetic File objects have no backing path, so this can't be forged.
  ipcMain.on('paths:mint', (_event, p) => mintPath(p));

  // Chats. Every conversation belongs to the assistant: the name the
  // renderer sends is ignored, so no request can read, write or search any
  // other folder under chats/ (an older install may hold character chats
  // there, and they are not this app's to touch).
  ipcMain.handle('chats:list', wrap(() => storage.listChats(ASSISTANT_NAME)));
  ipcMain.handle('chats:create', wrap((_charName, userName) => storage.createChat(ASSISTANT_NAME, userName)));
  ipcMain.handle('chats:load', wrap((_charName, file) => storage.loadChat(ASSISTANT_NAME, file)));
  ipcMain.handle('chats:append', wrap((_charName, file, msg) => storage.appendMessage(ASSISTANT_NAME, file, msg)));
  ipcMain.handle('chats:rewrite', wrap((_charName, file, meta, msgs) => storage.rewriteChat(ASSISTANT_NAME, file, meta, msgs)));
  ipcMain.handle('chats:delete', wrap(async (_charName, file) => {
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
  ipcMain.handle('chats:import', wrap((_charName, sourcePath) => storage.importChatJSONL(ASSISTANT_NAME, assertMinted(sourcePath))));
  ipcMain.handle(
    'chats:export',
    wrap(async (_charName, file, format) => {
      const win = BrowserWindow.getFocusedWindow();
      const ext = format === 'markdown' ? 'md' : 'jsonl';
      const { canceled, filePath } = await dialog.showSaveDialog(win, {
        defaultPath: file.replace(/\.jsonl$/i, `.${ext}`),
        filters: [{ name: ext.toUpperCase(), extensions: [ext] }],
      });
      if (canceled || !filePath) return false;
      if (format === 'markdown') return storage.exportChatMarkdown(ASSISTANT_NAME, file, filePath);
      return storage.exportChatJSONL(ASSISTANT_NAME, file, filePath);
    })
  );

  // Presets
  ipcMain.handle('presets:list', wrap(() => storage.listPresets()));
  ipcMain.handle('presets:save', wrap((preset) => storage.savePreset(preset)));
  ipcMain.handle('presets:delete', wrap((name) => storage.deletePreset(name)));
  ipcMain.handle('presets:import', wrap((filePath) => storage.importPreset(assertMinted(filePath))));
  ipcMain.handle(
    'presets:export',
    wrap(async (name) => {
      const win = BrowserWindow.getFocusedWindow();
      const { canceled, filePath } = await dialog.showSaveDialog(win, {
        defaultPath: `${name}.json`,
        filters: [{ name: 'JSON', extensions: ['json'] }],
      });
      if (canceled || !filePath) return false;
      return storage.exportPreset(name, filePath);
    })
  );

  // Uploads (chat attachments + generated images)
  ipcMain.handle('files:importUpload', wrap((sourcePath) => storage.importUpload(assertMinted(sourcePath))));
  ipcMain.handle('files:saveUpload', wrap((name, dataURL) => storage.saveUploadData(name, dataURL)));
  ipcMain.handle('files:readUpload', wrap((file) => storage.readUploadData(file)));
  // Save an upload (generated image, attachment) somewhere the user picks.
  // The destination always comes from the save dialog — never from the
  // renderer, which would let a compromised page write anywhere on disk.
  ipcMain.handle(
    'files:exportUpload',
    wrap(async (file) => {
      const win = BrowserWindow.getFocusedWindow();
      const ext = path.extname(file);
      const { canceled, filePath } = await dialog.showSaveDialog(win, {
        defaultPath: path.join(app.getPath('downloads'), path.basename(file)),
        filters: ext ? [{ name: ext.slice(1).toUpperCase(), extensions: [ext.slice(1)] }] : [],
      });
      if (canceled || !filePath) return null;
      storage.exportUpload(file, filePath);
      return filePath;
    })
  );

  // LLM — streaming via push events
  ipcMain.handle('llm:send', async (event, requestId, messages, config) => {
    // A duplicate id would overwrite the map entry and orphan the earlier
    // stream (unstoppable, unreachable by llm:stop)
    if (typeof requestId !== 'string' || !requestId) throw new Error('llm:send requires a string requestId');
    if (activeRequests.has(requestId)) throw new Error(`llm:send: request ${requestId} is already active`);
    const controller = new AbortController();
    activeRequests.set(requestId, controller);
    const sender = event.sender;
    // The stream must not outlive its window — nobody is left to receive it
    const abort = () => controller.abort();
    sender.once('destroyed', abort);
    const send = (channel, payload) => {
      if (!sender.isDestroyed()) sender.send(channel, payload);
    };
    // SSE tokens can arrive far faster than the renderer paints; batch them
    // into one IPC message per ~16ms instead of one per token.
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
    const onChunk = (text) => {
      pendingText += text;
      if (!flushTimer) flushTimer = setTimeout(flushChunks, 16);
    };
    const onReasoning = (text) => {
      pendingReasoning += text;
      if (!flushTimer) flushTimer = setTimeout(flushChunks, 16);
    };
    const onImage = (dataURL) => send('llm:image', { requestId, dataURL });
    let finishReason = null;
    let usage = null;
    try {
      const full = await llm.sendMessage(messages, config, onChunk, {
        signal: controller.signal,
        onImage,
        onReasoning,
        onFinishReason: (reason) => (finishReason = reason),
        onUsage: (u) => (usage = u),
      });
      clearTimeout(flushTimer);
      flushChunks();
      send('llm:done', { requestId, text: full, finishReason, usage });
      return { ok: true };
    } catch (err) {
      clearTimeout(flushTimer);
      flushChunks();
      const aborted = err.name === 'AbortError' || controller.signal.aborted;
      send('llm:error', { requestId, error: err.message ?? String(err), aborted });
      // A user-initiated stop is a normal outcome, not a failure
      return { ok: aborted, error: err.message };
    } finally {
      activeRequests.delete(requestId);
      if (!sender.isDestroyed()) sender.removeListener('destroyed', abort);
    }
  });
  ipcMain.handle('llm:stop', wrap((requestId) => {
    activeRequests.get(requestId)?.abort();
    return true;
  }));
  ipcMain.handle('llm:models', wrap((config) => llm.listModels(config)));
  ipcMain.handle('llm:test', wrap((config) => llm.testConnection(config)));
  ipcMain.handle('llm:credits', wrap((config) => llm.getCredits(config)));
  // One-shot non-streaming completion (chat compression, auto-titles,
  // background tasks). llm.js bounds it with COMPLETE_TIMEOUT_MS. The caller
  // may pass its own requestId so llm:stop can cancel it like a stream;
  // without one an id is generated and the request simply runs to its end.
  ipcMain.handle('llm:complete', async (event, messages, config, requestId) => {
    const sender = event.sender;
    try {
      if (requestId != null && (typeof requestId !== 'string' || !requestId)) {
        throw new Error('llm:complete requires a string requestId when one is given');
      }
      const id = requestId ?? `complete-${crypto.randomUUID()}`;
      if (activeRequests.has(id)) throw new Error(`llm:complete: request ${id} is already active`);
      const controller = new AbortController();
      activeRequests.set(id, controller);
      // Nobody is left to receive the result once the window is gone
      const abort = () => controller.abort();
      sender.once('destroyed', abort);
      try {
        const data = await llm.sendMessage(
          messages,
          { ...config, params: { ...config.params, stream_response: false } },
          null,
          { signal: controller.signal }
        );
        return { ok: true, data };
      } finally {
        activeRequests.delete(id);
        if (!sender.isDestroyed()) sender.removeListener('destroyed', abort);
      }
    } catch (err) {
      return { ok: false, error: err.message ?? String(err) };
    }
  });

  // Dialogs & misc
  ipcMain.handle(
    'dialog:openFile',
    wrap(async (options) => {
      const win = BrowserWindow.getFocusedWindow();
      const { canceled, filePaths } = await dialog.showOpenDialog(win, {
        properties: ['openFile', ...(options?.multi ? ['multiSelections'] : [])],
        filters: options?.filters ?? [],
      });
      if (canceled) return [];
      filePaths.forEach(mintPath);
      return filePaths;
    })
  );
  ipcMain.handle(
    'dialog:openDirectory',
    wrap(async () => {
      const win = BrowserWindow.getFocusedWindow();
      const { canceled, filePaths } = await dialog.showOpenDialog(win, {
        properties: ['openDirectory'],
      });
      if (canceled) return null;
      mintPath(filePaths[0]);
      return filePaths[0];
    })
  );
  ipcMain.handle('misc:openExternal', wrap((url) => {
    if (!/^https?:\/\//.test(url)) throw new Error(t('errors.httpOnly'));
    return shell.openExternal(url);
  }));
  ipcMain.handle('misc:dataDir', wrap(() => storage.dataDir()));

  // Browser sign-in for OpenRouter: resolves to the API key it issues. The
  // authorization URL is built in the main process, never taken from the
  // renderer.
  ipcMain.handle('openrouter:signIn', wrap(async () => {
    const key = await openrouterAuth.signIn({ openExternal: (url) => shell.openExternal(url), fetchImpl });
    // The user is in their browser at this point: bring the app back
    const win = BrowserWindow.getAllWindows()[0];
    if (win) {
      if (win.isMinimized()) win.restore();
      win.show();
      win.focus();
    }
    if (process.platform === 'darwin') app.focus({ steal: true });
    return key;
  }));
  ipcMain.handle('openrouter:cancelSignIn', wrap(() => openrouterAuth.cancelSignIn()));

  // Recall: the local index over conversations and the document library
  // (memory.js). The index trails the files by design; a search asks for a
  // catch-up afterwards, off the path of the send that is waiting on it.
  ipcMain.handle('memory:search', wrap((options) => {
    const results = memory.search(options);
    memory.scheduleSync();
    return results;
  }));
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
        added.push(memory.addDocument(assertMinted(p)).file);
      } catch (err) {
        failed.push(err.message ?? String(err));
      }
    }
    return { added, failed };
  }));
  ipcMain.handle('memory:removeDocument', wrap((file) => memory.removeDocument(file)));

  ipcMain.handle('misc:importDataFolder', wrap(async (dir) => {
    const copied = await storage.importDataFolder(assertMinted(dir));
    // What came in is recalled from the next message on. Only where recall is
    // on: otherwise there is no index to bring up to date, and none is made.
    if (storage.loadSettings().memory?.enabled) memory.scheduleSync(0);
    return copied;
  }));
  ipcMain.handle('misc:appVersion', wrap(() => app.getVersion()));

  // Manual update check (Settings → General). Deliberately ignores the
  // skipped version — an explicit check should always report what's newest.
  ipcMain.handle('updates:check', wrap(() => checkForUpdate({ currentVersion: app.getVersion(), fetchImpl })));

  // In-app update: download streams `updates:progress` percentages, install
  // quits and applies. `supported` is false when running unpackaged or from
  // a .deb — the banner links to the release page instead.
  ipcMain.handle('updates:supported', wrap(() => autoUpdate.isSupported()));
  ipcMain.handle('updates:download', wrap(() =>
    autoUpdate.downloadUpdate((percent) =>
      BrowserWindow.getAllWindows()[0]?.webContents.send('updates:progress', percent)
    )
  ));
  ipcMain.handle('updates:install', wrap(() => autoUpdate.installUpdate()));
}
