// src/renderer/js/undo.js: a snapshot holds the messages and the summary that
// went with them, and undo puts both back, the messages in place (the same
// objects, which the view's caches are keyed by).

import test from 'node:test';
import assert from 'node:assert/strict';
import { state } from '../src/renderer/js/state.js';
import { pushUndo, popUndo } from '../src/renderer/js/undo.js';

function reset() {
  state.settings = {};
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
