import test from 'node:test';
import assert from 'node:assert/strict';

import { rand2, rand3, randColumn, valueNoise2, valueNoise3, fbm2, fbm3, mix32 } from '../src/world/noise.js';

test('hash based noise is deterministic and in [0,1)', () => {
  for (let i = 0; i < 500; i++) {
    const v = rand3(i, i * 7, i * 13, 1337);
    assert.ok(v >= 0 && v < 1, `rand3 out of range: ${v}`);
    assert.equal(v, rand3(i, i * 7, i * 13, 1337));
    assert.equal(rand2(i, i * 3, 42), rand2(i, i * 3, 42));
  }
});

test('different seeds produce different fields', () => {
  let differences = 0;
  for (let i = 0; i < 200; i++) {
    if (rand2(i, i, 1) !== rand2(i, i, 2)) differences++;
  }
  assert.ok(differences > 150, `expected mostly different values, got ${differences}/200`);
});

test('randColumn is uniform enough to place scattered decoration', () => {
  let below = 0;
  let total = 0;
  for (let x = -64; x < 64; x++) {
    for (let z = -64; z < 64; z++) {
      if (randColumn(x, z, 1337) < 0.05) below++;
      total++;
    }
  }
  const fraction = below / total;
  assert.ok(fraction > 0.03 && fraction < 0.07, `unexpected fraction ${fraction}`);
});

test('value noise is continuous and bounded', () => {
  for (let i = 0; i < 200; i++) {
    const x = i * 0.37;
    const a = valueNoise2(x, 0.25, 7);
    const b = valueNoise2(x + 0.001, 0.25, 7);
    assert.ok(a >= 0 && a <= 1);
    assert.ok(Math.abs(a - b) < 0.02, 'value noise should be continuous');
  }
  for (let i = 0; i < 100; i++) {
    const v = valueNoise3(i * 0.3, i * 0.2, i * 0.1, 9);
    assert.ok(v >= 0 && v <= 1);
  }
});

test('fbm stays in range and has visible structure', () => {
  const samples = [];
  for (let i = 0; i < 1000; i++) samples.push(fbm2(i * 0.05, i * 0.031, 3, 4));
  const min = Math.min(...samples);
  const max = Math.max(...samples);
  assert.ok(min >= 0 && max <= 1);
  assert.ok(max - min > 0.2, `fbm range too flat: ${min}..${max}`);
  const v = fbm3(1.5, 2.5, 3.5, 11, 3);
  assert.ok(v >= 0 && v <= 1);
});

test('mix32 is a stable 32-bit hash', () => {
  assert.equal(mix32(0), 0);
  assert.equal(mix32(0xffffffff), mix32(-1) >>> 0);
  const seen = new Set();
  for (let i = 0; i < 1000; i++) seen.add(mix32(i));
  assert.ok(seen.size > 990, 'hash collisions should be rare');
});
