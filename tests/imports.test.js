// Every name a module imports from another module of this app is exported
// there. ESLint does not check this, the unit tests load only a few modules,
// and in the app a wrong name stops the whole page from starting: a rename or
// a function moved to another file must not get that far.

import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import url from 'node:url';

const root = path.join(path.dirname(url.fileURLToPath(import.meta.url)), '..', 'src');

function sourceFiles(dir) {
  return fs.readdirSync(dir, { withFileTypes: true }).flatMap((entry) => {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) return sourceFiles(full);
    return /\.js$/.test(entry.name) ? [full] : [];
  });
}

const cache = new Map();
/** The names a module exports, following `export * from` and `export { a } from`. */
function exportsOf(file) {
  if (cache.has(file)) return cache.get(file);
  const names = new Set();
  cache.set(file, names); // before recursing: a cycle ends here
  const text = fs.readFileSync(file, 'utf8');
  for (const m of text.matchAll(/^export (?:default )?(?:async )?(?:function\*?|const|let|class) ([A-Za-z_$][\w$]*)/gm)) names.add(m[1]);
  for (const m of text.matchAll(/^export \{([^}]*)\}(?: from '([^']+)')?;/gms)) {
    for (const part of m[1].split(',')) {
      const name = part.trim().split(/\s+as\s+/).pop();
      if (name) names.add(name);
    }
  }
  for (const m of text.matchAll(/^export \* from '([^']+)';/gm)) {
    for (const name of exportsOf(path.resolve(path.dirname(file), m[1]))) names.add(name);
  }
  return names;
}

test('every named import between the app\'s own modules exists', () => {
  const wrong = [];
  let checked = 0;
  for (const file of sourceFiles(root)) {
    const text = fs.readFileSync(file, 'utf8');
    const statements = [...text.matchAll(/^(?:import|export) \{([^}]*)\} from '(\.[^']+)';/gms)];
    for (const [, list, specifier] of statements) {
      const target = path.resolve(path.dirname(file), specifier);
      assert.ok(fs.existsSync(target), `${path.relative(root, file)} imports a file that is not there: ${specifier}`);
      const available = exportsOf(target);
      for (const part of list.split(',')) {
        const name = part.trim().split(/\s+as\s+/)[0];
        if (!name) continue;
        checked++;
        if (!available.has(name)) wrong.push(`${path.relative(root, file)}: "${name}" is not exported by ${specifier}`);
      }
    }
  }
  assert.ok(checked > 300, 'the scan found the imports');
  assert.deepEqual(wrong, []);
});
