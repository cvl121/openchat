// src/renderer/js/runs.js: the four ways to find a reply that is being
// generated, and that they tell a conversation's file from its object.

import test from 'node:test';
import assert from 'node:assert/strict';
import { state } from '../src/renderer/js/state.js';
import { currentChatRun, isCurrentChatGenerating, runFor, runForChat, runOf } from '../src/renderer/js/runs.js';

test('a run is found by request id, by its conversation\'s file, and by the conversation object it writes into', () => {
  const chat = { file: 'a.jsonl', metadata: {}, messages: [] };
  const run = { requestId: 'r1', file: 'a.jsonl', chat, msg: null };
  state.runs.clear();
  state.runs.set(run.requestId, run);
  try {
    assert.equal(runOf('r1'), run);
    assert.equal(runOf('gone'), undefined);
    assert.equal(runFor('a.jsonl'), run);
    assert.equal(runFor('b.jsonl'), null);
    assert.equal(runForChat(chat), run);
    assert.equal(runForChat(null), null);
    // The same conversation loaded again is another object: only the file finds the run
    const reloaded = { ...chat };
    assert.equal(runForChat(reloaded), null);
    assert.equal(runFor(reloaded.file), run);

    state.currentChat = reloaded;
    assert.equal(currentChatRun(), null);
    assert.equal(isCurrentChatGenerating(), false);
    state.currentChat = chat;
    assert.equal(currentChatRun(), run);
    assert.equal(isCurrentChatGenerating(), true);
  } finally {
    state.runs.clear();
    state.currentChat = null;
  }
});
