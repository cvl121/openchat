import test from 'node:test';
import assert from 'node:assert/strict';
import {
  state,
  pushUndo,
  popUndo,
  userName,
  chatSystemPrompt,
  imageGenAvailable,
  knownModelContext,
  rememberModelContext,
  apiConfig,
  ASSISTANT_CHARACTER,
  DEFAULT_CHAT_SYSTEM_PROMPT,
} from '../src/renderer/js/state.js';
import { resolveContextSize } from '../src/renderer/js/views/chat/prompt.js';

function reset(settings = {}) {
  state.settings = { userName: 'Fallback', ...settings };
  state.currentChat = null;
  state.undoStack = [];
}

test('undo restores the compression summary that matched the restored messages', () => {
  reset();
  const messages = Array.from({ length: 6 }, (_, i) => ({ name: 'x', is_user: i % 2 === 0, mes: `m${i}` }));
  state.currentChat = { file: 'c.jsonl', metadata: { summary: { text: 'S', upToIndex: 4 } }, messages };
  const [first, second] = messages;

  // A rewind into the summarized region: messages cut, summary dropped
  pushUndo();
  messages.splice(2);
  delete state.currentChat.metadata.summary;
  // Then a single delete with no summary left
  pushUndo();
  state.currentChat.messages.splice(0, 1);

  assert.equal(popUndo(), true);
  assert.equal(state.currentChat.messages.length, 2);
  assert.equal(state.currentChat.metadata.summary, undefined); // that snapshot had none

  assert.equal(popUndo(), true);
  assert.deepEqual(state.currentChat.messages.map((m) => m.mes), ['m0', 'm1', 'm2', 'm3', 'm4', 'm5']);
  assert.deepEqual(state.currentChat.metadata.summary, { text: 'S', upToIndex: 4 });
  // Restored in place: message identity survives (render caches key on it)
  assert.equal(state.currentChat.messages[0], first);
  assert.equal(state.currentChat.messages[1], second);
  assert.equal(popUndo(), false);
});

test('undo puts back a summary boundary that a delete shifted', () => {
  reset();
  const messages = Array.from({ length: 5 }, (_, i) => ({ name: 'x', is_user: false, mes: `m${i}` }));
  state.currentChat = { file: 'c.jsonl', metadata: { summary: { text: 'S', upToIndex: 3 } }, messages };
  pushUndo();
  messages.splice(1, 1);
  state.currentChat.metadata.summary = { text: 'S', upToIndex: 2 };
  // The snapshot is a copy, not a reference to the live summary object
  state.currentChat.metadata.summary.text = 'edited later';
  popUndo();
  assert.deepEqual(state.currentChat.metadata.summary, { text: 'S', upToIndex: 3 });
  assert.equal(state.currentChat.messages.length, 5);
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

test('userName is the configured name, with a fallback', () => {
  reset({ userName: 'Ada' });
  assert.equal(userName(), 'Ada');
  reset({ userName: '' });
  assert.equal(userName(), 'User');
});

test('the assistant: one built-in character, named after its chat folder', () => {
  assert.equal(ASSISTANT_CHARACTER.card.data.name, 'Assistant');
  assert.equal(ASSISTANT_CHARACTER.card.data.first_mes, ''); // no greeting: a new conversation starts empty
  reset({ chatSystemPrompt: '   ' });
  assert.equal(chatSystemPrompt(), DEFAULT_CHAT_SYSTEM_PROMPT);
  reset({ chatSystemPrompt: 'Be brief.' });
  assert.equal(chatSystemPrompt(), 'Be brief.');
});

test('a model list without sizes never replaces a context size that is known', async () => {
  const save = { settings: { save: async () => {} }, llm: { models: async () => [{ id: 'sonnet' }] } };
  globalThis.window = { tavern: save };
  try {
    reset({
      activeAPI: 'claude-code',
      cliAgents: { enabled: true, dataAccess: false },
      apiKeys: {},
      models: { 'claude-code': 'sonnet' },
      showCostEstimates: true, // makes the first send ask for the list
      generationParams: { context_size: 16384, context_size_auto: true },
    });
    assert.equal(await resolveContextSize(apiConfig()), 200000);
    assert.equal(await resolveContextSize(apiConfig()), 200000);
    // A zero saved by a version that did replace it does not count either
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
    await new Promise((resolve) => setTimeout(resolve, 600)); // the debounced settings save
    delete globalThis.window;
  }
});
