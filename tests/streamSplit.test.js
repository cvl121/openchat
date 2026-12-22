// src/renderer/js/streamSplit.js: where a reply that is still streaming can be
// cut so that the part before the cut is never rendered again. The rule that
// matters is checked against markdown.js itself: rendering the two sides of a
// cut gives the same HTML as rendering the whole text.

import test from 'node:test';
import assert from 'node:assert/strict';
import { stableBoundary } from '../src/renderer/js/streamSplit.js';
import { renderMarkdown } from '../src/renderer/js/markdown.js';

const SAMPLE = [
  '# Title',
  '',
  'A paragraph with **bold** text',
  'that runs over two lines.',
  '',
  '- one',
  '- two',
  '  - nested',
  '',
  '1. first',
  '2. second',
  '',
  '> quoted',
  '> twice',
  '',
  '| a | b |',
  '|---|---|',
  '| 1 | 2 |',
  '',
  '```js',
  'const a = 1;',
  '',
  'const b = 2;',
  '```',
  '',
  'After the code.\r',
  '\r',
  'Windows line endings above.',
  '',
  '```',
  'an unclosed fence',
  '',
  'still code',
].join('\n');

const joined = (...parts) => parts.filter(Boolean).join('\n');

test('no cut before the first blank line', () => {
  assert.equal(stableBoundary(''), 0);
  assert.equal(stableBoundary('one line, still growing'), 0);
  assert.equal(stableBoundary('a full line\nand more'), 0);
});

test('cuts after a blank line, never inside a code fence', () => {
  assert.equal(stableBoundary('para\n\nnext'), 6);
  assert.equal(stableBoundary('para\n\n'), 6);
  const fenced = '```\ncode\n\nmore code';
  assert.equal(stableBoundary(fenced), 0);
  const closed = '```\ncode\n\nmore\n```\n\ntail';
  assert.equal(stableBoundary(closed), closed.indexOf('tail'));
});

test('rendering the two sides of the cut equals rendering the whole, at every length of a growing reply', () => {
  for (let length = 0; length <= SAMPLE.length; length++) {
    const text = SAMPLE.slice(0, length);
    const cut = stableBoundary(text);
    assert.equal(
      joined(renderMarkdown(text.slice(0, cut)), renderMarkdown(text.slice(cut))),
      renderMarkdown(text),
      `length ${length}, cut ${cut}`
    );
  }
});

test('resuming from an earlier cut finds the same cut as starting over', () => {
  let cut = 0;
  for (let length = 0; length <= SAMPLE.length; length += 7) {
    const text = SAMPLE.slice(0, length);
    cut = stableBoundary(text, cut);
    assert.equal(cut, stableBoundary(text), `length ${length}`);
  }
});
