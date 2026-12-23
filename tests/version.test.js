// src/shared/version.js: comparing version strings. The Rust side has the same
// function (src-tauri/crates/core/src/version.rs) with tests of the same
// rules: a rule that changes here changes there.

import test from 'node:test';
import assert from 'node:assert/strict';
import { compareVersions } from '../src/shared/version.js';

test('compareVersions: numeric segment ordering', () => {
  assert.equal(compareVersions('1.2.0', '1.10.0'), -1);
  assert.equal(compareVersions('1.10.0', '1.2.0'), 1);
  assert.equal(compareVersions('2.0.0', '2.0.0'), 0);
  assert.equal(compareVersions('1.0', '1.0.0'), 0);
  assert.equal(compareVersions('v1.1.0', '1.0.9'), 1);
  assert.equal(compareVersions('', '1.0.0'), -1);
});

test('compareVersions: a prerelease sorts below its release', () => {
  assert.equal(compareVersions('1.0.0-beta.1', '1.0.0'), -1);
  assert.equal(compareVersions('1.0.0', '1.0.0-beta.1'), 1);
  assert.equal(compareVersions('v1.0.0-rc.1', 'v1.0.0'), -1);
  // ...but above the previous release, and below the next one
  assert.equal(compareVersions('1.0.0-beta.1', '0.9.9'), 1);
  assert.equal(compareVersions('1.0.0-beta.1', '1.0.1'), -1);
  // Two prereleases of the same release are not ordered against each other
  assert.equal(compareVersions('1.0.0-beta.1', '1.0.0-beta.2'), 0);
  // The suffix never leaks into the numeric comparison
  assert.equal(compareVersions('1.0.0-5', '1.0.0'), -1);
});
