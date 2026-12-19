// The read-only zip parser behind NovelAI image responses.

import test from 'node:test';
import assert from 'node:assert/strict';
import { zipEntries, zipImageDataURLs } from '../src/main/zip.js';
import { makeZip } from './helpers/zip.js';

const PNG = Buffer.from('89504e470d0a1a0a0000000d49484452', 'hex');

test('stored entries read back verbatim', () => {
  const zip = makeZip([{ name: 'a.txt', data: 'hello' }, { name: 'image_0.png', data: PNG }]);
  const entries = zipEntries(zip);
  assert.deepEqual(entries.map((e) => e.name), ['a.txt', 'image_0.png']);
  assert.equal(entries[0].data.toString(), 'hello');
  assert.ok(entries[1].data.equals(PNG));
});

test('deflated entries with data descriptors (sizes only in the central directory)', () => {
  const big = Buffer.alloc(50_000, 'abc');
  const zip = makeZip([{ name: 'image_0.png', data: big }], { deflate: true, descriptor: true });
  // Local header really does carry zero sizes, as NovelAI's archives do
  assert.equal(zip.readUInt32LE(18), 0);
  const [entry] = zipEntries(zip);
  assert.equal(entry.name, 'image_0.png');
  assert.ok(entry.data.equals(big));
});

test('directories skipped; unsupported methods and garbage rejected', () => {
  const zip = makeZip([{ name: 'dir/', data: '' }, { name: 'dir/f.txt', data: 'x' }]);
  assert.deepEqual(zipEntries(zip).map((e) => e.name), ['dir/f.txt']);
  assert.throws(() => zipEntries(Buffer.from('not a zip at all')), /not a zip/);
  const bzip = makeZip([{ name: 'f', data: 'x' }]);
  bzip.writeUInt16LE(12, bzip.length - 22 - 46 - 1 + 10); // central dir method → bzip2
  assert.throws(() => zipEntries(bzip), /unsupported zip compression method 12/);
});

test('zipImageDataURLs keeps only image files, as data URLs', () => {
  const zip = makeZip([
    { name: 'image_0.png', data: PNG },
    { name: 'metadata.json', data: '{}' },
    { name: 'image_1.webp', data: Buffer.from('RIFF') },
  ]);
  assert.deepEqual(zipImageDataURLs(zip), [
    `data:image/png;base64,${PNG.toString('base64')}`,
    `data:image/webp;base64,${Buffer.from('RIFF').toString('base64')}`,
  ]);
});

test('an entry that inflates past the size bound is rejected, not allocated', () => {
  // 1 MB of zeros deflates to about a kilobyte
  const bomb = makeZip([{ name: 'image_0.png', data: Buffer.alloc(1024 * 1024) }], { deflate: true });
  assert.ok(bomb.length < 16 * 1024);
  assert.throws(() => zipEntries(bomb, { maxEntryBytes: 64 * 1024 }), /too large/);
  assert.equal(zipEntries(bomb)[0].data.length, 1024 * 1024); // fine under the default bound

  // The bound also covers the archive as a whole
  const many = makeZip([{ name: 'a.png', data: Buffer.alloc(40_000) }, { name: 'b.png', data: Buffer.alloc(40_000) }], { deflate: true });
  assert.throws(() => zipEntries(many, { maxTotalBytes: 60_000 }), /too large/);
  assert.equal(zipEntries(many, { maxTotalBytes: 80_000 }).length, 2);
});

test('extensionless names are not treated as images and EOCD signature in comment is ignored', () => {
  const zip = makeZip([
    { name: 'png', data: PNG },
    { name: 'dir/webp', data: Buffer.from('RIFF') },
    { name: 'real.png', data: PNG },
  ]);
  assert.deepEqual(zipImageDataURLs(zip), [`data:image/png;base64,${PNG.toString('base64')}`]);

  // Append a ZIP comment whose bytes contain the EOCD signature (PK\x05\x06) followed by more comment text
  const fakeSig = Buffer.concat([Buffer.from([0x50, 0x4b, 0x05, 0x06]), Buffer.alloc(18), Buffer.from('comment!')]);
  const withComment = Buffer.concat([zip, fakeSig]);
  withComment.writeUInt16LE(fakeSig.length, zip.length - 2);
  assert.equal(zipEntries(withComment).length, 3);
});
