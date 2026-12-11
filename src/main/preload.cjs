// Context bridge: the only surface the renderer can reach.
const { contextBridge, ipcRenderer, webUtils } = require('electron');

async function invoke(channel, ...args) {
  const result = await ipcRenderer.invoke(channel, ...args);
  if (result && result.ok === false) throw new Error(result.error);
  // `data` may legitimately be null (e.g. updates:check when up to date) —
  // never fall back to returning the { ok, data } wrapper itself.
  return result && result.ok === true ? result.data : result;
}

const PUSH_CHANNELS = ['llm:chunk', 'llm:reasoning', 'llm:done', 'llm:error', 'llm:image', 'menu:newChat', 'menu:settings', 'menu:search', 'menu:history', 'menu:regenerate', 'updates:available', 'updates:progress'];

contextBridge.exposeInMainWorld('tavern', {
  settings: {
    load: () => invoke('settings:load'),
    save: (s) => invoke('settings:save', s),
    // Synchronous: used on beforeunload where async IPC may not complete
    saveSync: (s) => ipcRenderer.sendSync('settings:saveSync', s),
    // Drop an encrypted key blob that can no longer be decrypted; resolves
    // to the settings as a fresh load() returns them
    discardStoredKeys: () => invoke('settings:discardStoredKeys'),
  },
  chats: {
    // Conversations, each named by its file. All of them are the assistant's:
    // the main process decides the folder.
    list: () => invoke('chats:list'),
    create: (userName) => invoke('chats:create', userName),
    load: (file) => invoke('chats:load', file),
    append: (file, msg) => invoke('chats:append', file, msg),
    rewrite: (file, meta, msgs) => invoke('chats:rewrite', file, meta, msgs),
    delete: (file) => invoke('chats:delete', file),
    search: (query) => invoke('chats:search', query),
    export: (file, format) => invoke('chats:export', file, format),
    import: (sourcePath) => invoke('chats:import', sourcePath),
  },
  presets: {
    list: () => invoke('presets:list'),
    save: (preset) => invoke('presets:save', preset),
    delete: (name) => invoke('presets:delete', name),
    import: (filePath) => invoke('presets:import', filePath),
    export: (name) => invoke('presets:export', name),
  },
  llm: {
    send: (requestId, messages, config) => invoke('llm:send', requestId, messages, config),
    stop: (requestId) => invoke('llm:stop', requestId),
    models: (config) => invoke('llm:models', config),
    test: (config) => invoke('llm:test', config),
    credits: (config) => invoke('llm:credits', config),
    // requestId is optional: pass one to make the completion cancellable via stop(requestId)
    complete: (messages, config, requestId) => invoke('llm:complete', messages, config, requestId),
  },
  dialog: {
    openFile: (options) => invoke('dialog:openFile', options),
    openDirectory: () => invoke('dialog:openDirectory'),
  },
  files: {
    importUpload: (sourcePath) => invoke('files:importUpload', sourcePath),
    saveUpload: (name, dataURL) => invoke('files:saveUpload', name, dataURL),
    readUpload: (file) => invoke('files:readUpload', file),
    exportUpload: (file) => invoke('files:exportUpload', file),
  },
  memory: {
    // Passages of earlier conversations and of saved documents that bear on a question
    search: (options) => invoke('memory:search', options),
    status: () => invoke('memory:status'),
    sync: () => invoke('memory:sync'),
    rebuild: () => invoke('memory:rebuild'),
    listDocuments: () => invoke('memory:listDocuments'),
    documentExtensions: () => invoke('memory:documentExtensions'),
    addDocuments: (paths) => invoke('memory:addDocuments', paths),
    removeDocument: (file) => invoke('memory:removeDocument', file),
  },
  agents: {
    // Command-line agents (Claude Code, Codex CLI): the switches and which programs were found
    status: () => invoke('agents:status'),
    // Ask for the switches to change; switching one on is confirmed by the user in a native dialog
    configure: (next) => invoke('agents:configure', next),
  },
  openrouter: {
    // Browser sign-in; resolves to the API key OpenRouter issues for this app
    signIn: () => invoke('openrouter:signIn'),
    cancelSignIn: () => invoke('openrouter:cancelSignIn'),
  },
  misc: {
    // Mint the resolved path so main-process import handlers will accept it.
    // webUtils only yields paths for genuine dropped/picked File objects, so
    // the renderer can't mint arbitrary paths through here.
    pathForFile: (file) => {
      const p = webUtils.getPathForFile(file);
      if (p) ipcRenderer.send('paths:mint', p);
      return p;
    },
    openExternal: (u) => invoke('misc:openExternal', u),
    dataDir: () => invoke('misc:dataDir'),
    importDataFolder: (dir) => invoke('misc:importDataFolder', dir),
    appVersion: () => invoke('misc:appVersion'),
  },
  updates: {
    check: () => invoke('updates:check'),
    supported: () => invoke('updates:supported'),
    download: () => invoke('updates:download'),
    install: () => invoke('updates:install'),
  },
  i18n: {
    // Keep the main process (menu, error messages) on the renderer's locale
    setLocale: (code) => ipcRenderer.send('i18n:setLocale', code),
  },
  on: (channel, callback) => {
    if (!PUSH_CHANNELS.includes(channel)) throw new Error(`Unknown channel: ${channel}`);
    const listener = (_event, payload) => callback(payload);
    ipcRenderer.on(channel, listener);
    return () => ipcRenderer.removeListener(channel, listener);
  },
});
