// src/renderer/js/util.js, the part that needs no DOM: debounce, with the
// flush that the settings save relies on.

import test from 'node:test';
import assert from 'node:assert/strict';
import { debounce } from '../src/renderer/js/util.js';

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
