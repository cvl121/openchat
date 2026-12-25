// The page's whole reach into the Rust side: `window.tavern`. Each function
// here is one command of src-tauri/src/commands/ (which is where what the page
// may and may not ask for is decided: this file only gives the commands
// their names and argument order). `tests/commands.test.js` checks that every
// command and event name here matches the Rust side.
//
// Loaded by index.html before app.js, so that every other module finds
// window.tavern in place.

const { invoke: tauriInvoke, convertFileSrc } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

/**
 * `value` with every string in it well-formed Unicode: the same value where
 * all of them already are (the usual case: nothing is copied). Half of a
 * surrogate pair (text cut in the middle of an emoji) travels as an escape
 * the Rust side's JSON reader refuses, and the whole command with it; it
 * becomes U+FFFD, which is what would be stored for it anyway.
 */
function wellFormed(value) {
  if (typeof value === 'string') return value.isWellFormed() ? value : value.toWellFormed();
  if (Array.isArray(value)) {
    let copy = null;
    for (let i = 0; i < value.length; i++) {
      const item = wellFormed(value[i]);
      if (item !== value[i]) (copy ??= value.slice())[i] = item;
    }
    return copy ?? value;
  }
  if (value && typeof value === 'object') {
    let copy = null;
    for (const key of Object.keys(value)) {
      const item = wellFormed(value[key]);
      const name = wellFormed(key);
      if (item !== value[key] || name !== key) {
        copy ??= { ...value };
        if (name !== key) delete copy[key];
        copy[name] = item;
      }
    }
    return copy ?? value;
  }
  return value;
}

/** Run a command. A failure arrives as the message; the page's code expects an Error. */
async function invoke(command, args) {
  try {
    return await tauriInvoke(command, wellFormed(args));
  } catch (err) {
    throw new Error(typeof err === 'string' ? err : (err?.message ?? String(err)));
  }
}

// What happens to a conversation's file happens in the order the page asked
// for it: the page does not wait for one write before it asks for the next
// (a rewrite, then the reply's append), and commands sent together are not
// run in the order they were sent.
let conversationQueue = Promise.resolve();
function inOrder(command, args) {
  const run = () => invoke(command, args);
  const result = conversationQueue.then(run, run);
  conversationQueue = result.catch(() => {});
  return result;
}

const EVENTS = [
  'llm:chunk',
  'llm:reasoning',
  'llm:done',
  'llm:error',
  'llm:image',
  'menu:newChat',
  'menu:settings',
  'menu:search',
  'menu:history',
  'menu:regenerate',
  'updates:available',
  'updates:progress',
  'app:beforeClose',
];

// A streamed reply ends with one `llm:done` or `llm:error` event, and with
// the command's own answer. Multiplexing all page subscribers over one Tauri
// listener per channel guarantees every page handler runs synchronously
// before `replyEnded` resolves `send()`.
const channelListeners = new Map(); // channel -> Set<(payload) => void>
const channelAttached = new Set(); // channels with an active Tauri listener
const replyEnded = new Map(); // requestId -> () => void

function ensureChannel(channel) {
  if (channelAttached.has(channel)) return;
  channelAttached.add(channel);
  listen(channel, (event) => {
    const callbacks = channelListeners.get(channel);
    if (callbacks) {
      for (const cb of [...callbacks]) {
        try {
          cb(event.payload);
        } catch (err) {
          console.error(err);
        }
      }
    }
    if (channel === 'llm:done' || channel === 'llm:error') {
      const id = event.payload?.requestId;
      const done = replyEnded.get(id);
      if (done) {
        replyEnded.delete(id);
        done();
      }
    }
  });
}

for (const channel of ['llm:done', 'llm:error']) ensureChannel(channel);

/** Call `callback(payload)` for every event on `channel`. Returns the function that stops it. */
function on(channel, callback) {
  if (!EVENTS.includes(channel)) throw new Error(`Unknown channel: ${channel}`);
  ensureChannel(channel);
  let callbacks = channelListeners.get(channel);
  if (!callbacks) {
    callbacks = new Set();
    channelListeners.set(channel, callbacks);
  }
  callbacks.add(callback);
  return () => {
    callbacks.delete(callback);
  };
}

async function send(requestId, messages, config) {
  if (typeof requestId !== 'string' || !requestId) {
    throw new Error('llm:send requires a string requestId');
  }
  if (replyEnded.has(requestId)) {
    throw new Error(`llm:send: request ${requestId} is already active`);
  }
  const ended = new Promise((resolve) => replyEnded.set(requestId, resolve));
  let outcome;
  try {
    outcome = await invoke('llm_send', { requestId, messages, config });
  } catch (err) {
    replyEnded.delete(requestId);
    throw err;
  }
  // `streamed`: the request was taken on, so its closing event is on its way
  if (outcome.streamed) await ended;
  else replyEnded.delete(requestId);
  if (!outcome.ok) throw new Error(outcome.error ?? '');
}

window.tavern = {
  settings: {
    load: () => invoke('settings_load'),
    save: (settings) => invoke('settings_save', { settings }),
    // Drop an encrypted key blob that can no longer be decrypted; resolves
    // to the settings as a fresh load() returns them
    discardStoredKeys: () => invoke('settings_discard_stored_keys'),
  },
  chats: {
    // Conversations, each named by its file. All of them are the assistant's:
    // the Rust side decides the folder.
    list: () => inOrder('chats_list'),
    create: (userName) => inOrder('chats_create', { userName }),
    load: (file) => inOrder('chats_load', { file }),
    append: (file, message) => inOrder('chats_append', { file, message }),
    rewrite: (file, metadata, messages) => inOrder('chats_rewrite', { file, metadata, messages }),
    delete: (file) => inOrder('chats_delete', { file }),
    search: (query) => invoke('chats_search', { query }),
    export: (file, format) => invoke('chats_export', { file, format }),
    import: (sourcePath) => invoke('chats_import', { sourcePath }),
  },
  presets: {
    list: () => invoke('presets_list'),
    save: (preset) => invoke('presets_save', { preset }),
    delete: (name) => invoke('presets_delete', { name }),
    import: (filePath) => invoke('presets_import', { filePath }),
    export: (name) => invoke('presets_export', { name }),
  },
  llm: {
    send,
    stop: (requestId) => invoke('llm_stop', { requestId }),
    models: (config) => invoke('llm_models', { config }),
    test: (config) => invoke('llm_test', { config }),
    credits: (config) => invoke('llm_credits', { config }),
    // requestId is optional: pass one to make the completion cancellable via stop(requestId)
    complete: (messages, config, requestId) => invoke('llm_complete', { messages, config, requestId }),
  },
  dialog: {
    openFile: (options) => invoke('dialog_open_file', { options }),
    openDirectory: () => invoke('dialog_open_directory'),
  },
  files: {
    importUpload: (sourcePath) => invoke('files_import_upload', { sourcePath }),
    saveUpload: (name, dataUrl) => invoke('files_save_upload', { name, dataUrl }),
    readUpload: (file) => invoke('files_read_upload', { file }),
    exportUpload: (file) => invoke('files_export_upload', { file }),
    // The address an upload is shown from (tavern://, served from uploads/ only)
    uploadURL: (file) => convertFileSrc(`uploads/${file}`, 'tavern'),
  },
  memory: {
    // Passages of earlier conversations and of saved documents that bear on a question
    search: (options) => invoke('memory_search', { options }),
    status: () => invoke('memory_status'),
    sync: () => invoke('memory_sync'),
    rebuild: () => invoke('memory_rebuild'),
    listDocuments: () => invoke('memory_list_documents'),
    documentExtensions: () => invoke('memory_document_extensions'),
    addDocuments: (paths) => invoke('memory_add_documents', { paths }),
    removeDocument: (file) => invoke('memory_remove_document', { file }),
  },
  agents: {
    // Command-line agents (Claude Code, Codex CLI): the switches and which programs were found
    status: () => invoke('agents_status'),
    // Ask for the switches to change; switching one on is confirmed by the user in a native dialog
    configure: (next) => invoke('agents_configure', { next }),
  },
  openrouter: {
    // Browser sign-in; resolves to the API key OpenRouter issues for this app
    signIn: () => invoke('openrouter_sign_in'),
    cancelSignIn: () => invoke('openrouter_cancel_sign_in'),
  },
  misc: {
    openExternal: (url) => invoke('misc_open_external', { url }),
    copyText: (text) => invoke('misc_copy_text', { text }),
    dataDir: () => invoke('misc_data_dir'),
    importDataFolder: (dir) => invoke('misc_import_data_folder', { dir }),
    appVersion: () => invoke('misc_app_version'),
  },
  updates: {
    check: () => invoke('updates_check'),
    supported: () => invoke('updates_supported'),
    download: () => invoke('updates_download'),
    install: () => invoke('updates_install'),
  },
  i18n: {
    // Keep the Rust side (menu, error messages) on the page's locale
    setLocale: (code) => invoke('i18n_set_locale', { code }),
  },
  app: {
    // Answer to `app:beforeClose`: what was pending is written, the window may close
    readyToClose: () => invoke('app_ready_to_close'),
  },
  on,
};
