// Recall, renderer side (src/renderer/js/recall.js): the search text for a
// conversation's newest question, and how a found passage reads in the prompt.

import test from 'node:test';
import assert from 'node:assert/strict';
import { recallQuery, recalledForPrompt, distinctSources, SHORT_QUESTION } from '../src/renderer/js/recall.js';
import { isDocumentFile, DOCUMENT_EXTENSIONS } from '../src/shared/documentTypes.js';

const user = (mes) => ({ is_user: true, mes });
const reply = (mes) => ({ is_user: false, mes });

test('recallQuery: the newest user message, joined with the one before it when it is short', () => {
  const long = 'Which migration tool should we use for the Postgres schema in the new service?';
  assert.ok(long.length >= SHORT_QUESTION);
  assert.equal(recallQuery([user('earlier'), reply('answer'), user(long)]), long);
  // A short follow-up names its subject in the question before it
  assert.equal(recallQuery([user(long), reply('Flyway.'), user('  And for MySQL? ')]), `${long}\nAnd for MySQL?`);
  // A short first question has nothing before it
  assert.equal(recallQuery([user('Flyway?')]), 'Flyway?');
  // Replies, system notes and empty messages are not questions
  assert.equal(recallQuery([reply('hello'), { is_user: true, is_system: true, mes: 'note' }, user('   ')]), '');
  assert.equal(recallQuery([]), '');
  assert.equal(recallQuery([{ is_user: true }, { is_user: true, mes: 42 }]), '');
});

test('recalledForPrompt: a document passage is labelled with its file', () => {
  assert.deepEqual(recalledForPrompt({ kind: 'doc', ref: 'handbook.md', title: 'handbook.md', text: 'Claims go through the portal.' }, 'now.jsonl'), {
    label: 'From the document "handbook.md"',
    text: 'Claims go through the portal.',
  });
});

test('recalledForPrompt: a conversation passage is laid out as the exchange, question first', () => {
  const answer = {
    kind: 'chat',
    ref: 'old.jsonl',
    title: 'Database tooling',
    seq: 1,
    role: 'assistant',
    date: '2026-11-03T10:00:05.000Z',
    text: 'Use Flyway.',
    context: { role: 'user', text: 'Which migration tool?' },
  };
  assert.deepEqual(recalledForPrompt(answer, 'now.jsonl'), {
    label: 'From the earlier conversation "Database tooling" (2026-11-03)',
    text: 'User: Which migration tool?\nAssistant: Use Flyway.',
  });
  // A question that was hit comes with the start of its reply, after it
  const question = { ...answer, seq: 0, role: 'user', text: 'Which migration tool?', context: { role: 'assistant', text: 'Use Flyway.' } };
  assert.equal(recalledForPrompt(question, 'now.jsonl').text, 'User: Which migration tool?\nAssistant: Use Flyway.');
  // Alone, and undated
  assert.deepEqual(recalledForPrompt({ ...answer, context: null, date: '' }, 'now.jsonl'), {
    label: 'From the earlier conversation "Database tooling"',
    text: 'Assistant: Use Flyway.',
  });
  // The compressed part of the conversation on screen is not "another conversation"
  assert.equal(recalledForPrompt(answer, 'old.jsonl').label, 'Earlier in this conversation (2026-11-03)');
});

test('distinctSources: one entry per conversation or document, in order; junk is dropped', () => {
  const sources = [
    { kind: 'doc', ref: 'a.md', title: 'a.md', seq: 0 },
    { kind: 'chat', ref: 'old.jsonl', title: 'Old', seq: 4 },
    { kind: 'doc', ref: 'a.md', title: 'a.md', seq: 3 },
    { kind: 'chat', ref: 'old.jsonl', title: 'Old', seq: 9 },
    null,
    { kind: 'chat' },
  ];
  assert.deepEqual(distinctSources(sources).map((s) => [s.kind, s.ref, s.seq]), [['doc', 'a.md', 0], ['chat', 'old.jsonl', 4]]);
  // A document and a conversation may share a name
  assert.equal(distinctSources([{ kind: 'doc', ref: 'x' }, { kind: 'chat', ref: 'x' }]).length, 2);
  assert.deepEqual(distinctSources(undefined), []);
  assert.deepEqual(distinctSources('nope'), []);
});

test('isDocumentFile: plain-text formats by extension, whatever the case', () => {
  for (const name of ['notes.txt', 'README.MD', 'data.CSV', 'main.py', 'a.b.json']) assert.ok(isDocumentFile(name), name);
  for (const name of ['paper.pdf', 'sheet.xlsx', 'photo.png', 'Makefile', '.md', '', null, 'archive.md.zip']) assert.ok(!isDocumentFile(name), String(name));
  assert.equal(new Set(DOCUMENT_EXTENSIONS).size, DOCUMENT_EXTENSIONS.length);
});
