// Shared by storage.js (writing files) and the renderer (matching character
// names against chat directory names) — both sides must sanitize identically.

// Device names Windows refuses as file names, with or without an extension
// ("CON", "con.txt", "CON .txt", "Lpt1.png" are all rejected).
const WINDOWS_RESERVED_RE = /^(con|prn|aux|nul|com[1-9]|lpt[1-9])(\s*(\.|$))/i;

/** Make a name safe to use as a file or directory name. */
export function sanitizeFilename(name) {
  const cleaned = String(name ?? '')
    .replace(/[\x00-\x1f/\\:*?"<>|]/g, '_')
    .trim()
    // Windows silently drops trailing dots and spaces when creating a file,
    // so "Alice." would land on disk as "Alice" and never match its own name.
    // This also folds "." and ".." — directory references, never a usable
    // name — down to the empty string.
    .replace(/[. ]+$/, '');
  if (!cleaned) return 'Unnamed';
  if (WINDOWS_RESERVED_RE.test(cleaned)) return `_${cleaned}`;
  return cleaned;
}
