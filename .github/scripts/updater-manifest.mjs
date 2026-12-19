// Writes latest.json, the file the in-app updater reads from the latest
// published release: for each platform, where its update is and the
// signature the app checks it against (made with the updater key at build
// time, next to each update as <file>.sig).
//
//   node updater-manifest.mjs <version> <folder with the .sig files> > latest.json
//
// The build workflow runs this last, once every platform has attached its
// files: a release that has latest.json has everything it points at.

import fs from 'node:fs';
import path from 'node:path';

const [version, dir] = process.argv.slice(2);
if (!version || !dir) {
  console.error('usage: updater-manifest.mjs <version> <folder with the .sig files>');
  process.exit(2);
}

// platform (as the updater names it) → how its update's file name ends
const UPDATES = {
  'darwin-aarch64': '_aarch64.app.tar.gz',
  'linux-x86_64': '_amd64.AppImage',
  'windows-x86_64': '_x64-setup.exe',
};

const signatures = fs.readdirSync(dir).filter((name) => name.endsWith('.sig'));
const platforms = {};
for (const [platform, ending] of Object.entries(UPDATES)) {
  const found = signatures.filter((name) => name.endsWith(`${ending}.sig`));
  if (found.length !== 1) {
    console.error(`Expected one signature ending in ${ending}.sig, found ${found.length}: the release is not complete`);
    process.exit(1);
  }
  const file = found[0].slice(0, -'.sig'.length);
  platforms[platform] = {
    signature: fs.readFileSync(path.join(dir, found[0]), 'utf8').trim(),
    url: `https://github.com/${process.env.GITHUB_REPOSITORY}/releases/download/v${version}/${file}`,
  };
}

process.stdout.write(`${JSON.stringify({ version, pub_date: new Date().toISOString(), platforms }, null, 2)}\n`);
