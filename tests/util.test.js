import test from 'node:test';
import assert from 'node:assert/strict';
import { estimateTokens, replaceTemplateVars, debounce } from '../src/renderer/js/util.js';

test('estimateTokens: Latin text at ~4 chars per token', () => {
  assert.equal(estimateTokens(''), 0);
  assert.equal(estimateTokens(null), 0);
  assert.equal(estimateTokens('abcd'), 1);
  assert.equal(estimateTokens('abcdefgh'), 2);
  assert.equal(estimateTokens('abc'), 1); // rounds up
});

test('estimateTokens: CJK counts ~1 token per character', () => {
  assert.equal(estimateTokens('こんにちは'), 5); // 5 kana
  assert.equal(estimateTokens('你好世界'), 4); // 4 hanzi
  assert.equal(estimateTokens('안녕하세요'), 5); // 5 hangul syllables
});

test('estimateTokens: mixed text counts each script at its own rate', () => {
  // 4 hanzi (4) + 8 latin chars incl. spaces (2)
  assert.equal(estimateTokens('你好世界 abcdefg'), 4 + 2);
  // CJK punctuation and full-width forms count as CJK
  assert.equal(estimateTokens('「あ」'), 3);
});

test('replaceTemplateVars swaps char and user', () => {
  assert.equal(replaceTemplateVars('{{char}} meets {{user}}', 'Alice', 'Bob'), 'Alice meets Bob');
});

test('replaceTemplateVars inserts names literally, $ sequences included', () => {
  // As replacement strings these would collapse or splice in matched text
  assert.equal(replaceTemplateVars('{{char}} meets {{user}}', 'A$$AP', 'Ca$$h'), 'A$$AP meets Ca$$h');
  assert.equal(replaceTemplateVars('<BOT> and <USER>', '$&', "$'"), "$& and $'");
  assert.equal(replaceTemplateVars('{{CHAR}} pays $1', '$1', 'x'), '$1 pays $1');
  assert.equal(replaceTemplateVars(null, 'a', 'b'), '');
});

test('debounce: only the last call runs, and flush runs it early exactly once', async () => {
  const calls = [];
  const d = debounce((v) => {
    calls.push(v);
    return v;
  }, 20);
  assert.equal(d.flush(), undefined); // nothing pending
  d('a');
  d('b');
  assert.equal(d.flush(), 'b');
  assert.deepEqual(calls, ['b']);
  assert.equal(d.flush(), undefined); // already ran
  await new Promise((resolve) => setTimeout(resolve, 40));
  assert.deepEqual(calls, ['b']); // the cancelled timer never fires
  d('c');
  await new Promise((resolve) => setTimeout(resolve, 40));
  assert.deepEqual(calls, ['b', 'c']);
});
