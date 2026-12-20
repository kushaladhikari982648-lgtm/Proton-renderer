import test from 'node:test';
import assert from 'node:assert/strict';

import { runDeterministicTest, SELF_TEST_HASH } from '../src/app/selftest.js';

test('the deterministic scene renders to the pinned golden hash', () => {
  const result = runDeterministicTest();
  assert.equal(
    result.hash,
    SELF_TEST_HASH,
    'rendered pixels changed: update SELF_TEST_HASH only for intentional visual changes',
  );
});

test('the golden scene is a meaningful render', () => {
  const result = runDeterministicTest();
  // Guards against a regression that renders an empty sky and still "matches".
  assert.ok(result.triangles > 500, `too few triangles: ${result.triangles}`);
  assert.ok(result.pixels > 8000, `too few shaded pixels: ${result.pixels}`);
  assert.ok(result.chunks > 3, `too few chunks drawn: ${result.chunks}`);
  assert.ok(result.quads > 500, `too few quads in the world: ${result.quads}`);
});

test('the self-test is repeatable in-process', () => {
  const a = runDeterministicTest();
  const b = runDeterministicTest();
  assert.deepEqual(a, b);
});
