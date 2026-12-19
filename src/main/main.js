// The main process's entry: the window and its menus, the tavern:// protocol
// (serves uploads/ and nothing else), and startup, which wires the rest
// together (storage, language, theme, IPC, update checks, recall). The app's
// lifecycle (one instance, quit) is at the end of the file.

import { app, BrowserWindow, protocol, net, Menu, shell, safeStorage, clipboard, nativeTheme } from 'electron';
import path from 'node:path';
import url from 'node:url';
import {
  initStorage,
  dataDir,
  resolveDataPath,
  loadSettings,
  setTrashItem,
  hasPendingChatWrites,
  flushChatWrites,
} from './storage.js';
import { registerIPC, applyNativeTheme, mainWindow, showMainWindow } from './ipc.js';
import { setFetch } from './llm.js';
import { killAll as killCliAgents } from './cliAgents.js';
import { scheduleSync, closeMemory } from './memory.js';
import { checkForUpdate } from './updates.js';
import { t, setLocale, resolveLocale, currentLocale } from '../shared/i18n.js';

const __dirname = path.dirname(url.fileURLToPath(import.meta.url));

// tavern:// serves the uploads folder of the data directory (attachments, generated images)
protocol.registerSchemesAsPrivileged([
  { scheme: 'tavern', privileges: { standard: true, secure: true, supportFetchAPI: true } },
]);

/**
 * fetch through Chromium's network stack, which follows the system proxy
 * settings (Node's own fetch does not, so behind a corporate proxy nothing
 * would connect). No cookies are kept or sent, and nothing is served from
 * the HTTP cache: these are API calls, not page loads.
 */
const systemFetch = (input, init) => net.fetch(input, { ...init, credentials: 'omit', cache: 'no-store' });

function createWindow() {
  const win = new BrowserWindow({
    width: 1200,
    height: 750,
    minWidth: 860,
    minHeight: 540,
    titleBarStyle: process.platform === 'darwin' ? 'hiddenInset' : 'default',
    // The page's own background (styles.css --bg), so the window never
    // flashes another colour before the page paints
    backgroundColor: nativeTheme.shouldUseDarkColors ? '#17171c' : '#ffffff',
    webPreferences: {
      preload: path.join(__dirname, 'preload.cjs'),
      contextIsolation: true,
      nodeIntegration: false,
      sandbox: true,
    },
  });
  win.loadFile(path.join(__dirname, '..', 'renderer', 'index.html'));
  // The app page never needs camera, microphone, geolocation, notifications
  // or any other web permission — deny every request instead of prompting
  const { session } = win.webContents;
  session.setPermissionRequestHandler((_webContents, _permission, callback) => callback(false));
  session.setPermissionCheckHandler(() => false);
  win.webContents.setWindowOpenHandler(({ url: target }) => {
    if (/^https?:\/\//.test(target)) shell.openExternal(target).catch(() => {});
    return { action: 'deny' };
  });
  // The window only ever shows the local app page; block any navigation away from it
  win.webContents.on('will-navigate', (event) => event.preventDefault());
  attachContextMenu(win);
  return win;
}

// Native OS context menu for text: editable fields get clipboard actions and
// spellcheck suggestions, selected prose gets Copy (and Look Up on macOS),
// links get Copy Link. Views with their own in-app menus (sidebar rows) call
// preventDefault() on the DOM contextmenu event, which suppresses this event
// entirely — so the two menu systems never fight over a right-click.
function attachContextMenu(win) {
  win.webContents.on('context-menu', (_event, params) => {
    const template = [];
    if (params.misspelledWord) {
      for (const suggestion of params.dictionarySuggestions.slice(0, 5)) {
        template.push({ label: suggestion, click: () => win.webContents.replaceMisspelling(suggestion) });
      }
      if (!params.dictionarySuggestions.length) {
        template.push({ label: t('menu.noGuesses'), enabled: false });
      }
      template.push(
        {
          label: t('menu.addToDictionary'),
          click: () => win.webContents.session.addWordToSpellCheckerDictionary(params.misspelledWord),
        },
        { type: 'separator' }
      );
    }
    if (params.isEditable) {
      template.push(
        { role: 'cut', enabled: params.editFlags.canCut },
        { role: 'copy', enabled: params.editFlags.canCopy },
        { role: 'paste', enabled: params.editFlags.canPaste },
        { type: 'separator' },
        { role: 'selectAll' }
      );
    } else if (params.selectionText.trim()) {
      template.push({ role: 'copy' });
      if (process.platform === 'darwin') {
        const preview = params.selectionText.trim().replace(/\s+/g, ' ');
        template.push({
          label: t('menu.lookUp', { text: preview.length > 40 ? preview.slice(0, 40) + '…' : preview }),
          click: () => win.webContents.showDefinitionForSelection(),
        });
      }
    }
    if (params.linkURL) {
      if (template.length) template.push({ type: 'separator' });
      template.push({ label: t('menu.copyLink'), click: () => clipboard.writeText(params.linkURL) });
    }
    if (template.length) Menu.buildFromTemplate(template).popup({ window: win });
  });
}

function buildMenu() {
  const isMac = process.platform === 'darwin';
  // macOS keeps the app (and this menu) alive with every window closed: an
  // item chosen then brings a window back instead of doing nothing
  const send = (channel) => () => {
    const win = mainWindow();
    if (win) win.webContents.send(channel);
    else if (app.isReady()) createWindow();
  };
  const template = [
    ...(isMac
      ? [{
          label: app.name,
          submenu: [
            { role: 'about' },
            { type: 'separator' },
            { label: t('menu.settings'), accelerator: 'CmdOrCtrl+,', click: send('menu:settings') },
            { type: 'separator' },
            { role: 'hide' },
            { role: 'quit' },
          ],
        }]
      : []),
    {
      label: t('menu.file'),
      submenu: [
        { label: t('menu.newChat'), accelerator: 'CmdOrCtrl+N', click: send('menu:newChat') },
        { type: 'separator' },
        ...(isMac ? [{ role: 'close' }] : [{ label: t('menu.settings'), accelerator: 'CmdOrCtrl+,', click: send('menu:settings') }, { role: 'quit' }]),
      ],
    },
    { role: 'editMenu' },
    {
      label: t('menu.chat'),
      submenu: [
        { label: t('menu.search'), accelerator: 'CmdOrCtrl+F', click: send('menu:search') },
        { label: t('menu.history'), accelerator: 'CmdOrCtrl+Shift+H', click: send('menu:history') },
        { label: t('menu.regenerate'), accelerator: 'CmdOrCtrl+R', click: send('menu:regenerate') },
      ],
    },
    {
      label: t('menu.view'),
      submenu: [
        { role: 'togglefullscreen' },
        { role: 'resetZoom' },
        { role: 'zoomIn' },
        { role: 'zoomOut' },
        { type: 'separator' },
        { role: 'toggleDevTools' },
      ],
    },
    { role: 'windowMenu' },
  ];
  Menu.setApplicationMenu(Menu.buildFromTemplate(template));
}

// Daily update check against GitHub Releases; pushes `updates:available`
// to the window. Silent on failure (offline, rate-limited) — the user can
// always check manually from Settings → General.
function startUpdateChecks() {
  const run = async () => {
    try {
      const settings = loadSettings();
      if (settings.updateCheck === false) return;
      const update = await checkForUpdate({
        currentVersion: app.getVersion(),
        skippedVersion: settings.skippedUpdateVersion,
        fetchImpl: systemFetch,
      });
      if (update) BrowserWindow.getAllWindows()[0]?.webContents.send('updates:available', update);
    } catch {
      /* retry at the next interval */
    }
  };
  setTimeout(run, 10_000);
  setInterval(run, 24 * 60 * 60 * 1000);
}

function startApp() {
  // Encrypt API keys at rest with the OS keychain where available
  // (falls back to plaintext on e.g. Linux without a secret service)
  const canEncrypt = safeStorage.isEncryptionAvailable();
  initStorage(app.getPath('userData'), {
    encryptString: canEncrypt
      ? (text) => safeStorage.encryptString(text).toString('base64')
      : null,
    decryptString: canEncrypt
      ? (b64) => safeStorage.decryptString(Buffer.from(b64, 'base64'))
      : null,
  });
  // Deletions go to the OS trash so misclicks are recoverable
  setTrashItem((p) => shell.trashItem(p));
  // Menu labels and main-process error messages follow the UI language
  const settings = loadSettings();
  const locale = resolveLocale(settings.language, app.getLocale());
  setLocale(locale);
  applyNativeTheme(settings.theme); // before the window is created
  setFetch(systemFetch); // provider requests follow the system proxy
  // The page re-resolves the language at startup and when the setting
  // changes; the menu and spellcheck language follow it then
  registerIPC({
    fetchImpl: systemFetch,
    onLocaleChange: () => {
      buildMenu();
      const win = mainWindow();
      if (win) setSpellcheckLanguage(win, currentLocale());
    },
  });
  buildMenu();
  registerUploadsProtocol();

  const win = createWindow();
  setSpellcheckLanguage(win, locale);
  startUpdateChecks();
  // Recall, where the user has turned it on: catch the index up with what
  // changed since the last run, once the window has had time to settle
  if (settings.memory?.enabled) scheduleSync(4000);
}

/**
 * tavern://data/uploads/<file> serves a file of the uploads folder
 * (attachments, generated images). Nothing else in the data directory is
 * served: settings, and whatever an older install left there, are not the
 * page's to fetch.
 */
function registerUploadsProtocol() {
  protocol.handle('tavern', async (request) => {
    try {
      const { pathname } = new URL(request.url);
      const rel = decodeURIComponent(pathname).replace(/^\/+/, '');
      const filePath = resolveDataPath(rel);
      const uploadsRoot = path.resolve(dataDir(), 'uploads') + path.sep;
      if (!filePath.startsWith(uploadsRoot)) throw new Error('Not served');
      // Awaited inside the try: a missing file rejects asynchronously, and
      // returning the bare promise would skip the catch and surface as a
      // protocol error instead of a 404.
      return await net.fetch(url.pathToFileURL(filePath).toString());
    } catch {
      return new Response('Not found', { status: 404 });
    }
  });

}

/**
 * macOS spellchecks with the native, language-auto-detecting checker; on
 * other platforms Chromium needs the dictionary named. Chinese and Japanese
 * have no Chromium dictionaries: the default is kept rather than cleared.
 */
function setSpellcheckLanguage(win, locale) {
  if (process.platform === 'darwin') return;
  const dictionaries = { en: ['en-US'], es: ['es'] }[locale];
  if (!dictionaries) return;
  try {
    win.webContents.session.setSpellCheckerLanguages(dictionaries);
  } catch {}
}

// ---------------------------------------------------------------------------
// Lifecycle

// One instance per data folder. A second process would hold its own copy of
// the settings in memory and write the whole file back on every change and at
// quit, silently undoing whatever the first one saved in between (and both
// would append to the same chat files). The lock is released when the process
// exits, so the relaunch after an update install gets it as usual.
const isPrimaryInstance = app.requestSingleInstanceLock();
if (!isPrimaryInstance) {
  app.quit();
} else {
  app.on('second-instance', () => {
    // macOS can be running with every window closed
    if (!showMainWindow() && app.isReady()) createWindow();
  });
  app.whenReady().then(startApp);
}

// macOS: the Dock icon was clicked with every window closed
app.on('activate', () => {
  if (app.isReady() && BrowserWindow.getAllWindows().length === 0) createWindow();
});

app.on('quit', () => {
  killCliAgents();
  closeMemory();
});

app.on('window-all-closed', () => {
  if (process.platform !== 'darwin') app.quit();
});

// Chat writes run on a worker thread that dies with the process. By
// will-quit every window is closed, so nothing new can be queued: hold the
// quit until the queue has drained — once, and for a bounded time, so a
// stuck write can never keep the app from exiting.
let quitFlushed = false;
app.on('will-quit', (event) => {
  if (quitFlushed || !hasPendingChatWrites()) return;
  quitFlushed = true;
  event.preventDefault();
  flushChatWrites().finally(() => app.quit());
});
