import test from 'node:test';
import assert from 'node:assert/strict';

import { bundleHtml, bundleProject } from '../tools/bundle.mjs';
import { createDomSandbox } from './helpers/dom-shim.mjs';

test('the bundle inlines every module, the stylesheet and the boot script', () => {
  const { html, modules } = bundleHtml({ buildId: 'test-build' });

  assert.ok(modules.length >= 12, `expected a real module graph, got ${modules.length}`);
  assert.ok(modules.includes('src/app/main.js'));
  assert.ok(modules.includes('src/render/rasterizer.js'));
  assert.ok(!modules.some((m) => m.includes('node:')), 'no node builtins in the bundle');

  assert.match(html, /<style>/, 'stylesheet must be inlined');
  assert.doesNotMatch(html, /<link\s+rel="stylesheet"/, 'no external stylesheet');
  assert.doesNotMatch(html, /<script[^>]+src=/, 'no external script');
  assert.match(html, /globalThis\.PROTON_BUILD = "test-build"/);
});

test('the bundle contains no leftover module syntax', () => {
  const { code } = bundleProject();
  assert.doesNotMatch(code, /^\s*import\b/m, 'untransformed import');
  assert.doesNotMatch(code, /^\s*export\b/m, 'untransformed export');
  assert.match(code, /function __define\(/, 'runtime registry missing');
  assert.match(code, /__require\("src\/app\/main\.js"\)/, 'entry module not required');
});

test('the single-file build boots and renders frames in a bare DOM sandbox', async () => {
  const { html } = bundleHtml({ buildId: 'vm-test' });
  const script = html.match(/<script>([\s\S]*)<\/script>/);
  assert.ok(script, 'inline script not found');

  const dom = createDomSandbox();
  const vm = await import('node:vm');
  const context = vm.createContext({ ...dom.sandbox, Uint8ClampedArray, Float32Array, Uint32Array, Uint8Array, Int16Array, Math, JSON, Promise, Error, TypeError, Object, Array, Number, String, Boolean, Date, Map, Set, isNaN, parseInt, parseFloat });
  vm.runInContext(script[1], context, { filename: 'proton-renderer.html' });

  assert.equal(context.PROTON_BUILD, 'vm-test');
  assert.ok(dom.frames.length > 0, 'no animation frame scheduled by the bundle');

  dom.runFrames(30);
  assert.ok(dom.canvas.width >= 160, `canvas width not set: ${dom.canvas.width}`);
  assert.ok(Number(dom.elements.get('fps').textContent) >= 0);
  assert.match(dom.elements.get('res').textContent, /^\d+×\d+$/);
});
