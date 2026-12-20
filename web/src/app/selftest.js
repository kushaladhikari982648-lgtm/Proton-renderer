// Deterministic self-test shared by the browser build, the Node CLI and CI.
//
// The test builds a small world from a fixed seed, renders it from a fixed
// camera at a fixed resolution and hashes the pixels. Any change to terrain,
// meshing, culling, texturing or rasterisation changes the hash, so the browser
// and the server can compare theirs and prove they run identical code.

import { buildAtlas } from '../render/atlas.js';
import { SoftwareRenderer } from '../render/rasterizer.js';
import { hashPixels } from '../render/hash.js';
import { VoxelWorld } from '../world/world.js';

export const SELF_TEST_SEED = 424242;
export const SELF_TEST_WIDTH = 160;
export const SELF_TEST_HEIGHT = 90;
export const SELF_TEST_HASH = 'ad2953c5';

/** Run the deterministic self-test and return the hash plus render stats. */
export function runDeterministicTest() {
  const atlas = buildAtlas();
  const world = new VoxelWorld({
    seed: SELF_TEST_SEED,
    renderDistance: 2,
    atlas,
    greedy: true,
    ambientOcclusion: true,
  });
  world.lastCenter = [0, 0];
  world.buildAll(2);

  const surface = Math.max(20, world.surfaceHeight(8, 8));
  const renderer = new SoftwareRenderer(SELF_TEST_WIDTH, SELF_TEST_HEIGHT);
  const camera = {
    x: 8.5,
    y: surface + 12,
    z: 8.5,
    yaw: 0.7,
    pitch: -0.5,
    fov: (70 * Math.PI) / 180,
  };
  const stats = renderer.render({ chunks: world.sceneChunks(2), atlas }, camera, {
    fogStart: 40,
    fogEnd: 80,
  });

  return {
    hash: hashPixels(renderer.color).toString(16).padStart(8, '0'),
    triangles: stats.trianglesDrawn,
    pixels: stats.pixelsShaded,
    chunks: stats.chunksDrawn,
    quads: world.stats().quads,
  };
}
