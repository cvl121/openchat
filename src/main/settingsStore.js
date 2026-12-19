// Settings: user/settings.json. Defaults, loading (merging what the file has
// over the defaults, and repairing what an older version left), saving, the
// API keys (encrypted with the OS keychain where there is one), and the two
// command-line agent switches, which only the main process may change.
//
// Electron-free: the keychain functions are handed in by storage.initStorage.

import fs from 'node:fs';
import path from 'node:path';
import { PROVIDERS, NOVELAI_DEFAULTS, NOVELAI_SIZES, NOVELAI_SAMPLERS } from '../shared/providers.js';
import { isCliAgent } from '../shared/cliAgents.js';
import { dataDir, writeFileAtomic } from './dataFolder.js';

// OS-keychain string encryption (Electron safeStorage), injected so that this
// module stays Electron-free. Null = keys are stored in plain text.
let SECRETS = { encryptString: null, decryptString: null };

/** A (new) data folder is in use: take its keychain functions and forget what was read from the last one. */
export function resetSettingsStore(secrets = {}) {
  SECRETS = {
    encryptString: secrets.encryptString ?? null,
    decryptString: secrets.decryptString ?? null,
  };
  guardedCliAgents = null;
}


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
  // Dedicated image generation (the image button): provider '' = same as chat.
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
  textButtons: false, // short text labels instead of icon buttons
  unreadConversations: {}, // "Assistant/<file>.jsonl" -> true (reply finished while backgrounded)
  modelContextCache: {}, // "provider|modelId" -> advertised max context (0 = provider doesn't report one)
  modelPricingCache: {}, // "provider|modelId" -> {inPerM, outPerM} USD per million tokens
  pinnedConversations: [], // conversation files pinned to the top of the sidebar
  showCostEstimates: true, // estimate per-reply cost from token counts and known model pricing
  showThinking: true, // display reasoning-model thinking blocks above replies
  updateCheck: true, // daily version check against GitHub Releases
  skippedUpdateVersion: '', // release the user chose to ignore
  developerMode: false,
  // Command-line agents (Claude Code, Codex CLI). Only the main process
  // changes this, after asking the user in a native dialog: see setCliAgents.
  cliAgents: { enabled: false, dataAccess: false },
  onboardingComplete: false,
  sidebarWidth: 280,
  chatInputHeight: 38, // user-resizable input bar base height (px; the renderer clamps to >= 38)
};

function settingsPath() {
  return path.join(dataDir(), 'user', 'settings.json');
}

let quarantinedText = null; // the corrupt contents already copied aside this session

/**
 * Salvage what we can from a settings.json that failed to parse: the file is
 * copied aside (never silently replaced by defaults on the next save) and the
 * encrypted API-key blob is pulled out by regex so the user's keys survive
 * even when the surrounding JSON is damaged. Returns the blob, or null.
 */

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

// The command-line agent switches: whether the agents may be started, and
// whether they may read the data folder. Starting a program on the user's
// computer is not something a page may switch on for itself: the value is
// what the settings file holds, it changes only through setCliAgents (the
// main process, after a native confirmation), and saveSettings writes it back
// whatever the page sent. Null until the file has been read.
let guardedCliAgents = null;

const cleanCliAgents = (value) => {
  const enabled = value?.enabled === true;
  return { enabled, dataAccess: enabled && value?.dataAccess === true };
};

/** The command-line agent switches as the settings file has them: { enabled, dataAccess }. */
export function cliAgentsState() {
  if (!guardedCliAgents) loadSettings();
  return { ...guardedCliAgents };
}

/** Change the command-line agent switches. Main process only; never reachable with a value the page chose unasked. */
export function setCliAgents(next) {
  const value = cleanCliAgents(next);
  let raw = {};
  const file = settingsPath();
  if (fs.existsSync(file)) {
    const text = fs.readFileSync(file, 'utf8');
    try {
      const parsed = JSON.parse(text);
      if (parsed && typeof parsed === 'object' && !Array.isArray(parsed)) raw = parsed;
    } catch (err) {
      const salvaged = quarantineCorruptSettings(text, err);
      if (salvaged) raw.apiKeysEncrypted = salvaged;
    }
  }
  raw.cliAgents = value;
  // With the agents off, a conversation must not be left pointing at one
  if (!value.enabled && isCliAgent(raw.activeAPI)) raw.activeAPI = DEFAULT_SETTINGS.activeAPI;
  writeFileAtomic(file, JSON.stringify(raw, null, 2));
  guardedCliAgents = value;
  return { ...value };
}

/**
 * The settings: the file's values over the defaults, with what an older
 * version left behind repaired (a provider that no longer exists, a size the
 * image provider dropped) and the API keys decrypted. Never throws: a missing
 * file gives the defaults, a damaged one is copied aside and gives the
 * defaults plus whatever keys could be salvaged.
 */
export function loadSettings() {
  // Deep-clone defaults so callers can never mutate the shared DEFAULT_SETTINGS
  // objects through nested fields (apiKeys, models, pinnedConversations, …)
  const base = structuredClone(DEFAULT_SETTINGS);
  guardedCliAgents = cleanCliAgents(null);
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
      cliAgents: cleanCliAgents(raw.cliAgents),
      imageGen: {
        ...base.imageGen,
        ...(raw.imageGen ?? {}),
        novelai: { ...base.imageGen.novelai, ...(raw.imageGen?.novelai ?? {}) },
      },
    };
    // Settings saved by older versions may reference a provider that no
    // longer exists — fall back to the default rather than crash the UI.
    // Image-only providers (NovelAI) can't chat, so they never qualify.
    // A command-line agent is a valid choice only while the agents are on.
    guardedCliAgents = { ...settings.cliAgents };
    const agentChosen = isCliAgent(settings.activeAPI) && settings.cliAgents.enabled;
    if (!agentChosen && (!PROVIDERS[settings.activeAPI] || PROVIDERS[settings.activeAPI].imageOnly)) {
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

/**
 * Write the settings. Two things are not the caller's to decide: the
 * command-line agent switches (written as the file already has them), and an
 * encrypted key blob that could not be decrypted (kept as it is, so the keys
 * in it are not lost to a save made while the keychain was locked).
 */
export function saveSettings(settings) {
  const { apiKeys, apiKeysEncrypted, apiKeysDecryptFailed, cliAgents: _fromCaller, ...rest } = settings;
  // Not the caller's to change (see cliAgentsState)
  rest.cliAgents = cliAgentsState();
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
