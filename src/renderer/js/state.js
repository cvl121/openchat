// Central app state plus settings persistence
// with a 500ms debounce.

import { debounce } from './util.js';
import { ASSISTANT_NAME } from '../../shared/assistant.js';
import { PROVIDERS, chatProviderIds, imageProviderIds } from '../../shared/providers.js';

export { PROVIDERS, chatProviderIds, imageProviderIds };

// Every conversation is with the built-in assistant. The chat engine keys a
// conversation by its character's name, so the assistant is described in the
// shape of a character card; its chats live in the "Assistant" chat folder.
export const ASSISTANT_CHARACTER = {
  filename: null,
  mtime: 0,
  card: {
    data: {
      name: ASSISTANT_NAME,
      description: '',
      personality: '',
      scenario: '',
      first_mes: '',
      alternate_greetings: [],
      mes_example: '',
      system_prompt: '',
      post_history_instructions: '',
      tags: [],
    },
  },
};

export const DEFAULT_CHAT_SYSTEM_PROMPT =
  'You are a helpful assistant. Answer clearly and concisely, using markdown when it helps.';

// Structured sections survive repeated re-folding far better than free prose:
// each compression pass rewrites the summary, and prose drifts while labeled
// facts mostly carry over verbatim. The sections are those of a working
// conversation with an assistant: what is being done, what was settled, what
// was produced, and what is still open.
export const DEFAULT_COMPRESSION_PROMPT =
  'Compress the conversation into a structured brief so that it can continue seamlessly. Use exactly these sections:\n' +
  'GOAL: what the user is working on or trying to find out, and any background they gave about themselves.\n' +
  'FACTS: established facts, decisions, preferences, and constraints, one per line.\n' +
  'WORK: code, text, or other results produced so far, with their current state. ' +
  'Keep exact names, identifiers, numbers, commands, file paths, and URLs.\n' +
  'OPEN: unanswered questions, pending tasks, and agreed next steps.\n' +
  'LATEST: what the most recent messages were about.\n' +
  'Leave out a section that has nothing to say. ' +
  'When folding in an existing summary, keep its still-relevant lines and update the rest. ' +
  'No commentary outside the sections. Keep it under 350 words.';

export const state = {
  settings: null,
  presets: [],
  conversations: [], // [{file, metadata, messageCount, mtime, preview}]
  selectedCharacter: null, // the assistant once a conversation is open, else null
  currentChat: null, // {file, metadata, messages}
  view: 'chat', // chat | settings
  // In-flight generations, one per conversation. Each run owns its chat
  // object so background conversations keep receiving chunks after the user
  // switches away. run = {requestId, character, charName, file, chat, msg, configOverride}
  runs: new Map(), // requestId -> run
  undoStack: [], // snapshots of currentChat.messages (max 10)
  devLog: [], // {time, type: 'REQ'|'RES'|'ERR'|'INFO', message}
};

const saveNow = () => window.tavern.settings.save(state.settings);
export const scheduleSettingsSave = debounce(saveNow, 500);
export const saveSettingsNow = saveNow;
// Blocking save for beforeunload, where async IPC may never arrive
export const saveSettingsSync = () => window.tavern.settings.saveSync(state.settings);

export async function loadAll() {
  const [settings, presets] = await Promise.all([
    window.tavern.settings.load(),
    window.tavern.presets.list(),
  ]);
  state.settings = settings;
  state.presets = presets;
}

// --- Generation runs --------------------------------------------------------

export function convKey(charName, file) {
  return `${charName}/${file}`;
}

export function runFor(charName, file) {
  for (const run of state.runs.values()) {
    if (run.charName === charName && run.file === file) return run;
  }
  return null;
}

export function runForChat(chat) {
  if (!chat) return null;
  for (const run of state.runs.values()) {
    if (run.chat === chat) return run;
  }
  return null;
}

export function currentChatRun() {
  return runForChat(state.currentChat);
}

/** Whether the conversation on screen is generating. Background runs never block the UI. */
export function isCurrentChatGenerating() {
  return !!currentChatRun();
}

// --- Model context cache -------------------------------------------------------
// settings.modelContextCache: {"provider|modelId": tokens} — the advertised max
// context of models that have actually been used or picked. 0 records "the
// provider doesn't report one" so auto mode doesn't refetch on every send.

export function rememberModelContext(provider, model, contextSize) {
  if (!model) return;
  const cache = (state.settings.modelContextCache ??= {});
  const key = `${provider}|${model}`;
  const value = contextSize > 0 ? contextSize : 0;
  if (cache[key] !== value) {
    cache[key] = value;
    scheduleSettingsSave();
  }
}

/** Advertised max context for a model, 0 if known-unreported, undefined if never looked up. */
export function knownModelContext(provider, model) {
  return state.settings?.modelContextCache?.[`${provider}|${model}`];
}

// settings.modelPricingCache: {"provider|modelId": {inPerM, outPerM}} — USD per
// million tokens for models that have been listed or used. OpenRouter reports
// pricing in its model list; other providers stay unknown (no cost shown).

export function rememberModelPricing(provider, model, pricing) {
  if (!model || !pricing) return;
  const cache = (state.settings.modelPricingCache ??= {});
  const key = `${provider}|${model}`;
  const cur = cache[key];
  if (cur?.inPerM !== pricing.inPerM || cur?.outPerM !== pricing.outPerM) {
    cache[key] = { inPerM: pricing.inPerM, outPerM: pricing.outPerM };
    scheduleSettingsSave();
  }
}

export function knownModelPricing(provider, model) {
  return state.settings?.modelPricingCache?.[`${provider}|${model}`] ?? null;
}

// --- Model lists ---------------------------------------------------------------
// One fetch per provider + key + server for the session, shared by Settings
// and the chat's model switcher, so a list that was loaded once is there the
// moment a picker opens. `force` asks the provider again (Refresh List).
const modelLists = new Map(); // key -> Promise<models>

export function fetchModels(config, { force = false } = {}) {
  const key = `${config.provider}|${config.apiKey}|${config.baseURL}`;
  if (force) modelLists.delete(key);
  let pending = modelLists.get(key);
  if (!pending) {
    pending = window.tavern.llm.models(config);
    modelLists.set(key, pending);
    // A failed fetch is not an answer: the next picker asks again
    pending.catch(() => {
      if (modelLists.get(key) === pending) modelLists.delete(key);
    });
  }
  return pending;
}

// --- Unread conversations ----------------------------------------------------
// settings.unreadConversations: {"CharName/file.jsonl": true} — a reply landed
// while the conversation was backgrounded and hasn't been opened since.

export function markUnread(charName, file) {
  (state.settings.unreadConversations ??= {})[convKey(charName, file)] = true;
  scheduleSettingsSave();
}

export function clearUnread(charName, file) {
  const key = convKey(charName, file);
  if (state.settings?.unreadConversations?.[key]) {
    delete state.settings.unreadConversations[key];
    scheduleSettingsSave();
  }
}

export function isUnread(charName, file) {
  return !!state.settings?.unreadConversations?.[convKey(charName, file)];
}

export function isAdvanced() {
  return state.settings?.uiMode === 'advanced';
}

export function chatSystemPrompt() {
  return state.settings?.chatSystemPrompt?.trim() || DEFAULT_CHAT_SYSTEM_PROMPT;
}

/**
 * Resolve the active provider/model/key/params into one request config.
 * `override` ({provider, model}, e.g. a conversation's remembered model) wins
 * over the globals when its provider is still usable (known + keyed).
 */
export function apiConfig(override = null) {
  const s = state.settings;
  let provider = s.activeAPI;
  let model = null;
  if (override?.provider && PROVIDERS[override.provider]) {
    const usable = !PROVIDERS[override.provider].requiresKey || !!s.apiKeys[override.provider];
    if (usable) {
      provider = override.provider;
      model = override.model || null;
    }
  }
  return {
    provider,
    apiKey: s.apiKeys[provider] ?? '',
    baseURL: s.baseURLs?.[provider] ?? '',
    model: model || s.models?.[provider] || PROVIDERS[provider].defaultModel,
    params: { ...s.generationParams },
    requestImages: !!s.requestImageOutput,
  };
}

/** Config for the image-generation button: dedicated provider/model, or the chat one. */
export function imageApiConfig() {
  const s = state.settings;
  const provider = s.imageGen?.provider || s.activeAPI;
  return {
    provider,
    apiKey: s.apiKeys[provider] ?? '',
    baseURL: s.baseURLs?.[provider] ?? '',
    model: s.imageGen?.model || s.models?.[provider] || PROVIDERS[provider].defaultModel,
    params: { ...s.generationParams },
    requestImages: true,
    // Provider-specific image options from Settings → Images (NovelAI only so far)
    image: provider === 'novelai' ? { ...(s.imageGen?.novelai ?? {}) } : null,
  };
}

/** The provider an image turn goes to: the dedicated one, or the chat provider ("Same as chat"). */
export function imageProviderId() {
  const s = state.settings;
  return s?.imageGen?.provider || s?.activeAPI;
}

/**
 * Whether image generation is on AND its provider can draw. "Same as chat"
 * with a chat provider that has no image output would send the prompt to a
 * text model and get prose back, so the image button treats that as unavailable.
 */
export function imageGenAvailable() {
  return !!state.settings?.imageGen?.enabled && !!PROVIDERS[imageProviderId()]?.imageGen;
}

/** The name the user's messages are saved under. */
export function userName() {
  return state.settings.userName || 'User';
}

export function devLog(type, message) {
  if (!state.settings?.developerMode) return;
  state.devLog.push({ time: new Date().toISOString(), type, message: String(message).slice(0, 4000) });
  if (state.devLog.length > 500) state.devLog.splice(0, state.devLog.length - 500);
  document.dispatchEvent(new CustomEvent('devlog-updated'));
}

// Depth-capped AND byte-capped: each snapshot is a full copy of the chat, so
// ten snapshots of a 20 MB conversation would quietly retain 200 MB.
const UNDO_MAX_DEPTH = 10;
const UNDO_MAX_BYTES = 50 * 1024 * 1024;

// Each snapshot keeps a reference to the live message object next to its
// serialized fields, so popUndo can restore *in place*: chat.js caches
// rendered markdown, measured heights and reasoning text in WeakMaps keyed
// by message identity, and swapping in a fresh clone would orphan them all.
//
// The compression summary rides along: it stands in for messages by index
// (upToIndex), so it is only meaningful next to the message list it was
// written for. Deletes and rewinds shift or drop it; undoing them has to put
// back the summary that matched the restored messages.
export function pushUndo() {
  if (!state.currentChat) return;
  const snapshot = state.currentChat.messages.map((msg) => ({ msg, json: JSON.stringify(msg) }));
  snapshot.summary = JSON.stringify(state.currentChat.metadata?.summary ?? null);
  snapshot.bytes = snapshot.reduce((sum, s) => sum + s.json.length, 0) + snapshot.summary.length;
  state.undoStack.push(snapshot);
  if (state.undoStack.length > UNDO_MAX_DEPTH) state.undoStack.shift();
  let bytes = state.undoStack.reduce((sum, s) => sum + s.bytes, 0);
  while (state.undoStack.length > 1 && bytes > UNDO_MAX_BYTES) {
    bytes -= state.undoStack.shift().bytes;
  }
}

export function popUndo() {
  if (!state.undoStack.length || !state.currentChat) return false;
  const snapshot = state.undoStack.pop();
  state.currentChat.messages = snapshot.map(({ msg, json }) => {
    const fields = JSON.parse(json);
    for (const key of Object.keys(msg)) if (!(key in fields)) delete msg[key];
    return Object.assign(msg, fields);
  });
  const summary = snapshot.summary ? JSON.parse(snapshot.summary) : null;
  if (state.currentChat.metadata) {
    if (summary) state.currentChat.metadata.summary = summary;
    else delete state.currentChat.metadata.summary;
  }
  return true;
}
