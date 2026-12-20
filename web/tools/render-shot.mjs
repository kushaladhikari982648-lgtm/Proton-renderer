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
import { AIR } from '../src/world/blocks.js';
import { CHUNK_SIZE, SEA_LEVEL, findSpawn, columnInfo } from '../src/world/terrain.js';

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

// Eye-height shot: stand at the spawn and look toward the nearest open water, so
// the frame shows beach, forest and ocean instead of the inside of a canopy.
function yawTowardWater(x, z, seed) {
  for (let r = 8; r <= 64; r += 4) {
    for (let a = 0; a < 16; a++) {
      const angle = (a / 16) * Math.PI * 2;
      const tx = x + Math.cos(angle) * r;
      const tz = z + Math.sin(angle) * r;
      if (columnInfo(tx, tz, seed).height <= SEA_LEVEL) {
        const dx = tx - x;
        const dz = tz - z;
        return Math.atan2(-dx, -dz);
      }
    }
  }
  return 0;
}

// Standing room matters: the spawn can be under a canopy, which would fill the
// frame with leaves. Walk outwards until a column has three blocks of headroom.
function findOpenGround(cx, cz) {
  for (let r = 0; r <= 28; r++) {
    for (let dz = -r; dz <= r; dz++) {
      for (let dx = -r; dx <= r; dx++) {
        if (Math.max(Math.abs(dx), Math.abs(dz)) !== r) continue;
        const x = cx + dx;
        const z = cz + dz;
        const y = world.surfaceHeight(x, z);
        if (y <= SEA_LEVEL) continue;
        // Require headroom and no foliage in the immediate surroundings, so the
        // view is not filled by the canopy of a tree we are standing under.
        let clear = true;
        for (let ddz = -3; ddz <= 3 && clear; ddz++) {
          for (let ddx = -3; ddx <= 3 && clear; ddx++) {
            for (let k = 1; k <= 3 && clear; k++) {
              if (world.getBlock(x + ddx, y + k, z + ddz) !== AIR) clear = false;
            }
          }
        }
        if (clear) return { x, y, z };
      }
    }
  }
  return { x: cx, y: world.surfaceHeight(cx, cz), z: cz };
}

const stand = findOpenGround(spawn.x, spawn.z);
const ground = {
  x: stand.x + 0.5,
  y: stand.y + 1.7,
  z: stand.z + 0.5,
  yaw: yawTowardWater(stand.x, stand.z, args.seed),
  pitch: -0.05,
  fov: (72 * Math.PI) / 180,
};

mkdirSync(args.out, { recursive: true });
const shots = [
  ['terrain.png', camera],
  ['terrain-ground.png', ground],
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
