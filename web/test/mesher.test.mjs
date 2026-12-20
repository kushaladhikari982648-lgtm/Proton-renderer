import test from 'node:test';
import assert from 'node:assert/strict';

import { buildAtlas } from '../src/render/atlas.js';
import { meshChunk, VERTEX_STRIDE } from '../src/render/mesher.js';
import { AIR, STONE, WATER, LEAVES, FACE_SHADE } from '../src/world/blocks.js';
import { CHUNK_SIZE } from '../src/world/terrain.js';

const atlas = buildAtlas();

/** Build a sampler from a sparse { "x,y,z": id } map. */
function samplerFrom(map) {
  return (x, y, z) => map[`${x},${y},${z}`] ?? AIR;
}

function spriteOf(map, options = {}) {
  return meshChunk(samplerFrom(map), 0, 0, { atlas, ...options });
}

function vertex(mesh, index) {
  const base = index * VERTEX_STRIDE;
  return Array.from(mesh.vertices.subarray(base, base + VERTEX_STRIDE));
}

test('an isolated block produces six outward faces', () => {
  const mesh = spriteOf({ '0,0,0': STONE }).opaque;
  assert.equal(mesh.quadCount, 6);
  assert.equal(mesh.vertexCount, 24);
  assert.equal(mesh.indexCount, 36);
  assert.equal(mesh.quadFaces.length, 6);
  assert.equal(mesh.quadPlanes.length, 6);
});

test('adjacent blocks hide the shared face', () => {
  const mesh = spriteOf({ '0,0,0': STONE, '1,0,0': STONE }, { greedy: false }).opaque;
  assert.equal(mesh.quadCount, 10, 'two blocks share one hidden face');
});

test('greedy meshing merges coplanar faces', () => {
  const map = { '0,0,0': STONE, '1,0,0': STONE };
  const greedy = spriteOf(map, { greedy: true }).opaque;
  const plain = spriteOf(map, { greedy: false }).opaque;
  assert.equal(plain.quadCount, 10);
  assert.equal(greedy.quadCount, 6, 'merged top/bottom/front/back pairs');
  assert.ok(greedy.indexCount < plain.indexCount);
});

test('a full 16x16 slab becomes a handful of quads when greedy', () => {
  const map = {};
  for (let x = 0; x < CHUNK_SIZE; x++) for (let z = 0; z < CHUNK_SIZE; z++) map[`${x},0,${z}`] = STONE;
  const greedy = spriteOf(map, { greedy: true, ambientOcclusion: false }).opaque;
  const plain = spriteOf(map, { greedy: false, ambientOcclusion: false }).opaque;
  // Top and bottom are 256 faces each, the four sides are 16 faces each.
  assert.equal(plain.quadCount, 256 * 2 + 16 * 4);
  assert.equal(greedy.quadCount, 6);
  assert.equal(greedy.quadCount * 4, greedy.vertexCount);
});

test('indices stay in range and triangles are wound outward', () => {
  const map = { '0,0,0': STONE, '1,0,0': STONE, '1,1,0': STONE, '2,0,1': STONE };
  const mesh = spriteOf(map, { greedy: false }).opaque;
  const normals = [
    [1, 0, 0], [-1, 0, 0], [0, 1, 0], [0, -1, 0], [0, 0, 1], [0, 0, -1],
  ];

  for (let i = 0; i < mesh.indices.length; i++) {
    assert.ok(mesh.indices[i] < mesh.vertexCount, 'index out of range');
  }

  for (let quad = 0; quad < mesh.quadCount; quad++) {
    const face = mesh.quadFaces[quad];
    const expected = normals[face];
    // Follow the actual index order: negative faces are wound in reverse.
    const i0 = mesh.indices[quad * 6];
    const i1 = mesh.indices[quad * 6 + 1];
    const i2 = mesh.indices[quad * 6 + 2];
    const v0 = vertex(mesh, i0);
    const v1 = vertex(mesh, i1);
    const v2 = vertex(mesh, i2);
    const e1 = [v1[0] - v0[0], v1[1] - v0[1], v1[2] - v0[2]];
    const e2 = [v2[0] - v0[0], v2[1] - v0[1], v2[2] - v0[2]];
    const cross = [
      e1[1] * e2[2] - e1[2] * e2[1],
      e1[2] * e2[0] - e1[0] * e2[2],
      e1[0] * e2[1] - e1[1] * e2[0],
    ];
    const len = Math.hypot(...cross) || 1;
    const dot = (cross[0] * expected[0] + cross[1] * expected[1] + cross[2] * expected[2]) / len;
    assert.ok(dot > 0.99, `quad ${quad} face ${face} is not wound outward (dot=${dot})`);
  }
});

test('face planes match the convention used for culling', () => {
  const mesh = spriteOf({ '2,3,4': STONE }).opaque;
  for (let quad = 0; quad < mesh.quadCount; quad++) {
    const face = mesh.quadFaces[quad];
    const axis = face >> 1;
    const positive = (face & 1) === 0;
    const plane = mesh.quadPlanes[quad];
    const v = vertex(mesh, quad * 4);
    // Positive faces sit on the layer above the block, negative faces on it.
    const expected = [2, 3, 4][axis] + (positive ? 1 : 0);
    assert.equal(plane, expected);
    assert.equal(v[axis], expected);
  }
});

test('ambient occlusion darkens corners next to solid neighbours', () => {
  const base = spriteOf({ '0,0,0': STONE }, { ambientOcclusion: true }).opaque;
  const occluded = spriteOf({ '0,0,0': STONE, '-1,1,0': STONE }, { ambientOcclusion: true }).opaque;

  // Top face (+Y) is the only quad in `base` with full brightness.
  const topQuad = [...base.quadFaces].indexOf(2);
  assert.ok(topQuad >= 0);
  const baseLight = vertex(base, topQuad * 4)[6];
  assert.equal(baseLight, FACE_SHADE[2]);

  // Find the +Y quad that belongs to block (0,0,0): its plane is y = 1.
  let occludedTopLight = null;
  for (let quad = 0; quad < occluded.quadCount; quad++) {
    if (occluded.quadFaces[quad] === 2 && occluded.quadPlanes[quad] === 1
      && vertex(occluded, quad * 4)[0] === 0 && vertex(occluded, quad * 4)[2] === 0) {
      occludedTopLight = vertex(occluded, quad * 4)[6];
    }
  }
  assert.ok(occludedTopLight !== null, 'expected the top face of the origin block');
  assert.ok(occludedTopLight < baseLight, 'AO should darken the occluded corner');
  assert.ok(occludedTopLight >= baseLight * 0.45, 'AO must not go fully black');
});

test('AO can be disabled and yields uniform lighting', () => {
  const mesh = spriteOf({ '0,0,0': STONE, '-1,1,0': STONE }, { ambientOcclusion: false }).opaque;
  for (let quad = 0; quad < mesh.quadCount; quad++) {
    const face = mesh.quadFaces[quad];
    for (let k = 0; k < 4; k++) {
      // Float32 rounding makes exact equality unusable.
      assert.ok(Math.abs(vertex(mesh, quad * 4 + k)[6] - FACE_SHADE[face]) < 1e-6);
    }
  }
});

test('water is meshed into the transparent pass', () => {
  const mesh = spriteOf({ '0,0,0': WATER });
  assert.ok(mesh.transparent.quadCount > 0, 'water quads go to the transparent mesh');
  assert.equal(mesh.opaque.quadCount, 0);
});

test('water hidden by solid neighbours and other water is not emitted', () => {
  const map = { '0,0,0': STONE, '1,0,0': WATER, '2,0,0': WATER };
  const mesh = spriteOf(map, { greedy: false });
  const planeAt = [];
  for (let q = 0; q < mesh.transparent.quadCount; q++) planeAt.push(mesh.transparent.quadPlanes[q]);
  let waterFaces = 0;
  for (let q = 0; q < mesh.transparent.quadCount; q++) {
    const face = mesh.transparent.quadFaces[q];
    const axis = face >> 1;
    const positive = (face & 1) === 0;
    const plane = mesh.transparent.quadPlanes[q];
    // The face against stone (x = 1) and the shared water face (x = 2) must be gone.
    if (axis === 0 && plane === 1 && !positive) waterFaces++;
    if (axis === 0 && plane === 2) waterFaces++;
  }
  assert.equal(waterFaces, 0, 'water faces against stone or water must be culled');
});

test('leaves do not hide neighbouring opaque faces but hide each other', () => {
  const stoneNextToLeaves = spriteOf({ '0,0,0': STONE, '1,0,0': LEAVES }, { greedy: false }).opaque;
  // Stone should still draw all six faces against leaves.
  let stoneFaces = 0;
  for (let q = 0; q < stoneNextToLeaves.quadCount; q++) {
    const v = vertex(stoneNextToLeaves, q * 4);
    if (v[0] <= 1 && v[1] <= 1) stoneFaces++;
  }
  assert.ok(stoneFaces >= 6);

  const leavesPair = spriteOf({ '0,0,0': LEAVES, '1,0,0': LEAVES }, { greedy: false }).opaque;
  assert.equal(leavesPair.quadCount, 10, 'leaf-to-leaf faces are culled');
});

test('meshing a full chunk stays within budget', () => {
  // Soft DO NOTHING sampler would mean empty chunks; use real terrain instead.
  const { generateChunk, blockIndex, WORLD_HEIGHT } = requireTerrain();
  const { blocks } = generateChunk(0, 0, 1337);
  const sample = (x, y, z) => {
    const cx = Math.floor(x / CHUNK_SIZE);
    const cz = Math.floor(z / CHUNK_SIZE);
    if (cx !== 0 || cz !== 0 || y < 0 || y >= WORLD_HEIGHT) return AIR;
    return blocks[blockIndex(x, y, z)];
  };
  const start = performance.now();
  const mesh = meshChunk(sample, 0, 0, { atlas });
  const elapsed = performance.now() - start;
  assert.ok(mesh.opaque.quadCount > 0);
  assert.ok(elapsed < 120, `chunk meshing too slow: ${elapsed.toFixed(1)} ms`);
});

function requireTerrain() {
  // Static import indirection keeps the hot test file readable.
  return terrainModule;
}

import * as terrainModule from '../src/world/terrain.js';
