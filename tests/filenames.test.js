import test from 'node:test';
import assert from 'node:assert/strict';
import { sanitizeFilename } from '../src/shared/filenames.js';

test('sanitizeFilename: replaces path separators and reserved punctuation', () => {
  assert.equal(sanitizeFilename('a/b\\c:d*e?f"g<h>i|j'), 'a_b_c_d_e_f_g_h_i_j');
  assert.equal(sanitizeFilename('../x'), '.._x');
  assert.equal(sanitizeFilename('  Alice  '), 'Alice');
  assert.equal(sanitizeFilename('José (v2)'), 'José (v2)');
});

test('sanitizeFilename: empty, blank, and directory references become Unnamed', () => {
  for (const bad of ['', '  ', null, undefined, '.', '..', '...', ' . ']) {
    assert.equal(sanitizeFilename(bad), 'Unnamed', JSON.stringify(bad));
  }
});

test('sanitizeFilename: strips trailing dots and spaces (Windows drops them silently)', () => {
  assert.equal(sanitizeFilename('Alice.'), 'Alice');
  assert.equal(sanitizeFilename('Alice...'), 'Alice');
  assert.equal(sanitizeFilename('Alice. . '), 'Alice');
  assert.equal(sanitizeFilename('Dr. Who'), 'Dr. Who'); // interior dots survive
  assert.equal(sanitizeFilename('.hidden'), '.hidden'); // leading dots survive
});

test('sanitizeFilename: prefixes Windows reserved device names', () => {
  for (const name of ['CON', 'con', 'PRN', 'AUX', 'NUL', 'COM1', 'com9', 'LPT1', 'lpt9']) {
    assert.equal(sanitizeFilename(name), `_${name}`);
    assert.equal(sanitizeFilename(`${name}.txt`), `_${name}.txt`); // with an extension
    assert.equal(sanitizeFilename(`${name} .txt`), `_${name} .txt`); // spaces before dot are still reserved on Win32
  }
  // Near-misses are ordinary names
  assert.equal(sanitizeFilename('console'), 'console');
  assert.equal(sanitizeFilename('COM0'), 'COM0');
  assert.equal(sanitizeFilename('COM10'), 'COM10');
  assert.equal(sanitizeFilename('nullable'), 'nullable');
  assert.equal(sanitizeFilename('my con'), 'my con');
});

test('sanitizeFilename: strips ASCII control characters', () => {
  assert.equal(sanitizeFilename('a\x00b\tc\nd\x1fe'), 'a_b_c_d_e');
});

test('sanitizeFilename: is idempotent', () => {
  for (const name of ['CON', 'Alice.', 'a/b', '..', 'com1.png', 'plain']) {
    const once = sanitizeFilename(name);
    assert.equal(sanitizeFilename(once), once, name);
  }
});
