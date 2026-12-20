import test from 'node:test';
import assert from 'node:assert/strict';

import { buildAtlas } from '../src/render/atlas.js';
import { SoftwareRenderer, SKY_TOP, SKY_HORIZON } from '../src/render/rasterizer.js';
import { hashPixels } from '../src/render/png.js';
import { VoxelWorld } from '../src/world/world.js';
import { meshChunk } from '../src/render/mesher.js';
import { STONE, AIR } from '../src/world/blocks.js';

const atlas = buildAtlas();

// The camera sits at the origin of chunk (0,0) looking down -Z, so the test
// quads below are centred in view and chunk-level culling always keeps them.
const CAM = { x: 0.5, y: 0, z: 8, yaw: 0, pitch: 0, fov: (70 * Math.PI) / 180 };
const CHUNK = { cx: 0, cz: 0 };

function pixel(renderer, x, y) {
  const i = (y * renderer.width + x) * 4;
  return [renderer.color[i], renderer.color[i + 1], renderer.color[i + 2]];
}

/** A single axis-aligned quad, positioned in world space for controlled tests. */
function quadMesh({ z, tile = 0, light = 1, size = 2, face = 4 }) {
  const vertices = new Float32Array([
    -size, -size, z, 0, 0, tile + 0.5, light,
    size, -size, z, 1, 0, tile + 0.5, light,
    size, size, z, 1, 1, tile + 0.5, light,
    -size, size, z, 0, 1, tile + 0.5, light,
  ]);
  return {
    vertices,
    indices: new Uint32Array([0, 1, 2, 0, 2, 3]),
    quadFaces: new Uint8Array([face]),
    quadPlanes: new Float32Array([z]),
    vertexCount: 4,
    indexCount: 6,
    quadCount: 1,
  };
}

function emptyMesh() {
  return {
    vertices: new Float32Array(0),
    indices: new Uint32Array(0),
    quadFaces: new Uint8Array(0),
    quadPlanes: new Float32Array(0),
    vertexCount: 0,
    indexCount: 0,
    quadCount: 0,
  };
}

function sceneWith(...meshes) {
  return {
    chunks: meshes.map((mesh) => ({ ...CHUNK, mesh: { opaque: mesh, transparent: emptyMesh() } })),
    atlas,
  };
}

const FOG = { fogStart: 200, fogEnd: 400 };

test('an empty scene renders only the sky gradient', () => {
  const renderer = new SoftwareRenderer(64, 48);
  const stats = renderer.render({ chunks: [], atlas }, CAM);
  assert.equal(stats.trianglesDrawn, 0);
  assert.equal(stats.chunksDrawn, 0);
  assert.deepEqual(pixel(renderer, 32, 0), SKY_TOP, 'zenith at the top row');
  assert.deepEqual(pixel(renderer, 32, 47), SKY_HORIZON, 'haze at the bottom row');
});

test('a quad facing the camera is rasterized', () => {
  const renderer = new SoftwareRenderer(64, 64);
  const stats = renderer.render(sceneWith(quadMesh({ z: 4 })), CAM, FOG);
  assert.equal(stats.quadsDrawn, 1);
  assert.equal(stats.trianglesDrawn, 2);
  assert.ok(stats.pixelsShaded > 500, `expected a filled quad, got ${stats.pixelsShaded} px`);
  const centre = pixel(renderer, 32, 32);
  assert.notDeepEqual(centre, SKY_TOP);
});

test('a quad behind the camera is rejected by the plane test', () => {
  const renderer = new SoftwareRenderer(64, 64);
  const stats = renderer.render(sceneWith(quadMesh({ z: 9 })), CAM, FOG);
  assert.equal(stats.quadsCulled, 1, 'the quad faces away from the camera');
  assert.equal(stats.quadsDrawn, 0);
  assert.equal(stats.pixelsShaded, 0);
});

test('the z-buffer keeps the nearest surface', () => {
  const renderer = new SoftwareRenderer(64, 64);
  const near = quadMesh({ z: 6, tile: 1 });
  const far = quadMesh({ z: 2, tile: 0 });

  renderer.render(sceneWith(near), CAM, FOG);
  const nearColour = pixel(renderer, 32, 32);
  renderer.render(sceneWith(far), CAM, FOG);
  const farColour = pixel(renderer, 32, 32);
  assert.notDeepEqual(nearColour, farColour, 'tiles must be distinguishable');

  // Far drawn first in the list, near second: the near colour must survive.
  renderer.render(sceneWith(far, near), CAM, FOG);
  assert.deepEqual(pixel(renderer, 32, 32), nearColour);

  // And with the order reversed the depth test still picks the near surface.
  renderer.render(sceneWith(near, far), CAM, FOG);
  assert.deepEqual(pixel(renderer, 32, 32), nearColour);
});

test('near-plane clipping handles geometry straddling the camera', () => {
  const renderer = new SoftwareRenderer(64, 64);
  const big = quadMesh({ z: 7.6, size: 12 });
  const rotated = { ...CAM, yaw: 1.1, pitch: 0.45 };
  const stats = renderer.render(sceneWith(big), rotated, FOG);
  assert.ok(stats.pixelsShaded > 0, 'clipped geometry must still rasterize');
});

test('fog blends distant geometry toward the horizon colour', () => {
  const renderer = new SoftwareRenderer(32, 32);
  renderer.render(sceneWith(quadMesh({ z: 4 })), CAM, { fogStart: 1, fogEnd: 2 });
  const hazy = pixel(renderer, 16, 16);
  renderer.render(sceneWith(quadMesh({ z: 4 })), CAM, { fogStart: 200, fogEnd: 400 });
  const sharp = pixel(renderer, 16, 16);
  assert.notDeepEqual(hazy, sharp);
  const distance = Math.hypot(hazy[0] - SKY_HORIZON[0], hazy[1] - SKY_HORIZON[1], hazy[2] - SKY_HORIZON[2]);
  assert.ok(distance < 10, `fog should approach the horizon colour, distance ${distance}`);
});

test('frustum culling rejects chunks behind the camera', () => {
  const world = new VoxelWorld({ seed: 1337, renderDistance: 2, atlas });
  world.lastCenter = [0, 0];
  world.buildAll(2);
  const chunks = world.sceneChunks(2);

  const renderer = new SoftwareRenderer(96, 54);
  const cam = { x: 8, y: 90, z: 8, yaw: 0, pitch: -0.2 };
  const stats = renderer.render({ chunks, atlas }, cam, FOG);
  assert.equal(stats.chunksTotal, chunks.length);
  assert.ok(stats.chunksCulled > 0, 'some chunks must be behind the camera');
  assert.ok(stats.chunksDrawn > 0, 'some chunks must be visible');
  assert.equal(stats.chunksDrawn + stats.chunksCulled, stats.chunksTotal);
});

test('rendering the same scene twice is bit-identical', () => {
  const world = new VoxelWorld({ seed: 1337, renderDistance: 2, atlas });
  world.lastCenter = [0, 0];
  world.buildAll(2);
  const scene = { chunks: world.sceneChunks(2), atlas };
  const renderer = new SoftwareRenderer(120, 68);
  const cam = { x: 8, y: 70, z: 8, yaw: 1.1, pitch: -0.4 };
  renderer.render(scene, cam, { fogStart: 40, fogEnd: 90 });
  const first = hashPixels(renderer.color);
  renderer.render(scene, cam, { fogStart: 40, fogEnd: 90 });
  assert.equal(hashPixels(renderer.color), first);
});

test('resolution changes reallocate and clear correctly', () => {
  const renderer = new SoftwareRenderer(32, 18);
  renderer.render({ chunks: [], atlas }, CAM);
  renderer.resize(200, 120);
  assert.equal(renderer.color.length, 200 * 120 * 4);
  assert.equal(renderer.depth.length, 200 * 120);
  renderer.render({ chunks: [], atlas }, CAM);
  assert.deepEqual(pixel(renderer, 100, 0), SKY_TOP);
  renderer.resize(200, 120); // no-op resize must not clear the buffers
});

test('solid terrain occludes the sky and fills a large share of the frame', () => {
  const blocks = new Map();
  for (let x = 0; x <= 8; x++) for (let z = 0; z <= 8; z++) blocks.set(`${x},0,${z}`, STONE);
  const sample = (x, y, z) => blocks.get(`${x},${y},${z}`) ?? AIR;
  const mesh = meshChunk(sample, 0, 0, { atlas });
  const renderer = new SoftwareRenderer(80, 60);
  const cam = { x: 4, y: 3.2, z: 4, yaw: 0.4, pitch: -0.6 };
  const stats = renderer.render({ chunks: [{ ...CHUNK, mesh }], atlas }, cam, FOG);
  assert.ok(stats.pixelsShaded > renderer.width * renderer.height * 0.2,
    `terrain should fill the frame, got ${stats.pixelsShaded} px`);

  // The frame must contain some sky, and the terrain must cover the lower half.
  let sky = 0;
  for (let y = 0; y < renderer.height; y++) {
    for (let x = 0; x < renderer.width; x++) {
      const [r, g, b] = pixel(renderer, x, y);
      if (r === SKY_TOP[0] && g === SKY_TOP[1] && b === SKY_TOP[2]) sky++;
    }
  }
  assert.ok(sky > 0, 'some sky should remain visible');
  const bottom = pixel(renderer, 40, renderer.height - 1);
  assert.notDeepEqual(bottom, SKY_TOP, 'the bottom of the frame should be terrain');
});
