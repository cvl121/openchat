// What a request to a model is made with, worked out from the settings: the
// provider table the views read (API providers joined with the command-line
// agents), which providers can be chosen, the request config for a chat
// message (`apiConfig`) and for an image (`imageApiConfig`), and what the app
// remembers about models: their context sizes and prices (kept in the
// settings) and each provider's model list (kept for the session).
//
// Provider defaults, endpoints and key links themselves live in
// src/shared/providers.js, the agents in src/shared/cliAgents.js; this module
// only joins and reads them. No DOM (tests/config.test.js runs it under Node).

import { state, scheduleSettingsSave } from './state.js';
import {
  PROVIDERS as API_PROVIDERS,
  LOCAL_SERVER_PRESETS,
  chatProviderIds as apiChatProviderIds,
  imageProviderIds,
} from '../../shared/providers.js';
import { CLI_AGENTS, cliAgentIds, isCliAgent } from '../../shared/cliAgents.js';

// Everything a reply can come from: the providers reached over their API, and
// the command-line agents the user installed. The views read one table.
export const PROVIDERS = { ...API_PROVIDERS, ...CLI_AGENTS };
export { LOCAL_SERVER_PRESETS, imageProviderIds, isCliAgent };

/** Whether command-line agents are switched on (Settings → Developer; the Rust side owns the switch). */
function cliAgentsEnabled() {
  return state.settings?.cliAgents?.enabled === true;
}

/** Providers the chat can use: the API ones, and the command-line agents while they are switched on. */
export function chatProviderIds() {
  return cliAgentsEnabled() ? [...apiChatProviderIds(), ...cliAgentIds()] : apiChatProviderIds();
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

/**
 * Whether a request with `config` cannot be sent because its provider needs an
 * API key and none is set. The one test the chat view and the background
 * requests make before they send anything.
 */
export function missingKey(config) {
  return PROVIDERS[config.provider].requiresKey && !config.apiKey;
}

/**
 * Whether a request with `config` cannot be sent because its provider needs an
 * explicit model id (not a command-line agent, whose default is empty) and none
 * is chosen yet.
 */
export function missingModel(config) {
  return !isCliAgent(config.provider) && !String(config.model ?? '').trim();
}

// --- Model context cache -------------------------------------------------------
// settings.modelContextCache: {"provider|modelId": tokens} — the advertised max
// context of models that have actually been used or picked. 0 records "the
// provider doesn't report one" so auto mode doesn't refetch on every send. A
// list without a size (an agent's, or the offline fallback) says nothing about
// the model: it never replaces a size that is known.

/** Record a model's advertised context size in tokens (0 or none: the provider reports no size). */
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

/**
 * Record a model's price ({inPerM, outPerM}, USD per million tokens) as a
 * model list reported it. It is what a reply's cost is estimated from when
 * the provider does not report the charge itself.
 */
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

/** A model's recorded price ({inPerM, outPerM}), or null when none was ever listed. */
export function knownModelPricing(provider, model) {
  return state.settings?.modelPricingCache?.[`${provider}|${model}`] ?? null;
}

// --- Model lists ---------------------------------------------------------------
// One fetch per provider + key + server for the session, shared by Settings
// and the chat's model switcher, so a list that was loaded once is there the
// moment a picker opens. `force` asks the provider again (Refresh List).
const modelLists = new Map(); // key -> Promise<models>

/**
 * The provider's model list for `config` ({provider, apiKey, baseURL}):
 * resolves to [{id, name, context, pricing, imageOutput}], the fields a
 * provider does not report left out. Rejects when the provider cannot be
 * asked; that answer is not kept.
 */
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
