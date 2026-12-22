// src/renderer/js/prompts.js: the system prompt a conversation is sent with.

import test from 'node:test';
import assert from 'node:assert/strict';
import { state } from '../src/renderer/js/state.js';
import { chatSystemPrompt, DEFAULT_CHAT_SYSTEM_PROMPT } from '../src/renderer/js/prompts.js';

test('chatSystemPrompt is the configured prompt, or the default when the setting is blank', () => {
  state.settings = { chatSystemPrompt: '   ' };
  assert.equal(chatSystemPrompt(), DEFAULT_CHAT_SYSTEM_PROMPT);
  state.settings = { chatSystemPrompt: 'Be brief.' };
  assert.equal(chatSystemPrompt(), 'Be brief.');
});
