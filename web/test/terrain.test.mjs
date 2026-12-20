import test from 'node:test';
import assert from 'node:assert/strict';

import {
  CHUNK_SIZE, WORLD_HEIGHT, SEA_LEVEL, CHUNK_VOLUME, blockIndex,
  columnInfo, generateChunk, treeAt, findSpawn, surfaceBlocks,
} from '../src/world/terrain.js';
import { AIR, WATER, GRASS, SAND, STONE, LOG, LEAVES, SNOW } from '../src/world/blocks.js';

const SEED = 1337;

test('column heights stay inside the world', () => {
  for (let x = -128; x < 128; x += 7) {
    for (let z = -128; z < 128; z += 7) {
      const { height, biome } = columnInfo(x, z, SEED);
      assert.ok(height >= 2 && height < WORLD_HEIGHT - 4, `height ${height} out of range`);
      assert.ok(['plains', 'forest', 'desert', 'snowy', 'mountain', 'coast'].includes(biome));
    }
  }
});

test('the world contains both ocean and land', () => {
  let water = 0;
  let land = 0;
  for (let x = -200; x < 200; x += 4) {
    for (let z = -200; z < 200; z += 4) {
      const { height } = columnInfo(x, z, SEED);
      if (height <= SEA_LEVEL) water++; else land++;
    }
  }
  const waterFraction = water / (water + land);
  assert.ok(waterFraction > 0.1 && waterFraction < 0.55, `water fraction ${waterFraction}`);
});

test('chunk generation is deterministic', () => {
  const a = generateChunk(3, -2, SEED);
  const b = generateChunk(3, -2, SEED);
  assert.deepEqual(a.blocks, b.blocks);
  assert.deepEqual(a.heightMap, b.heightMap);
  assert.equal(a.biome, b.biome);
  const c = generateChunk(3, -2, SEED + 1);
  assert.notDeepEqual(a.heightMap, c.heightMap, 'a different seed must change the terrain');
});

test('oceans are filled with water up to sea level and floors are sealed', () => {
  for (let cx = -6; cx <= 6; cx++) {
    for (let cz = -6; cz <= 6; cz++) {
      const { blocks, heightMap } = generateChunk(cx, cz, SEED);
      assert.equal(blocks.length, CHUNK_VOLUME);
      for (let lz = 0; lz < CHUNK_SIZE; lz++) {
        for (let lx = 0; lx < CHUNK_SIZE; lx++) {
          const height = heightMap[lz * CHUNK_SIZE + lx];
          assert.notEqual(blocks[blockIndex(lx, 0, lz)], AIR, 'bottom block must be solid');
          if (height < SEA_LEVEL) {
            assert.equal(blocks[blockIndex(lx, SEA_LEVEL, lz)], WATER, 'water must reach sea level');
            assert.equal(blocks[blockIndex(lx, height + 1, lz)], WATER);
          }
          assert.equal(blocks[blockIndex(lx, height, lz)] !== AIR, true, 'surface must be solid');
          if (height + 1 < WORLD_HEIGHT) {
            const above = blocks[blockIndex(lx, height + 1, lz)];
            // Vegetation (trunks/canopies) legitimately sits above the ground.
            assert.ok(
              above === AIR || above === WATER || above === LOG || above === LEAVES,
              `unexpected block above the surface: ${above}`,
            );
          }
        }
      }
    }
  }
});

test('surface blocks match the biome rules', () => {
  assert.equal(surfaceBlocks('plains', SEA_LEVEL + 10).top, GRASS);
  assert.equal(surfaceBlocks('desert', SEA_LEVEL + 10).top, SAND);
  assert.equal(surfaceBlocks('snowy', SEA_LEVEL + 10).top, SNOW);
  assert.equal(surfaceBlocks('mountain', 80).top, SNOW);
  assert.equal(surfaceBlocks('plains', SEA_LEVEL + 1).top, SAND);
});

test('trees are generated in forest chunks and stay inside the world', () => {
  let logs = 0;
  let leaves = 0;
  for (let cx = -8; cx <= 8; cx++) {
    for (let cz = -8; cz <= 8; cz++) {
      const { blocks } = generateChunk(cx, cz, SEED);
      for (let i = 0; i < blocks.length; i++) {
        if (blocks[i] === LOG) logs++;
        else if (blocks[i] === LEAVES) leaves++;
      }
    }
  }
  assert.ok(logs > 0, 'expected at least one tree trunk');
  assert.ok(leaves > logs * 4, 'expected canopies around trunks');
});

test('tree placement is a pure function of position', () => {
  assert.equal(treeAt(12, -30, SEED), treeAt(12, -30, SEED));
  let count = 0;
  for (let x = -40; x < 40; x++) for (let z = -40; z < 40; z++) if (treeAt(x, z, SEED)) count++;
  assert.ok(count > 0 && count < 400);
});

test('trees never stand in water', () => {
  for (let x = -60; x < 60; x += 3) {
    for (let z = -60; z < 60; z += 3) {
      if (!treeAt(x, z, SEED)) continue;
      const { height } = columnInfo(x, z, SEED);
      assert.ok(height > SEA_LEVEL + 1, 'tree base must be above the water line');
    }
  }
});

test('findSpawn returns dry land', () => {
  const spawn = findSpawn(SEED);
  assert.ok(spawn.height > SEA_LEVEL + 1, `spawn is not dry: ${spawn.height}`);
  const info = columnInfo(spawn.x, spawn.z, SEED);
  assert.equal(info.height, spawn.height);
  // Deterministic across calls.
  const again = findSpawn(SEED);
  assert.deepEqual({ x: again.x, z: again.z }, { x: spawn.x, z: spawn.z });
});

test('generation stays fast enough for streaming', () => {
  const start = performance.now();
  for (let i = 0; i < 20; i++) generateChunk(i, -i, SEED);
  const perChunk = (performance.now() - start) / 20;
  assert.ok(perChunk < 40, `chunk generation too slow: ${perChunk.toFixed(1)} ms`);
});

test('caves carve out underground air when enabled', () => {
  const withCaves = generateChunk(0, 0, SEED, { caves: true, trees: false });
  const without = generateChunk(0, 0, SEED, { caves: false, trees: false });
  let air = 0;
  for (let y = 2; y < 55; y++) {
    for (let lz = 0; lz < CHUNK_SIZE; lz++) {
      for (let lx = 0; lx < CHUNK_SIZE; lx++) {
        const i = blockIndex(lx, y, lz);
        if (withCaves.blocks[i] === AIR && without.blocks[i] !== AIR) air++;
      }
    }
  }
  assert.ok(air > 0, 'expected some carved air when caves are enabled');
  void STONE;
});
