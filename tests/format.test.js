// src/renderer/js/format.js: how prices, a model's details, a conversation's
// title and a run of messages read as text, and Markdown flattened for a
// one-line preview. Dates and times are formatted by the system's Intl, so
// only what does not depend on it is checked for them.

import test from 'node:test';
import assert from 'node:assert/strict';
import {
  conversationTitle,
  formatTime,
  formatUSD,
  messagesAsText,
  modelDetails,
  relativeDate,
} from '../src/renderer/js/format.js';

test('a title taken from the last message is one line of plain text: Markdown stripped, code blocks named, links by their label', () => {
  const fromPreview = (preview) => conversationTitle({ metadata: {}, preview });
  assert.equal(fromPreview('# Title\n\nSome **bold** and _italic_ text.'), 'Title Some bold and italic text.');
  assert.equal(fromPreview('See [the docs](https://example.com) and `npm test`'), 'See the docs and npm test');
  assert.equal(fromPreview('Run:\n```sh\nnpm ci\n```\nthen wait'), 'Run: [code] then wait');
  assert.equal(fromPreview('![a chart](https://example.com/c.png)'), 'a chart');
});

test('formatUSD: cents from ten cents up, two significant digits below, never scientific notation', () => {
  assert.equal(formatUSD(1.239), '$1.24');
  assert.equal(formatUSD(0.1), '$0.10');
  assert.equal(formatUSD(0.0031), '$0.0031');
  assert.equal(formatUSD(0.000075), '$0.000075');
  assert.equal(formatUSD(7.5e-7), '$0.00000075');
  assert.equal(formatUSD(0), '$0.00');
  assert.equal(formatUSD(-1), '$0.00');
  assert.equal(formatUSD(NaN), '$0.00');
});

test('a model\'s price reads per million tokens, or "free"; a price that is not known is left out', () => {
  const price = (pricing) => modelDetails({ id: 'm', pricing });
  assert.equal(price({ inPerM: 1.25, outPerM: 5 }), '$1.25 in · $5.00 out /M');
  assert.equal(price({ inPerM: 0.15, outPerM: 0.6 }), '$0.15 in · $0.60 out /M');
  assert.equal(price({ inPerM: 0, outPerM: 0 }), 'free');
  assert.equal(price(null), '');
  assert.equal(price(undefined), '');
});

test('modelDetails: the name when it differs from the id, the context size, the price', () => {
  const model = { id: 'vendor/model-x', name: 'Model X', context: 200000, pricing: { inPerM: 3, outPerM: 15 } };
  assert.equal(modelDetails(model), `Model X · ${(200000).toLocaleString()} ctx · $3.00 in · $15.00 out /M`);
  assert.equal(modelDetails({ id: 'model-x', name: 'model-x', context: 8192 }), `${(8192).toLocaleString()} ctx`);
  // A list that reports nothing but ids (an agent's)
  assert.equal(modelDetails({ id: 'sonnet' }), '');
});

test('conversationTitle: the title, else the start of the last message, else "New conversation"', () => {
  assert.equal(conversationTitle({ metadata: { title: 'Trip plan' }, preview: 'Sure!' }), 'Trip plan');
  assert.equal(conversationTitle({ metadata: {}, preview: '**Sure**, here is the plan' }), 'Sure, here is the plan');
  // Forty characters of the preview
  assert.equal(conversationTitle({ metadata: {}, preview: 'x'.repeat(60) }), 'x'.repeat(40));
  assert.equal(conversationTitle({ metadata: {}, preview: '' }), 'New conversation');
  assert.equal(conversationTitle({}), 'New conversation');
});

test('messagesAsText: "name: text", a blank line between two messages', () => {
  const messages = [
    { name: 'Ada', is_user: true, mes: 'Hello' },
    { name: 'Assistant', is_user: false, mes: 'Hi.\nHow can I help?' },
  ];
  assert.equal(messagesAsText(messages), 'Ada: Hello\n\nAssistant: Hi.\nHow can I help?');
  assert.equal(messagesAsText([]), '');
});

test('relativeDate and formatTime: nothing for a value that is no date, "now" within the minute', () => {
  assert.equal(relativeDate('not a date'), '');
  assert.equal(formatTime('not a date'), '');
  assert.equal(relativeDate(null), '');
  assert.equal(formatTime(null), '');
  assert.equal(relativeDate(''), '');
  assert.equal(formatTime(''), '');
  assert.equal(relativeDate(new Date().toISOString()), 'now');
  assert.equal(relativeDate(Date.now() - 20_000), 'now');
  assert.notEqual(formatTime('2026-08-11T08:30:00.000Z'), '');
});
