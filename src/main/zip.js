// Minimal read-only ZIP parser for provider responses that come back as an
// archive (NovelAI wraps generated images in one). Walks the central
// directory — the only place sizes are reliable when entries were written
// with data descriptors — and inflates each entry with node's zlib.
// No dependency: the app has none at runtime and a full zip library would
// be overkill for "one or two PNGs in a stored/deflated archive".

import path from 'node:path';
import zlib from 'node:zlib';
import { IMAGE_MIME } from '../shared/dataurl.js';

const SIG_EOCD = 0x06054b50;
const SIG_CENTRAL = 0x02014b50;
const SIG_LOCAL = 0x04034b50;
const METHOD_STORED = 0;
const METHOD_DEFLATE = 8;

// A few kilobytes of deflate can expand to gigabytes. Generated images are a
// few MB each, so anything past these bounds is a broken or hostile archive.
export const MAX_ZIP_ENTRY_BYTES = 128 * 1024 * 1024;
export const MAX_ZIP_TOTAL_BYTES = 512 * 1024 * 1024;

/**
 * Entries of a zip archive as [{ name, data: Buffer }]. Directories are
 * skipped. Throws on a malformed archive, an unsupported compression method,
 * or an entry (or the archive as a whole) that inflates past the size bounds.
 */
export function zipEntries(input, { maxEntryBytes = MAX_ZIP_ENTRY_BYTES, maxTotalBytes = MAX_ZIP_TOTAL_BYTES } = {}) {
  const buf = Buffer.isBuffer(input) ? input : Buffer.from(input);
  // End-of-central-directory record: fixed 22 bytes plus an optional comment
  // of up to 65535 bytes, so scan backwards from the end.
  const minEOCD = buf.length - 22;
  let eocd = -1;
  for (let i = minEOCD; i >= Math.max(0, minEOCD - 65535); i--) {
    if (buf.readUInt32LE(i) === SIG_EOCD && buf.readUInt16LE(i + 20) === buf.length - (i + 22)) {
      eocd = i;
      break;
    }
  }
  if (eocd < 0) throw new Error('not a zip archive');
  const count = buf.readUInt16LE(eocd + 10);
  let offset = buf.readUInt32LE(eocd + 16);
  const entries = [];
  let total = 0;
  for (let n = 0; n < count; n++) {
    if (offset + 46 > buf.length || buf.readUInt32LE(offset) !== SIG_CENTRAL) {
      throw new Error('corrupt zip central directory');
    }
    const method = buf.readUInt16LE(offset + 10);
    const compressedSize = buf.readUInt32LE(offset + 20);
    const nameLen = buf.readUInt16LE(offset + 28);
    const extraLen = buf.readUInt16LE(offset + 30);
    const commentLen = buf.readUInt16LE(offset + 32);
    const localOffset = buf.readUInt32LE(offset + 42);
    if (offset + 46 + nameLen + extraLen + commentLen > buf.length) {
      throw new Error('corrupt zip central directory');
    }
    const name = buf.toString('utf8', offset + 46, offset + 46 + nameLen);
    offset += 46 + nameLen + extraLen + commentLen;
    if (name.endsWith('/')) continue;
    if (localOffset + 30 > buf.length || buf.readUInt32LE(localOffset) !== SIG_LOCAL) {
      throw new Error(`corrupt zip entry: ${name}`);
    }
    // The local header's own name/extra lengths can differ from the central
    // directory's, so the data offset must come from the local header.
    const dataStart = localOffset + 30 + buf.readUInt16LE(localOffset + 26) + buf.readUInt16LE(localOffset + 28);
    if (dataStart + compressedSize > buf.length) throw new Error(`truncated zip entry: ${name}`);
    const raw = buf.subarray(dataStart, dataStart + compressedSize);
    const remainingBudget = Math.min(maxEntryBytes, maxTotalBytes - total);
    let data;
    if (method === METHOD_STORED) {
      data = raw;
    } else if (method === METHOD_DEFLATE) {
      try {
        data = zlib.inflateRawSync(raw, { maxOutputLength: Math.max(0, remainingBudget) });
      } catch (err) {
        if (err?.code === 'ERR_BUFFER_TOO_LARGE') throw new Error(`zip entry too large: ${name}`);
        throw err;
      }
    } else {
      throw new Error(`unsupported zip compression method ${method} for ${name}`);
    }
    total += data.length;
    if (data.length > maxEntryBytes || total > maxTotalBytes) throw new Error(`zip entry too large: ${name}`);
    entries.push({ name, data });
  }
  return entries;
}

/** Image files in a zip archive as data URLs, in archive order. */
export function zipImageDataURLs(input) {
  return zipEntries(input)
    .map(({ name, data }) => {
      const ext = path.extname(name).slice(1).toLowerCase();
      const mime = ext ? IMAGE_MIME[ext] : null;
      return mime ? `data:${mime};base64,${data.toString('base64')}` : null;
    })
    .filter(Boolean);
}
