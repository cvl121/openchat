// Text helpers that work by character, not by UTF-16 unit, for any script.
// The Rust side has the same two functions with the same tests
// (src-tauri/crates/core/src/text.rs): a search or a title cut on one side
// has to agree with the other. Change both together.

/**
 * Truncate to at most `n` Unicode code points. String.slice counts UTF-16
 * code units, so it can cut an astral character (plane-2 Han, emoji) in half
 * and leave a lone surrogate in previews and titles.
 */
export function truncateChars(s, n) {
  const chars = Array.from(s ?? '');
  return chars.length > n ? chars.slice(0, n).join('') : (s ?? '');
}

// Characters that can fold to something else. ASCII is handled by
// toLowerCase alone, and nothing in U+3000–U+9FFF (CJK punctuation, kana,
// Han) or U+AC00–U+D7AF (Hangul syllables) changes: none has a lowercase
// form or a same-length decomposition. Leaving them out keeps a search over
// Chinese, Japanese or Korean chats from calling foldChar once per character.
const FOLDABLE_RE = /[^\x00-\x7f\u3000-\u9fff\uac00-\ud7af]/;
const FOLDABLE_ALL_RE = /[^\x00-\x7f\u3000-\u9fff\uac00-\ud7af]/gu;
const FOLD_CACHE = new Map(); // per-code-point fold results (unique chars are few)

function foldChar(ch) {
  let folded = FOLD_CACHE.get(ch);
  if (folded === undefined) {
    const base = ch.normalize('NFD').replace(/[\u0300-\u036f]/g, '');
    folded = base.length === ch.length ? base : ch;
    if (FOLD_CACHE.size < 20000) FOLD_CACHE.set(ch, folded);
  }
  return folded;
}

/**
 * Case- and diacritic-insensitive fold for search ("jose" matches "José").
 * Length-preserving per character so an index found in the folded string maps
 * straight back onto the original (snippets slice the original by it). Only
 * the combining diacritical marks U+0300–U+036F are stripped (the accents of
 * Latin, Greek and Cyrillic letters): kana voicing marks (ば vs は) are left
 * alone.
 */
export function foldText(s) {
  const lower = String(s ?? '').toLowerCase();
  // Most text needs no folding at all — entire English or CJK chat corpora —
  // and search scans megabytes of it per query
  if (!FOLDABLE_RE.test(lower)) return lower;
  return lower.replace(FOLDABLE_ALL_RE, foldChar);
}
