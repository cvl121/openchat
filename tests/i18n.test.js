// i18n runtime + locale-file integrity: key parity across locales, placeholder
// preservation, interpolation, fallback, and locale resolution.

import test from 'node:test';
import assert from 'node:assert/strict';
import { t, setLocale, currentLocale, resolveLocale, LOCALES, LOCALE_LABELS } from '../src/shared/i18n.js';
import { en } from '../src/shared/locales/en.js';
import fs from 'node:fs';
import path from 'node:path';
import url from 'node:url';
import { foldText, truncateChars } from '../src/shared/text.js';

// The default locale can leak across test files (node --test shares the
// process per file, but be safe within this one).
test.afterEach(() => setLocale('en'));

test('every locale has exactly the keys of en', () => {
  const enKeys = Object.keys(en);
  for (const [code, dict] of Object.entries(LOCALES)) {
    const keys = Object.keys(dict);
    assert.deepEqual(keys.sort(), [...enKeys].sort(), `key set mismatch in ${code}`);
  }
});

// Keys built at runtime never appear whole in the source: template-literal
// prefixes, and the `_one` singular of a key that is itself referenced.
const DYNAMIC_KEY_PREFIXES = ['onboarding.blurb.', 'settings.size.'];

const ROOT = path.join(path.dirname(url.fileURLToPath(import.meta.url)), '..');

function filesText(dir, pattern, skip) {
  let text = '';
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      if (!skip.test(entry.name)) text += filesText(full, pattern, skip);
    } else if (pattern.test(entry.name)) {
      text += fs.readFileSync(full, 'utf8') + '\n';
    }
  }
  return text;
}

/** Everything that can name a key: the page's modules and the Rust side (whose t!() reads the same dictionaries). */
function sourceText() {
  return (
    filesText(path.join(ROOT, 'src'), /\.js$/, /^locales$/) +
    filesText(path.join(ROOT, 'src-tauri'), /\.rs$/, /^(target.*|gen|icons)$/)
  );
}

test('every key is referenced by the source (no dead translations)', () => {
  const src = sourceText();
  const quoted = (key) => ["'", '"', '`'].some((q) => src.includes(q + key + q));
  const dead = Object.keys(en).filter((key) => {
    if (quoted(key)) return false;
    if (DYNAMIC_KEY_PREFIXES.some((prefix) => key.startsWith(prefix))) return false;
    if (key.endsWith('_one') && quoted(key.slice(0, -'_one'.length))) return false;
    return true;
  });
  assert.deepEqual(dead, [], 'locale keys no code refers to: delete them from every locale');
});

test('every literal key passed to t() exists (no untranslated key shows in the UI)', () => {
  const src = sourceText();
  // t('key') on the page; t("key"), t!("key", …) and t_with("key", …) in Rust
  const used = new Set([...src.matchAll(/\bt(?:!|_with)?\(\s*['"`]([A-Za-z]+\.[A-Za-z0-9_.]+)['"`]/g)].map((m) => m[1]));
  assert.ok(used.size > 50, 'the scan found the t() calls');
  assert.deepEqual([...used].filter((key) => !(key in en)), []);
});

test('placeholders in en appear in every translation', () => {
  for (const [key, value] of Object.entries(en)) {
    const params = value.match(/\{[a-zA-Z]+\}/g) ?? [];
    for (const [code, dict] of Object.entries(LOCALES)) {
      for (const p of params) {
        assert.ok(dict[key].includes(p), `${code}:${key} is missing placeholder ${p}`);
      }
    }
  }
});

test('t(): interpolation, fallback to en, unknown key renders as itself', () => {
  setLocale('en');
  assert.equal(t('chat.switchedTo', { model: 'gpt-4o' }), 'Switched to gpt-4o');
  assert.equal(t('no.such.key'), 'no.such.key');
  setLocale('es');
  assert.equal(currentLocale(), 'es');
  assert.notEqual(t('common.cancel'), 'Cancel'); // actually translated
  setLocale('nope');
  assert.equal(currentLocale(), 'en'); // unknown locale falls back
});

test('t(): parameter values are inserted literally, $ sequences included', () => {
  setLocale('en');
  // String.replace would read these as "$", the matched text and the text
  // after the match
  assert.equal(t('chat.switchedTo', { model: 'Ca$$h' }), 'Switched to Ca$$h');
  assert.equal(t('chat.switchedTo', { model: 'A$&B' }), 'Switched to A$&B');
  assert.equal(t('common.exportFailed', { msg: "cost $' and $` here" }), "Export failed: cost $' and $` here");
  assert.equal(t('chat.switchedTo', { model: '$1.25' }), 'Switched to $1.25');
  // Single-pass substitution: a value containing another placeholder is kept verbatim
  assert.equal(
    t('errors.providerError', { label: '{body}', status: 500, body: 'real-body' }),
    '{body} error (500): real-body'
  );
  // Inherited Object.prototype names never resolve as translations or locales
  assert.equal(t('toString'), 'toString');
  assert.equal(t('constructor'), 'constructor');
  assert.equal(resolveLocale('constructor', 'en-US'), 'en');
  setLocale('toString');
  assert.equal(currentLocale(), 'en');
});

test('resolveLocale: explicit setting wins, system tag maps, default en', () => {
  assert.equal(resolveLocale('ja', 'en-US'), 'ja');
  assert.equal(resolveLocale('system', 'es-MX'), 'es');
  assert.equal(resolveLocale('system', 'zh-Hant-TW'), 'zh-CN');
  assert.equal(resolveLocale('system', 'ja-JP'), 'ja');
  assert.equal(resolveLocale('system', 'de-DE'), 'en');
  assert.equal(resolveLocale(undefined, ''), 'en');
  assert.equal(resolveLocale('xx', 'ja'), 'ja'); // unsupported setting → system
});

test('every supported locale has a native label', () => {
  for (const code of Object.keys(LOCALES)) {
    assert.ok(LOCALE_LABELS[code], `missing label for ${code}`);
  }
});

test('foldText: accent/case folding is length-preserving; kana untouched', () => {
  assert.equal(foldText('José ÁRBOL'), 'jose arbol');
  assert.equal(foldText('José').length, 'José'.length);
  assert.ok(foldText('así se hace').includes(foldText('ASI')));
  assert.equal(foldText('ばば'), 'ばば'); // no dakuten stripping
  assert.equal(foldText('日本語テスト'), '日本語テスト');
});

test('truncateChars: never splits surrogate pairs', () => {
  const s = '𠀋𠀋𠀋'; // plane-2 Han, 2 UTF-16 units each
  assert.equal(truncateChars(s, 2), '𠀋𠀋');
  assert.equal(truncateChars('abc', 10), 'abc');
  assert.equal(truncateChars('', 5), '');
});

test('foldText: ASCII fast path, Cyrillic marks, and astral chars', () => {
  // ASCII takes the no-fold fast path — must equal plain lowercase
  assert.equal(foldText('Plain ASCII 123!'), 'plain ascii 123!');
  // Cyrillic ё carries a combining diaeresis in NFD — folded like Latin accents
  assert.equal(foldText('Ёлка ПРИВЕТ'), 'елка привет');
  // Astral characters (emoji, plane-2 Han) survive untouched, length preserved
  assert.equal(foldText('😀 𠀋 Café'), '😀 𠀋 cafe');
  assert.equal(foldText('😀 𠀋 Café').length, '😀 𠀋 Café'.length);
  assert.equal(foldText(''), '');
});
