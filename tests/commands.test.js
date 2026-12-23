// Parity between the Rust side's commands and events (src-tauri/src/lib.rs,
// src-tauri/src/events.rs) and the page's bridge (src/renderer/js/bridge.js,
// src/renderer/js/windowChrome.js): a renamed or missing command or event
// fails here instead of at runtime in the desktop window.

import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import url from 'node:url';

const root = path.resolve(path.dirname(url.fileURLToPath(import.meta.url)), '..');
const read = (...parts) => fs.readFileSync(path.join(root, ...parts), 'utf8');

function jsFiles(dir) {
  return fs.readdirSync(dir, { withFileTypes: true }).flatMap((entry) => {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) return jsFiles(full);
    return /\.js$/.test(entry.name) ? [full] : [];
  });
}

test('registered Rust commands match the commands called by the page', () => {
  const libRs = read('src-tauri', 'src', 'lib.rs');
  const handler = libRs.match(/tauri::generate_handler!\[([\s\S]*?)\]/);
  assert.ok(handler, 'register_commands! handler block found in src-tauri/src/lib.rs');

  const registered = [...handler[1].matchAll(/commands::\w+::(\w+)/g)].map((m) => m[1]).sort();
  assert.ok(registered.length > 40, 'found the registered commands');

  const bridgeJs = read('src', 'renderer', 'js', 'bridge.js');
  const chromeJs = read('src', 'renderer', 'js', 'windowChrome.js');
  const invoked = new Set();
  for (const text of [bridgeJs, chromeJs]) {
    for (const m of text.matchAll(/\b(?:invoke|inOrder)\(\s*'([a-z0-9_]+)'/g)) {
      invoked.add(m[1]);
    }
  }

  assert.deepEqual([...invoked].sort(), registered);
});

test('Rust event constants match EVENTS in bridge.js and every listener in the page', () => {
  const eventsRs = read('src-tauri', 'src', 'events.rs');
  const rustEvents = [...eventsRs.matchAll(/pub const \w+:\s*&str\s*=\s*"([^"]+)";/g)].map((m) => m[1]).sort();
  assert.ok(rustEvents.length > 10, 'found the Rust event constants');

  const bridgeJs = read('src', 'renderer', 'js', 'bridge.js');
  const block = bridgeJs.match(/const EVENTS = \[([\s\S]*?)\];/);
  assert.ok(block, 'EVENTS list found in src/renderer/js/bridge.js');
  const bridgeEvents = [...block[1].matchAll(/'([^']+)'/g)].map((m) => m[1]).sort();

  assert.deepEqual(bridgeEvents, rustEvents);

  const allowed = new Set(bridgeEvents);
  const unknown = [];
  for (const file of jsFiles(path.join(root, 'src', 'renderer', 'js'))) {
    const text = fs.readFileSync(file, 'utf8');
    for (const m of text.matchAll(/window\.tavern\.on\(\s*'([^']+)'/g)) {
      if (!allowed.has(m[1])) unknown.push(`${path.relative(root, file)}: ${m[1]}`);
    }
  }
  assert.deepEqual(unknown, []);
});
