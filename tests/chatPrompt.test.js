// src/renderer/js/views/chat/prompt.js: the context size a request is built
// for (`resolveContextSize`). Building the prompt itself needs the Rust side
// for attachments and recall; what goes into it is covered by
// tests/promptBuilder.test.js and tests/recall.test.js.

import test from 'node:test';
import assert from 'node:assert/strict';
import { state, scheduleSettingsSave } from '../src/renderer/js/state.js';
import { apiConfig, knownModelContext } from '../src/renderer/js/config.js';
import { resolveContextSize } from '../src/renderer/js/views/chat/prompt.js';

test('resolveContextSize: a model list without sizes leaves the size that is known', async () => {
  let asked = 0;
  globalThis.window = {
    tavern: {
      settings: { save: async () => {} },
      llm: {
        models: async () => {
          asked++;
          return [{ id: 'sonnet' }];
        },
      },
    },
  };
  try {
    state.settings = {
      activeAPI: 'claude-code',
      cliAgents: { enabled: true, dataAccess: false },
      apiKeys: {},
      models: { 'claude-code': 'sonnet' },
      showCostEstimates: true, // makes the first send ask for the list
      generationParams: { context_size: 16384, context_size_auto: true },
    };
    assert.equal(await resolveContextSize(apiConfig()), 200000);
    assert.equal(asked, 1);
    // The list is asked for once per session and model, not on every send
    assert.equal(await resolveContextSize(apiConfig()), 200000);
    assert.equal(asked, 1);
    assert.equal(knownModelContext('claude-code', 'sonnet'), 200000);
  } finally {
    scheduleSettingsSave.cancel();
    delete globalThis.window;
  }
});

test('resolveContextSize: with automatic context off, the size set by hand', async () => {
  state.settings = {
    activeAPI: 'openai',
    apiKeys: { openai: 'sk-1' },
    models: { openai: 'gpt-x' },
    showCostEstimates: false,
    generationParams: { context_size: 8192, context_size_auto: false },
  };
  assert.equal(await resolveContextSize(apiConfig()), 8192);
});
