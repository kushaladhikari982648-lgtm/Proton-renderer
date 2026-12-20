#!/usr/bin/env node
// Render deterministic frames to PNG for visual inspection and regression tests.
//
//   node tools/render-shot.mjs                 # default shots into docs/screenshots
//   node tools/render-shot.mjs --out /tmp/x    # custom output directory
//   node tools/render-shot.mjs --width 960 --height 540 --dist 6

import { mkdirSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

import { buildAtlas } from '../src/render/atlas.js';
import { SoftwareRenderer } from '../src/render/rasterizer.js';
import { encodePNG, hashPixels } from '../src/render/png.js';
import { VoxelWorld } from '../src/world/world.js';
import { CHUNK_SIZE, SEA_LEVEL, findSpawn } from '../src/world/terrain.js';

const here = dirname(fileURLToPath(import.meta.url));

function parseArgs(argv) {
  const args = { out: resolve(here, '../../docs/screenshots'), width: 960, height: 540, dist: 6, seed: 1337 };
  for (let i = 2; i < argv.length; i++) {
    const key = argv[i];
    const value = argv[i + 1];
    if (key === '--out') { args.out = resolve(value); i++; }
    else if (key === '--width') { args.width = Number(value); i++; }
    else if (key === '--height') { args.height = Number(value); i++; }
    else if (key === '--dist') { args.dist = Number(value); i++; }
    else if (key === '--seed') { args.seed = Number(value); i++; }
  }
  return args;
}

const args = parseArgs(process.argv);
const atlas = buildAtlas();
const spawn = findSpawn(args.seed);
const world = new VoxelWorld({ seed: args.seed, renderDistance: args.dist, atlas });
world.lastCenter = [Math.floor(spawn.x / CHUNK_SIZE), Math.floor(spawn.z / CHUNK_SIZE)];
world.buildAll(args.dist);

// Highest ground around the spawn so the camera never sits inside a canopy.
let peak = world.surfaceHeight(spawn.x, spawn.z);
for (let dz = -10; dz <= 10; dz += 2) {
  for (let dx = -10; dx <= 10; dx += 2) {
    peak = Math.max(peak, world.surfaceHeight(spawn.x + dx, spawn.z + dz));
  }
}
const eye = { x: spawn.x + 9.5, y: peak + 9, z: spawn.z + 9.5 };
const dx = spawn.x - eye.x;
const dz = spawn.z - eye.z;
const camera = {
  ...eye,
  yaw: Math.atan2(-dx, -dz),
  pitch: -0.34,
  fov: (72 * Math.PI) / 180,
};
const surface = world.surfaceHeight(spawn.x, spawn.z);
const fog = { fogStart: args.dist * CHUNK_SIZE * 0.8, fogEnd: args.dist * CHUNK_SIZE * 1.45 };

const renderer = new SoftwareRenderer(args.width, args.height);
const scene = { chunks: world.sceneChunks(args.dist), atlas };
const stats = renderer.render(scene, camera, fog);

mkdirSync(args.out, { recursive: true });
const shots = [
  ['terrain.png', camera],
  ['terrain-low.png', { ...camera, y: Math.max(surface + 2.6, SEA_LEVEL + 3), pitch: -0.06 }],
  ['terrain-air.png', { ...camera, y: camera.y + 26, pitch: -0.45 }],
];

for (const [name, cam] of shots) {
  renderer.render(scene, cam, fog);
  const png = encodePNG(renderer.width, renderer.height, renderer.color);
  const file = join(args.out, name);
  writeFileSync(file, png);
  console.log(`${file}  ${renderer.width}x${renderer.height}  hash=${hashPixels(renderer.color).toString(16)}  ${(png.length / 1024).toFixed(1)} KiB`);
}

const worldStats = world.stats();
console.log('\nRender stats:', stats);
console.log('World stats:', worldStats);
