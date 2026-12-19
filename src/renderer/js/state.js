// Renderer state, and what the views derive from it: the `state` object, the
// settings save helpers, the provider table (API providers and command-line
// agents), the request config for a send, the model context and pricing
// caches, generation runs, unread flags, the developer log and the undo
// stack. Nothing here touches the DOM at load (tests/state.test.js runs it
// under plain Node).

import { debounce } from './util.js';
import { ASSISTANT_NAME } from '../../shared/assistant.js';
import { PROVIDERS as API_PROVIDERS, chatProviderIds as apiChatProviderIds, imageProviderIds } from '../../shared/providers.js';
import { CLI_AGENTS, cliAgentIds, isCliAgent } from '../../shared/cliAgents.js';

// Everything a reply can come from: the providers reached over their API, and
// the command-line agents the user installed. The views read one table.
export const PROVIDERS = { ...API_PROVIDERS, ...CLI_AGENTS };
export { imageProviderIds, isCliAgent };

/** Whether command-line agents are switched on (Settings → Developer; the main process owns the switch). */
function cliAgentsEnabled() {
  return state.settings?.cliAgents?.enabled === true;
}

/** Providers the chat can use: the API ones, and the command-line agents while they are switched on. */
export function chatProviderIds() {
  return cliAgentsEnabled() ? [...apiChatProviderIds(), ...cliAgentIds()] : apiChatProviderIds();
}

// Every conversation is with the built-in assistant. The prompt builder
// (promptBuilder.js, from when the app also did role-play) is written for a
// "character card", so the assistant is described in that shape, with every card field
// empty: what the assistant is told comes from the system prompt setting.
export const ASSISTANT_CHARACTER = {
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
  currentChat: null, // the conversation on screen: {file, metadata, messages}
  view: 'chat', // chat | settings
  // Replies being generated, one per conversation at most (see Run below)
  runs: new Map(), // requestId -> Run
  undoStack: [], // snapshots of currentChat.messages (max 10)
  devLog: [], // {time, type: 'REQ'|'RES'|'ERR'|'INFO', message}
};

const saveNow = () => (state.settings ? window.tavern.settings.save(state.settings) : Promise.resolve());
export const scheduleSettingsSave = debounce(saveNow, 500);
export const saveSettingsNow = () => {
  scheduleSettingsSave.cancel();
  return saveNow();
};
// Blocking save for beforeunload, where async IPC may never arrive
export const saveSettingsSync = () => {
  if (!state.settings) return;
  scheduleSettingsSave.cancel();
  return window.tavern.settings.saveSync(state.settings);
};

/** Load what the app needs before its first paint: the settings and the presets. */
export async function loadAll() {
  const [settings, presets] = await Promise.all([
    window.tavern.settings.load(),
    window.tavern.presets.list(),
  ]);
  state.settings = settings;
  state.presets = presets;
}

// --- Generation runs --------------------------------------------------------

/**
 * A reply being generated. A run owns its chat object, so a conversation in
 * the background keeps receiving its reply after the user has opened another.
 * @typedef {object} Run
 * @property {string} requestId  the id its stream events carry
 * @property {string} file       the conversation's file
 * @property {object} chat       the conversation: {file, metadata, messages}
 * @property {object} msg        the message being written into (in chat.messages)
 * @property {object} [configOverride]  the image model's config, on an image turn
 * @property {string} provider   what answered, for the cost estimate
 * @property {string} model
 * @property {number} promptTokens  estimated size of the prompt that was sent
 * @property {boolean} sent      the request has left (a failure before that sent nothing)
 * @property {object} [usage]    token counts the provider reported
 * @property {boolean} [pushedSwipe]  the reply is a new alternative (undone if nothing comes back)
 * @property {string} [prevMes]  the text the message had before (restored if nothing comes back)
 * @property {string} [prevDate]
 * @property {Array} [baseAttachments]  the message's attachments before this run
 * @property {Promise[]} [imageTasks]   images still being saved for this reply
 */

/**
 * The key a conversation's per-conversation state is kept under (unread flag,
 * draft, notice). The folder name is part of it because the unread flags are
 * saved in settings.json in this form.
 */
export function convKey(file) {
  return `${ASSISTANT_NAME}/${file}`;
}

/** The run writing into the conversation stored as `file`, if any. */
export function runFor(file) {
  for (const run of state.runs.values()) {
    if (run.file === file) return run;
  }
  return null;
}

/** The run writing into this chat object, if any (a reloaded conversation is another object: use runFor). */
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
// provider doesn't report one" so auto mode doesn't refetch on every send. A
// list without a size (an agent's, or the offline fallback) says nothing about
// the model: it never replaces a size that is known.

export function rememberModelContext(provider, model, contextSize) {
  if (!model) return;
  const cache = (state.settings.modelContextCache ??= {});
  const key = `${provider}|${model}`;
  const value = contextSize > 0 ? contextSize : 0;
  if (!value && knownModelContext(provider, model) > 0) return;
  if (cache[key] !== value) {
    cache[key] = value;
    scheduleSettingsSave();
  }
}

/** Advertised max context for a model, 0 if known-unreported, undefined if never looked up. */
export function knownModelContext(provider, model) {
  // A command-line agent's models are not listed with sizes: the table holds a floor for all of them
  const cached = state.settings?.modelContextCache?.[`${provider}|${model}`];
  return cached || (PROVIDERS[provider]?.context ?? cached);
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
// settings.unreadConversations: {"Assistant/<file>.jsonl": true} — a reply landed
// while the conversation was backgrounded and hasn't been opened since.

export function markUnread(file) {
  (state.settings.unreadConversations ??= {})[convKey(file)] = true;
  scheduleSettingsSave();
}

export function clearUnread(file) {
  const key = convKey(file);
  if (state.settings?.unreadConversations?.[key]) {
    delete state.settings.unreadConversations[key];
    scheduleSettingsSave();
  }
}

export function isUnread(file) {
  return !!state.settings?.unreadConversations?.[convKey(file)];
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
  // A command-line agent is a choice only while the agents are switched on
  const allowed = (id) => !isCliAgent(id) || cliAgentsEnabled();
  let provider = allowed(s.activeAPI) ? s.activeAPI : apiChatProviderIds()[0];
  let model = null;
  if (override?.provider && PROVIDERS[override.provider] && allowed(override.provider)) {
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
