// What the document library (src/main/memory.js) takes in: plain-text formats.
// A PDF or an office file needs a parser this app does not have.

export const DOCUMENT_EXTENSIONS = [
  'txt', 'md', 'markdown', 'rst', 'tex', 'csv', 'tsv', 'log', 'json', 'xml', 'yaml', 'yml', 'toml', 'ini',
  'html', 'htm', 'css', 'js', 'mjs', 'cjs', 'jsx', 'ts', 'tsx', 'py', 'rb', 'go', 'rs', 'java', 'kt', 'swift',
  'c', 'h', 'cpp', 'hpp', 'cs', 'php', 'sh', 'sql', 'lua', 'r',
];

const KNOWN = new Set(DOCUMENT_EXTENSIONS);

/** Whether a file of this name can be a library document (by extension, any case). */
export function isDocumentFile(name) {
  const dot = String(name ?? '').lastIndexOf('.');
  return dot > 0 && KNOWN.has(String(name).slice(dot + 1).toLowerCase());
}
