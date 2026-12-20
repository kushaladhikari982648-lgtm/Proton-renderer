#!/usr/bin/env node
// Renders the deterministic scene, prints the metrics and verifies the pinned
// golden hash. Exits non-zero on a mismatch so CI and humans see it immediately.
//
//   node tools/selfcheck.mjs

import { runDeterministicTest, SELF_TEST_HASH } from '../src/app/selftest.js';

const result = runDeterministicTest();
const match = result.hash === SELF_TEST_HASH;

console.log('Proton renderer self-check');
console.log(`  hash       ${result.hash} (pinned ${SELF_TEST_HASH})`);
console.log(`  chunks     ${result.chunks}`);
console.log(`  quads      ${result.quads}`);
console.log(`  triangles  ${result.triangles}`);
console.log(`  pixels     ${result.pixels}`);
console.log(match ? '  result     PASS' : '  result     FAIL — pixels changed');

process.exitCode = match ? 0 : 1;
