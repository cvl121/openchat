// The page's translations: `t('key', params)` looks a string up in the
// current locale's dictionary. No framework: the dictionaries (locales/*.js)
// are flat {key: string} maps with {param} placeholders, English is the
// fallback for any missing key, and an unknown key renders as itself so a
// missed translation is visible instead of fatal.
//
// The Rust side shows text too (menu labels, error messages). It does not
// run this file: its build reads the same dictionaries, and its `t!` in
// src-tauri/crates/core/src/i18n.rs follows the same rules. A change to how a
// string is looked up or filled in is made in both.

import { en } from './locales/en.js';
import { es } from './locales/es.js';
import { zhCN } from './locales/zh-CN.js';
import { ja } from './locales/ja.js';

/** The dictionaries, by locale code. Read by the Rust build as well: keep the name. */
export const LOCALES = { en, es, 'zh-CN': zhCN, ja };

/** Each language's name in that language, for the language picker (never translated). */
export const LOCALE_LABELS = { en: 'English', es: 'Español', 'zh-CN': '中文（简体）', ja: '日本語' };

let current = 'en';
let dict = en;

/**
 * The locale to use: the settings value when it names a supported one, else
 * the best match for the system's language (`systemTag`, a BCP 47 tag such as
 * `navigator.language`), else English.
 */
export function resolveLocale(setting, systemTag = '') {
  if (setting && setting !== 'system' && Object.hasOwn(LOCALES, setting)) return setting;
  const tag = String(systemTag).toLowerCase();
  if (tag.startsWith('es')) return 'es';
  if (tag.startsWith('zh')) return 'zh-CN';
  if (tag.startsWith('ja')) return 'ja';
  return 'en';
}

/** Make `code` the locale `t()` answers in; English for a code that is not supported. */
export function setLocale(code) {
  current = Object.hasOwn(LOCALES, code) ? code : 'en';
  dict = LOCALES[current];
}

/** The code of the locale `t()` answers in. */
export function currentLocale() {
  return current;
}

/**
 * The string for `key` in the current locale, with each `{name}` in it
 * replaced by `params.name`. A placeholder with no parameter stays as
 * written; a key no dictionary has comes back as the key itself.
 */
export function t(key, params) {
  const s = Object.hasOwn(dict, key) ? dict[key] : Object.hasOwn(en, key) ? en[key] : key;
  if (!params) return s;
  // Single pass: values are inserted literally without re-scanning them for
  // other placeholders (or interpreting `$` replacement sequences).
  return s.replace(/\{(\w+)\}/g, (match, k) => (Object.hasOwn(params, k) ? String(params[k]) : match));
}
