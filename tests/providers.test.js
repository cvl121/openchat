// src/shared/providers.js, the provider table: that every entry has what the
// page and the Rust side read from it, which providers the chat and the image
// button may use, and that the NovelAI option tables are consistent with
// their defaults.

import test from 'node:test';
import assert from 'node:assert/strict';
import {
  PROVIDERS,
  LOCAL_SERVER_PRESETS,
  chatProviderIds,
  imageProviderIds,
  NOVELAI_SIZES,
  NOVELAI_SAMPLERS,
  NOVELAI_STEPS,
  NOVELAI_SCALE,
  NOVELAI_DEFAULTS,
} from '../src/shared/providers.js';

const ids = Object.keys(PROVIDERS);

test('registry is non-empty and ids are simple slugs', () => {
  assert.ok(ids.length > 0);
  for (const id of ids) assert.match(id, /^[a-z0-9]+$/, id);
});

test('every provider has a label, a valid baseURL, and a defaultModel', () => {
  for (const id of ids) {
    const p = PROVIDERS[id];
    assert.ok(typeof p.label === 'string' && p.label.trim(), `${id}: label`);
    if (p.requiresKey) {
      assert.match(p.baseURL, /^https:\/\/[^/]+/, `${id}: baseURL`);
      assert.ok(typeof p.defaultModel === 'string' && p.defaultModel.trim(), `${id}: defaultModel`);
    } else {
      assert.equal(id, 'local');
      assert.match(p.baseURL, /^http:\/\/localhost:\d+\//, `${id}: baseURL`);
      assert.equal(typeof p.defaultModel, 'string', `${id}: defaultModel`);
    }
    assert.ok(!p.baseURL.endsWith('/'), `${id}: baseURL must not end in a slash (the Rust side appends paths)`);
  }
});

test('local server presets have unique ids, labels, and slash-free loopback URLs', () => {
  assert.ok(LOCAL_SERVER_PRESETS.length >= 4);
  const seen = new Set();
  for (const preset of LOCAL_SERVER_PRESETS) {
    assert.match(preset.id, /^[a-z0-9]+$/, preset.id);
    assert.ok(!seen.has(preset.id), `duplicate preset id: ${preset.id}`);
    seen.add(preset.id);
    assert.ok(typeof preset.label === 'string' && preset.label.trim(), `${preset.id}: label`);
    assert.match(preset.baseURL, /^http:\/\/localhost:\d+\/v1$/, `${preset.id}: baseURL`);
  }
});

test('providers that require a key link to where to get one', () => {
  for (const id of ids) {
    const p = PROVIDERS[id];
    if (!p.requiresKey) continue;
    assert.match(p.keyURL ?? '', /^https:\/\//, `${id}: keyURL`);
  }
});

test('imageOnly implies imageGen, and the id helpers partition accordingly', () => {
  for (const id of ids) {
    const p = PROVIDERS[id];
    if (p.imageOnly) assert.equal(p.imageGen, true, `${id}: imageOnly without imageGen`);
  }
  const chat = chatProviderIds();
  const image = imageProviderIds();
  assert.ok(chat.length > 0);
  assert.equal(chat[0], 'local', 'local/self-hosted comes first in chat provider pickers');
  assert.equal(chat[1], 'openrouter', 'OpenRouter leads the cloud API providers');
  assert.ok(image.length > 0);
  for (const id of chat) assert.ok(!PROVIDERS[id].imageOnly, `${id} is image-only but listed for chat`);
  for (const id of image) assert.equal(PROVIDERS[id].imageGen, true, `${id} listed for images without imageGen`);
  for (const id of ids) {
    assert.ok(chat.includes(id) || image.includes(id), `${id} is reachable from neither picker`);
  }
});

test('NovelAI defaults reference real sizes and samplers and sit within range', () => {
  assert.ok(NOVELAI_DEFAULTS.size in NOVELAI_SIZES, NOVELAI_DEFAULTS.size);
  assert.ok(NOVELAI_DEFAULTS.sampler in NOVELAI_SAMPLERS, NOVELAI_DEFAULTS.sampler);
  assert.ok(NOVELAI_DEFAULTS.steps >= NOVELAI_STEPS.min && NOVELAI_DEFAULTS.steps <= NOVELAI_STEPS.max);
  assert.ok(NOVELAI_DEFAULTS.scale >= NOVELAI_SCALE.min && NOVELAI_DEFAULTS.scale <= NOVELAI_SCALE.max);
  assert.equal(typeof NOVELAI_DEFAULTS.ucPreset, 'boolean');
  assert.equal(typeof NOVELAI_DEFAULTS.negativePrompt, 'string');
});

test('NovelAI sizes are multiples of 64 (API requirement)', () => {
  for (const [id, { width, height }] of Object.entries(NOVELAI_SIZES)) {
    assert.equal(width % 64, 0, `${id} width`);
    assert.equal(height % 64, 0, `${id} height`);
  }
});
