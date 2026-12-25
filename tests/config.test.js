// src/renderer/js/config.js: which providers can be chosen, the request
// config, whether a request can be sent and whether an image can be drawn,
// and what is remembered of a model's context size.

import test from 'node:test';
import assert from 'node:assert/strict';
import { state, scheduleSettingsSave } from '../src/renderer/js/state.js';
import {
  LOCAL_SERVER_PRESETS,
  PROVIDERS,
  apiConfig,
  chatProviderIds,
  imageGenAvailable,
  knownModelContext,
  missingKey,
  missingModel,
  rememberModelContext,
} from '../src/renderer/js/config.js';

function reset(settings = {}) {
  state.settings = { apiKeys: {}, ...settings };
}

test('the provider table joins the API providers and the command-line agents; agents can be chosen only while switched on', () => {
  assert.ok(PROVIDERS.local && PROVIDERS.openrouter && PROVIDERS['claude-code']);
  reset({ activeAPI: 'claude-code', cliAgents: { enabled: false }, generationParams: {} });
  assert.equal(chatProviderIds()[0], 'local');
  assert.ok(!chatProviderIds().includes('claude-code'));
  assert.equal(apiConfig().provider, 'local');
  reset({ cliAgents: { enabled: true } });
  assert.ok(chatProviderIds().includes('claude-code'));
  // Never an image-only provider
  assert.ok(!chatProviderIds().includes('novelai'));
});

test('apiConfig: the active provider with its key and model; a conversation\'s own model wins while its provider is usable', () => {
  reset({
    activeAPI: 'openai',
    apiKeys: { openai: 'sk-1' },
    models: { openai: 'gpt-x' },
    generationParams: { temperature: 0.5 },
    requestImageOutput: false,
  });
  assert.deepEqual(apiConfig(), {
    provider: 'openai',
    apiKey: 'sk-1',
    baseURL: '',
    model: 'gpt-x',
    params: { temperature: 0.5 },
    requestImages: false,
  });
  // The params are a copy: a caller may change them for its request
  assert.notEqual(apiConfig().params, state.settings.generationParams);
  // A conversation that remembers a provider with no key falls back to the active one
  assert.equal(apiConfig({ provider: 'claude', model: 'claude-x' }).provider, 'openai');
  state.settings.apiKeys.claude = 'sk-2';
  const own = apiConfig({ provider: 'claude', model: 'claude-x' });
  assert.deepEqual([own.provider, own.model, own.apiKey], ['claude', 'claude-x', 'sk-2']);
  // With no model chosen, the table's default
  assert.equal(apiConfig({ provider: 'claude' }).model, PROVIDERS.claude.defaultModel);
  // A conversation override pointing at local works without an API key
  const localCfg = apiConfig({ provider: 'local', model: 'llama3.3:latest' });
  assert.deepEqual([localCfg.provider, localCfg.model, localCfg.apiKey], ['local', 'llama3.3:latest', '']);
  assert.ok(LOCAL_SERVER_PRESETS.some((p) => p.id === 'ollama'));
});

test('missingKey and missingModel: local and agents need no key; non-agent providers need a model id', () => {
  assert.equal(missingKey({ provider: 'openai', apiKey: '' }), true);
  assert.equal(missingKey({ provider: 'openai', apiKey: 'sk-1' }), false);
  assert.equal(missingKey({ provider: 'local', apiKey: '' }), false);
  assert.equal(missingKey({ provider: 'claude-code', apiKey: '' }), false);

  assert.equal(missingModel({ provider: 'local', model: '' }), true);
  assert.equal(missingModel({ provider: 'local', model: '   ' }), true);
  assert.equal(missingModel({ provider: 'local', model: 'llama3.3' }), false);
  assert.equal(missingModel({ provider: 'claude-code', model: '' }), false);
});

test('imageGenAvailable: on, and the provider it resolves to can draw', () => {
  reset({ activeAPI: 'claude', imageGen: { enabled: false, provider: '' } });
  assert.equal(imageGenAvailable(), false);
  // "Same as chat" with a chat provider that has no image output
  state.settings.imageGen.enabled = true;
  assert.equal(imageGenAvailable(), false);
  // A dedicated image provider makes it usable regardless of the chat one
  state.settings.imageGen.provider = 'novelai';
  assert.equal(imageGenAvailable(), true);
  // "Same as chat" with an image-capable chat provider
  state.settings.imageGen.provider = '';
  state.settings.activeAPI = 'openrouter';
  assert.equal(imageGenAvailable(), true);
});

test('a model list without sizes never replaces a context size that is known', () => {
  globalThis.window = { tavern: { settings: { save: async () => {} } } };
  try {
    reset({ cliAgents: { enabled: true, dataAccess: false } });
    // An agent's models are listed without sizes: the table holds a floor for all of them, and a
    // zero in the cache does not stand against it
    state.settings.modelContextCache = { 'claude-code|sonnet': 0 };
    assert.equal(knownModelContext('claude-code', 'sonnet'), 200000);

    rememberModelContext('openai', 'gpt-x', 128000);
    rememberModelContext('openai', 'gpt-x', 0); // the offline fallback list
    assert.equal(knownModelContext('openai', 'gpt-x'), 128000);
    // With nothing known, "reports none" is still remembered, and never looked up is still undefined
    rememberModelContext('openai', 'gpt-y', 0);
    assert.equal(knownModelContext('openai', 'gpt-y'), 0);
    assert.equal(knownModelContext('openai', 'gpt-z'), undefined);
  } finally {
    scheduleSettingsSave.cancel(); // remembering a size schedules a save, which has nowhere to go here
    delete globalThis.window;
  }
});
