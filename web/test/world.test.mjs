import test from 'node:test';
import assert from 'node:assert/strict';

import { VoxelWorld } from '../src/world/world.js';
import { buildAtlas } from '../src/render/atlas.js';
import { AIR, STONE, GRASS, WATER, isOpaque } from '../src/world/blocks.js';
import { CHUNK_SIZE, SEA_LEVEL, WORLD_HEIGHT, columnInfo } from '../src/world/terrain.js';

const atlas = buildAtlas();
const SEED = 1337;

function makeWorld(renderDistance = 2) {
  const world = new VoxelWorld({ seed: SEED, renderDistance, atlas });
  world.lastCenter = [0, 0];
  return world;
}

test('buildAll fills the render distance and produces meshes', () => {
  const world = makeWorld(2).buildAll(2);
  const stats = world.stats();
  assert.equal(stats.chunksMeshed, world.sceneChunks(2).length);
  assert.ok(stats.chunksMeshed >= 9, `expected at least 9 meshed chunks, got ${stats.chunksMeshed}`);
  assert.ok(stats.quads > 100);
  assert.ok(stats.triangles > 200);
});

test('getBlock agrees with generated terrain', () => {
  const world = makeWorld(1);
  world.ensureChunk(0, 0);
  const { height } = columnInfo(3, 5, SEED);
  assert.equal(world.getBlock(3, height, 5) !== AIR, true);
  assert.equal(world.getBlock(3, height + 4, 5) === AIR || world.getBlock(3, height + 4, 5) === WATER, true);
  assert.equal(world.getBlock(100000, 40, 100000), AIR, 'unloaded blocks read as air');
  assert.equal(world.getBlock(0, -1, 0), AIR, 'below the world is air');
  assert.equal(world.getBlock(0, WORLD_HEIGHT, 0), AIR, 'above the world is air');
});

test('streaming respects per-call budgets', () => {
  const world = new VoxelWorld({ seed: SEED, renderDistance: 4, atlas });
  const first = world.update(0, 0, { generationBudget: 2, meshBudget: 1 });
  assert.ok(first.generated <= 2, `generation budget exceeded: ${first.generated}`);
  assert.ok(first.meshed <= 1, `mesh budget exceeded: ${first.meshed}`);

  // Repeated updates converge; budgets must hold every time.
  for (let i = 0; i < 60; i++) {
    const batch = world.update(0, 0, { generationBudget: 4, meshBudget: 3 });
    assert.ok(batch.generated <= 4);
    assert.ok(batch.meshed <= 3);
  }
  const stats = world.stats();
  assert.ok(stats.chunksLoaded > 20, `expected many chunks loaded, got ${stats.chunksLoaded}`);
  assert.ok(stats.chunksMeshed > 0);
});

test('chunks outside the retention radius are unloaded', () => {
  const world = makeWorld(2);
  world.update(0, 0, { generationBudget: 200, meshBudget: 200 });
  const before = world.chunks.size;
  assert.ok(before > 0);

  // Teleport far away and stream once with a big budget.
  world.update(64 * CHUNK_SIZE, 64 * CHUNK_SIZE, { generationBudget: 200, meshBudget: 10 });
  const remaining = [...world.chunks.values()];
  assert.ok(before > 0);
  const centreX = 64;
  const centreZ = 64;
  for (const chunk of remaining) {
    const dx = chunk.cx - centreX;
    const dz = chunk.cz - centreZ;
    assert.ok(dx * dx + dz * dz <= (world.renderDistance + 2) ** 2, `chunk ${chunk.cx},${chunk.cz} leaked`);
  }
});

test('setBlock edits terrain and marks the right chunks dirty', () => {
  const world = makeWorld(1).buildAll(1);
  const y = world.surfaceHeight(0, 0);
  assert.ok(y > 0);
  assert.equal(world.setBlock(0, y, 0, AIR), true);
  assert.equal(world.getBlock(0, y, 0), AIR);

  const centre = world.chunkAt(0, 0);
  assert.equal(centre.dirty, true);

  // Removing a block on a chunk border must invalidate the neighbour too.
  world.meshChunkNow(0, 0);
  const neighbour = world.chunkAt(-1, 0);
  if (neighbour) neighbour.dirty = false;
  world.setBlock(0, y + 1, 4, STONE);
  assert.equal(centre.dirty, true);
  if (neighbour) assert.equal(neighbour.dirty, true, 'border edit must dirty the neighbour');
});

test('editing a block changes the resulting mesh', () => {
  const world = makeWorld(1).buildAll(1);
  const before = world.chunkAt(0, 0).mesh.opaque.quadCount;
  const y = world.surfaceHeight(4, 4);
  world.setBlock(4, y + 3, 4, STONE);
  world.meshChunkNow(0, 0);
  const after = world.chunkAt(0, 0).mesh.opaque.quadCount;
  assert.notEqual(before, after, 'placing a floating block must add geometry');
});

test('raycast finds the block under the crosshair', () => {
  const world = makeWorld(1).buildAll(1);
  const height = world.surfaceHeight(2, 2);
  const hit = world.raycast([2.5, height + 4.5, 2.5], [0, -1, 0], 10);
  assert.ok(hit, 'ray should hit the ground');
  assert.equal(hit.y, height);
  assert.equal(hit.normal[1], 1, 'the hit normal should point up');

  const miss = world.raycast([2.5, height + 4.5, 2.5], [0, 1, 0], 10);
  assert.equal(miss, null, 'looking straight up must miss');
});

test('surfaceHeight reports the top solid block', () => {
  const world = makeWorld(1).buildAll(1);
  for (const [x, z] of [[0, 0], [5, -7], [-3, 4]]) {
    const height = world.surfaceHeight(x, z);
    assert.ok(height >= 0);
    assert.ok(isOpaque(world.getBlock(x, height, z)));
    // Nothing solid above it except vegetation.
    for (let y = height + 1; y < Math.min(height + 12, WORLD_HEIGHT); y++) {
      const id = world.getBlock(x, y, z);
      assert.ok(!isOpaque(id) || id === GRASS, 'found unexpected solid block above the surface');
    }
  }
});

test('water is present below sea level in ocean chunks', () => {
  const world = makeWorld(3);
  let waterSeen = 0;
  for (let cx = -3; cx <= 3; cx++) {
    for (let cz = -3; cz <= 3; cz++) {
      world.ensureChunk(cx, cz);
    }
  }
  for (let x = -40; x < 40; x += 2) {
    for (let z = -40; z < 40; z += 2) {
      if (columnInfo(x, z, SEED).height < SEA_LEVEL && world.getBlock(x, SEA_LEVEL, z) === WATER) waterSeen++;
    }
  }
  assert.ok(waterSeen > 0, 'expected water in ocean columns');
});

test('the same seed always produces the same world', () => {
  const a = makeWorld(1).buildAll(1);
  const b = makeWorld(1).buildAll(1);
  assert.equal(a.stats().quads, b.stats().quads);
  const meshA = a.chunkAt(0, 0).mesh.opaque.vertices;
  const meshB = b.chunkAt(0, 0).mesh.opaque.vertices;
  assert.deepEqual(meshA, meshB);
  void CHUNK_SIZE;
});
