// Shared data-URL and image-MIME helpers used by the main-process modules
// (uploads, LLM request builders, zip image extraction).

/** Extension → MIME for the image formats the app stores and sends. */
export const IMAGE_MIME = {
  png: 'image/png',
  jpg: 'image/jpeg',
  jpeg: 'image/jpeg',
  webp: 'image/webp',
  gif: 'image/gif',
};

/** Split a base64 data: URL into { mime, data }, or null when it isn't one. */
export function parseDataURL(dataURL) {
  const match = /^data:([^;,]+);base64,(.+)$/s.exec(dataURL ?? '');
  return match ? { mime: match[1], data: match[2] } : null;
}
