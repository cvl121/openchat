// Tiny i18n runtime shared by the renderer (all UI strings) and the main
// process (menu labels, user-facing error messages). No framework: locale
// dictionaries are flat {key: string} maps with {param} placeholders, English
// is the fallback for any missing key, and an unknown key renders as itself so
// a missed translation is visible instead of fatal.

import { en } from './locales/en.js';
import { es } from './locales/es.js';
import { zhCN } from './locales/zh-CN.js';
import { ja } from './locales/ja.js';

export const LOCALES = { en, es, 'zh-CN': zhCN, ja };

// Native-language names for the settings picker (never translated).
export const LOCALE_LABELS = { en: 'English', es: 'Español', 'zh-CN': '中文（简体）', ja: '日本語' };

let current = 'en';
let dict = en;

/**
 * Map the settings value ('system' | locale code) plus a BCP-47 system tag
 * (navigator.language / app.getLocale()) onto a supported locale.
 */
export function resolveLocale(setting, systemTag = '') {
  if (setting && setting !== 'system' && Object.hasOwn(LOCALES, setting)) return setting;
  const tag = String(systemTag).toLowerCase();
  if (tag.startsWith('es')) return 'es';
  if (tag.startsWith('zh')) return 'zh-CN';
  if (tag.startsWith('ja')) return 'ja';
  return 'en';
}

export function setLocale(code) {
  current = Object.hasOwn(LOCALES, code) ? code : 'en';
  dict = LOCALES[current];
}

export function currentLocale() {
  return current;
}

export function t(key, params) {
  const s = Object.hasOwn(dict, key) ? dict[key] : Object.hasOwn(en, key) ? en[key] : key;
  if (!params) return s;
  // Single pass: values are inserted literally without re-scanning them for
  // other placeholders (or interpreting `$` replacement sequences).
  return s.replace(/\{(\w+)\}/g, (match, k) => (Object.hasOwn(params, k) ? String(params[k]) : match));
}
