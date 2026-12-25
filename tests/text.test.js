// src/shared/text.js: cutting text to a number of characters, and the fold a
// search compares with. The Rust side has the same two functions
// (src-tauri/crates/core/src/text.rs) with tests of the same rules: a rule
// that changes here changes there.

import test from 'node:test';
import assert from 'node:assert/strict';
import { foldText, truncateChars } from '../src/shared/text.js';

test('foldText: case and accents fold away, one character for one; kana voicing marks stay', () => {
  assert.equal(foldText('José ÁRBOL'), 'jose arbol');
  assert.equal(foldText('José').length, 'José'.length);
  assert.ok(foldText('así se hace').includes(foldText('ASI')));
  assert.equal(foldText('ばば'), 'ばば'); // no dakuten stripping
  assert.equal(foldText('日本語テスト'), '日本語テスト');
});

test('truncateChars: counts characters, so an astral character is never cut in half', () => {
  const s = '𠀋𠀋𠀋'; // plane-2 Han, 2 UTF-16 units each
  assert.equal(truncateChars(s, 2), '𠀋𠀋');
  assert.equal(truncateChars('abc', 10), 'abc');
  assert.equal(truncateChars('', 5), '');
});

test('foldText: plain ASCII is only lowercased, Cyrillic marks fold, astral characters pass through', () => {
  // ASCII takes the no-fold fast path — must equal plain lowercase
  assert.equal(foldText('Plain ASCII 123!'), 'plain ascii 123!');
  // Cyrillic ё carries a combining diaeresis in NFD — folded like Latin accents
  assert.equal(foldText('Ёлка ПРИВЕТ'), 'елка привет');
  // Dotted capital İ and Greek final sigma ς fold 1-for-1 identically with Rust
  assert.equal(foldText('İstanbul'), 'istanbul');
  assert.equal(foldText('İstanbul').length, 'İstanbul'.length);
  assert.equal(foldText('ΟΔΟΣ'), foldText('οδος'));
  assert.equal(foldText('ΟΔΟΣ'), 'οδοσ');
  // Astral characters (emoji, plane-2 Han) survive untouched, length preserved
  assert.equal(foldText('😀 𠀋 Café'), '😀 𠀋 cafe');
  assert.equal(foldText('😀 𠀋 Café').length, '😀 𠀋 Café'.length);
  assert.equal(foldText(''), '');
});
