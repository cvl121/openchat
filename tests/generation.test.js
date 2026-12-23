// src/renderer/js/views/chat/generation.js: what a reply cost (`replyCost`).
// The rest of the module sends requests and saves conversations through the
// Rust side and is covered by the end-to-end tests (tests/e2e/chat.e2e.js,
// tests/e2e/recovery.e2e.js).

import test from 'node:test';
import assert from 'node:assert/strict';
import { replyCost } from '../src/renderer/js/views/chat/generation.js';

const pricing = { inPerM: 3, outPerM: 15 }; // USD per million tokens
// 1,000 prompt tokens, of which 600 were read from the provider's cache and 100 written to it
const usage = { inTokens: 1000, outTokens: 200, cachedTokens: 600, cacheWriteTokens: 100 };
const cost = (args) => replyCost({ model: 'm', usage: {}, promptTokens: 900, newText: 'some text', pricing, ...args });

test('replyCost: cached tokens are charged at the provider\'s own cache rate', () => {
  const counted = { model: 'm', inTokens: 1000, outTokens: 200, cachedTokens: 600, cacheWriteTokens: 100 };
  // Anthropic: a cache read at 0.1 of the input price, a cache write at 1.25
  assert.deepEqual(cost({ provider: 'claude', usage }), { ...counted, usd: 0.004455 });
  // OpenAI: cached input at half price
  assert.deepEqual(cost({ provider: 'openai', usage }), { ...counted, usd: 0.0051 });
  // Gemini: cached input at a quarter
  assert.deepEqual(cost({ provider: 'gemini', usage }), { ...counted, usd: 0.00465 });
  // Any other provider, a command-line agent included: no discount assumed
  assert.deepEqual(cost({ provider: 'openrouter', usage }), { ...counted, usd: 0.006 });
  assert.deepEqual(cost({ provider: 'nanogpt', usage }), { ...counted, usd: 0.006 });
  assert.deepEqual(cost({ provider: 'claude-code', usage }), { ...counted, usd: 0.006 });
});

test('replyCost: the provider\'s own charge is taken as it is, and marked exact', () => {
  assert.deepEqual(cost({ provider: 'openrouter', usage: { inTokens: 10, outTokens: 2, costUSD: 0.5 } }), {
    model: 'm',
    inTokens: 10,
    outTokens: 2,
    usd: 0.5,
    exact: true,
  });
  // A charge of nothing is still a charge the provider reported, price list or none
  assert.deepEqual(cost({ provider: 'openrouter', usage: { inTokens: 10, outTokens: 2, costUSD: 0 }, pricing: null }), {
    model: 'm',
    inTokens: 10,
    outTokens: 2,
    usd: 0,
    exact: true,
  });
});

test('replyCost: without the provider\'s counts, the estimates; without a price, no amount', () => {
  // The prompt as it was estimated, the reply by the length of its text (12 characters: 3 tokens)
  assert.deepEqual(cost({ provider: 'openai', newText: 'twelve chars' }), { model: 'm', inTokens: 900, outTokens: 3, usd: 0.002745 });
  assert.deepEqual(cost({ provider: 'openai', promptTokens: undefined, newText: '' }), { model: 'm', inTokens: 0, outTokens: 0, usd: 0 });
  // The counts are recorded even when nothing is known about the model's price
  assert.deepEqual(cost({ provider: 'openai', usage: { inTokens: 1000, outTokens: 200 }, pricing: null }), {
    model: 'm',
    inTokens: 1000,
    outTokens: 200,
  });
});

test('replyCost: more cached tokens than prompt tokens never makes the fresh part negative', () => {
  // 600 cached of a prompt reported as 100: nothing fresh, the cached part at the cache rate
  assert.deepEqual(cost({ provider: 'claude', usage: { inTokens: 100, outTokens: 0, cachedTokens: 600 } }), {
    model: 'm',
    inTokens: 100,
    outTokens: 0,
    cachedTokens: 600,
    usd: 0.00018,
  });
  assert.deepEqual(
    cost({ provider: 'gemini', usage: { inTokens: 1234, outTokens: 567, cachedTokens: 1000 }, pricing: { inPerM: 1.25, outPerM: 10 } }),
    { model: 'm', inTokens: 1234, outTokens: 567, cachedTokens: 1000, usd: 0.006275 }
  );
});
