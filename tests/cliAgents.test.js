// The command-line agent table and what the page does with it. Everything
// else about the agents (the prompt, the options, the streams, starting the
// programs) is Rust: src-tauri/crates/agents, with its own tests.

import test from 'node:test';
import assert from 'node:assert/strict';
import { CLI_AGENTS, cliAgentIds, isCliAgent, attachmentForAgent } from '../src/shared/cliAgents.js';
import { PROVIDERS } from '../src/shared/providers.js';

test('the table: two programs, none of them a provider reached over an API', () => {
  assert.deepEqual(cliAgentIds(), ['claude-code', 'codex-cli']);
  for (const id of cliAgentIds()) {
    assert.ok(isCliAgent(id));
    assert.ok(!(id in PROVIDERS), id);
    const agent = CLI_AGENTS[id];
    assert.equal(agent.requiresKey, false);
    // The name on PATH is a bare program name: never a path, never an option
    assert.match(agent.command, /^[a-z]+$/);
    assert.ok(Array.isArray(agent.models));
    assert.ok(agent.context > 0);
    assert.match(agent.homeURL, /^https:\/\//);
  }
});

test('isCliAgent: only the ids of the table', () => {
  for (const id of ['openai', 'claude', '', 'constructor', 'toString', null, undefined, 3, {}]) {
    assert.equal(isCliAgent(id), false, String(id));
  }
});

test('attachmentForAgent: a file the program may read is named by where it is, one it may not by what it was called', () => {
  const picture = { file: 'a1b2-photo.png', name: 'photo.png', kind: 'image', mime: 'image/png' };
  assert.deepEqual(attachmentForAgent(picture, true), { kind: 'file', name: 'uploads/a1b2-photo.png' });
  assert.deepEqual(attachmentForAgent(picture, false), { kind: 'file', name: 'photo.png (not readable from here)' });
});
