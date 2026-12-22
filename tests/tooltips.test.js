// src/renderer/js/tooltips.js: where a control's hover text is placed. The
// showing and hiding is driven by the pointer and needs a window: it is
// covered by the end-to-end tests (tests/e2e/).

import test from 'node:test';
import assert from 'node:assert/strict';
import { placeTooltip } from '../src/renderer/js/tooltips.js';

const viewport = { width: 1000, height: 600 };
const size = { width: 80, height: 22 };

test('placeTooltip: centred under the element', () => {
  assert.deepEqual(placeTooltip({ left: 400, top: 100, width: 20, height: 20 }, size, viewport), { left: 370, top: 126 });
});

test('placeTooltip: above the element when there is no room below', () => {
  assert.deepEqual(placeTooltip({ left: 400, top: 570, width: 20, height: 20 }, size, viewport), { left: 370, top: 542 });
});

test('placeTooltip: kept inside the window at either side', () => {
  assert.equal(placeTooltip({ left: 2, top: 100, width: 20, height: 20 }, size, viewport).left, 6);
  assert.equal(placeTooltip({ left: 985, top: 100, width: 20, height: 20 }, size, viewport).left, 1000 - 80 - 6);
});

test('placeTooltip: with room neither below nor above, below (never off the top)', () => {
  const tall = { width: 80, height: 400 };
  assert.equal(placeTooltip({ left: 400, top: 300, width: 20, height: 20 }, tall, viewport).top, 326);
});
