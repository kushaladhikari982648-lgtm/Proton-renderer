// Guards the browser entry point against Node-only imports.
//
// The page loads src/app/main.js directly, so anything reachable from it must be
// valid in a browser: no `node:` builtins, no dynamic require, no CommonJS.

import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const ENTRY = 'src/app/main.js';

const IMPORT_RE = /(?:^|\n)\s*(?:import|export)[^'"]*?from\s*['"]([^'"]+)['"]/g;

function collectGraph(entry) {
  const seen = new Set();
  const queue = [entry];
  while (queue.length) {
    const file = queue.pop();
    if (seen.has(file)) continue;
    seen.add(file);
    const source = readFileSync(resolve(root, file), 'utf8');
    let match;
    IMPORT_RE.lastIndex = 0;
    while ((match = IMPORT_RE.exec(source)) !== null) {
      const specifier = match[1];
      if (!specifier.startsWith('.')) {
        assert.fail(`${file} imports non-relative module "${specifier}"`);
      }
      const target = resolve(dirname(resolve(root, file)), specifier);
      assert.ok(target.startsWith(root), `${file} imports outside web/: ${specifier}`);
      queue.push(target.slice(root.length + 1));
    }
    // Dynamic imports must stay inside the project too.
    for (const dyn of source.matchAll(/import\(\s*['"]([^'"]+)['"]\s*\)/g)) {
      assert.ok(dyn[1].startsWith('.'), `${file} dynamically imports "${dyn[1]}"`);
    }
  }
  return seen;
}

test('everything reachable from the page is browser-safe', () => {
  const graph = collectGraph(ENTRY);
  assert.ok(graph.size >= 10, `expected a real dependency graph, saw ${graph.size} files`);
  for (const file of graph) {
    const source = readFileSync(resolve(root, file), 'utf8');
    assert.ok(!/from\s+['"]node:/.test(source), `${file} imports a node: builtin`);
    assert.ok(!/\brequire\s*\(/.test(source), `${file} uses require()`);
    assert.ok(!/module\.exports/.test(source), `${file} uses CommonJS exports`);
  }
});

test('the golden-test PNG encoder stays out of the browser graph', () => {
  const graph = collectGraph(ENTRY);
  assert.ok(!graph.has('src/render/png.js'), 'png.js depends on node:zlib and must not be imported by the page');
});
