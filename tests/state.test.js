// src/renderer/js/state.js: what is read straight off the settings. (Saving
// them goes through window.tavern and is covered by the end-to-end tests.)

import test from 'node:test';
import assert from 'node:assert/strict';
import { state, userName, convKey, isAdvanced } from '../src/renderer/js/state.js';

test('userName is the configured name, with a fallback', () => {
  state.settings = { userName: 'Ada' };
  assert.equal(userName(), 'Ada');
  state.settings = { userName: '' };
  assert.equal(userName(), 'User');
});

test('convKey names a conversation by its folder and file, the form the unread flags are saved in', () => {
  assert.equal(convKey('Assistant - 2026-01-01.jsonl'), 'Assistant/Assistant - 2026-01-01.jsonl');
});

test('isAdvanced: only the advanced interface mode, and not before the settings are loaded', () => {
  state.settings = { uiMode: 'advanced' };
  assert.equal(isAdvanced(), true);
  state.settings = { uiMode: 'regular' };
  assert.equal(isAdvanced(), false);
  state.settings = null;
  assert.equal(isAdvanced(), false);
});
