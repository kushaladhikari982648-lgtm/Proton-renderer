// Deterministic terrain generation: continents, oceans, hills, mountains,
// biomes, caves and trees.

import { fbm2, fbm3, randColumn, rand3, mix32 } from './noise.js';
import {
  AIR, STONE, DIRT, GRASS, SAND, WATER, LOG, LEAVES, SNOW, GRAVEL,
} from './blocks.js';

export const CHUNK_SIZE = 16;
export const WORLD_HEIGHT = 96;
export const SEA_LEVEL = 34;
export const CHUNK_VOLUME = CHUNK_SIZE * CHUNK_SIZE * WORLD_HEIGHT;

export function blockIndex(lx, y, lz) {
  return (y * CHUNK_SIZE + lz) * CHUNK_SIZE + lx;
}

function smoothstep(edge0, edge1, x) {
  let t = (x - edge0) / (edge1 - edge0);
  if (t < 0) t = 0; else if (t > 1) t = 1;
  return t * t * (3 - 2 * t);
}

/**
 * Surface height and biome for a world column.
 *
 * Continent noise decides land versus ocean, a second octave adds hills and a
 * ridged field adds mountain ranges inland. Temperature/humidity pick biomes.
 */
export function columnInfo(wx, wz, seed) {
  const continent = fbm2(wx * 0.0022, wz * 0.0022, seed ^ 0x1b56c4e9, 4);
  const hills = fbm2(wx * 0.014, wz * 0.014, seed ^ 0x5bd1e995, 4);
  const ridge = fbm2(wx * 0.0062, wz * 0.0062, seed ^ 0x68e31da4, 3);
  const detail = fbm2(wx * 0.075, wz * 0.075, seed ^ 0x1863d1a5, 2);

  // Calibrated against a 520x520 sample so the map is roughly 35% ocean,
  // 15% mountain and the rest rolling land.
  const landness = smoothstep(0.26, 0.36, continent);
  const shelf = smoothstep(0.2, 0.32, continent);
  const mountain = smoothstep(0.6, 0.76, ridge) * landness;

  let h = 14 + shelf * 12 + landness * 20;
  h += (hills - 0.5) * 12 * (0.3 + landness);
  h += mountain * 26;
  h += (detail - 0.5) * 2.5;

  const temperature = fbm2(wx * 0.0031, wz * 0.0031, seed ^ 0x27d4eb2f, 3);
  const humidity = fbm2(wx * 0.0043, wz * 0.0043, seed ^ 0x165667b1, 3);

  const height = Math.max(2, Math.min(WORLD_HEIGHT - 8, Math.round(h)));

  let biome;
  if (height <= SEA_LEVEL + 2) biome = 'coast';
  else if (height >= 68) biome = 'mountain';
  else if (temperature > 0.6 && humidity < 0.46) biome = 'desert';
  else if (temperature < 0.34) biome = 'snowy';
  else if (humidity > 0.55) biome = 'forest';
  else biome = 'plains';

  return { height, biome, temperature, humidity };
}

/** True when a cave should be carved at this world position. */
export function isCave(wx, y, wz, seed) {
  if (y < 2 || y > 62) return false;
  const a = fbm3(wx * 0.035, y * 0.06, wz * 0.035, seed ^ 0x0b8789b1, 2);
  const b = fbm3(wx * 0.035 + 91.7, y * 0.06, wz * 0.035 + 47.3, seed ^ 0x2b3c4d5e, 2);
  return Math.abs(a - 0.5) < 0.030 && Math.abs(b - 0.5) < 0.030;
}

/** Top and filler block for a biome/height combination. */
export function surfaceBlocks(biome, height) {
  if (height <= SEA_LEVEL - 5) return { top: GRAVEL, filler: STONE };
  if (height <= SEA_LEVEL + 2) return { top: SAND, filler: SAND };
  if (biome === 'desert') return { top: SAND, filler: SAND };
  if (biome === 'mountain') return height > 76 ? { top: SNOW, filler: STONE } : { top: STONE, filler: STONE };
  if (biome === 'snowy') return { top: SNOW, filler: DIRT };
  return { top: GRASS, filler: DIRT };
}

/**
 * Generate the block array for one chunk.
 * @returns {{blocks: Uint8Array, heightMap: Int16Array, biome: string}}
 */
export function generateChunk(cx, cz, seed, options = {}) {
  const { caves = false, trees = true } = options;
  const blocks = new Uint8Array(CHUNK_VOLUME);
  const heightMap = new Int16Array(CHUNK_SIZE * CHUNK_SIZE);
  const baseX = cx * CHUNK_SIZE;
  const baseZ = cz * CHUNK_SIZE;
  const biomeCounts = new Map();

  for (let lz = 0; lz < CHUNK_SIZE; lz++) {
    for (let lx = 0; lx < CHUNK_SIZE; lx++) {
      const wx = baseX + lx;
      const wz = baseZ + lz;
      const { height, biome } = columnInfo(wx, wz, seed);
      heightMap[lz * CHUNK_SIZE + lx] = height;
      biomeCounts.set(biome, (biomeCounts.get(biome) ?? 0) + 1);

      const { top, filler } = surfaceBlocks(biome, height);

      for (let y = 0; y <= height; y++) {
        let id;
        if (y === height) id = top;
        else if (y >= height - 3) id = filler;
        else id = STONE;

        if (caves && y < height - 1 && isCave(wx, y, wz, seed)) id = AIR;
        if (id !== AIR) blocks[blockIndex(lx, y, lz)] = id;
      }

      // Keep the bottom of the world sealed so caves never open into the void.
      if (blocks[blockIndex(lx, 0, lz)] === AIR) blocks[blockIndex(lx, 0, lz)] = STONE;

      for (let y = height + 1; y <= SEA_LEVEL; y++) {
        blocks[blockIndex(lx, y, lz)] = WATER;
      }
    }
  }

  if (trees) placeTrees(blocks, cx, cz, seed);

  let biome = 'plains';
  let best = -1;
  for (const [name, count] of biomeCounts) {
    if (count > best) { best = count; biome = name; }
  }
  return { blocks, heightMap, biome };
}

/** True when a tree trunk stands at this world column. */
export function treeAt(wx, wz, seed) {
  const { biome, height } = columnInfo(wx, wz, seed);
  const density = biome === 'forest' ? 0.024 : biome === 'plains' ? 0.008 : 0;
  if (density === 0) return false;
  if (height <= SEA_LEVEL + 1 || height > 74) return false;
  return randColumn(wx, wz, seed) < density;
}

/**
 * Trees are considered for a 3-block margin around the chunk so canopies that
 * cross a chunk border are complete from both sides; only cells inside this
 * chunk are written.
 */
function placeTrees(blocks, cx, cz, seed) {
  const baseX = cx * CHUNK_SIZE;
  const baseZ = cz * CHUNK_SIZE;
  const setLocal = (wx, y, wz, id, overwrite) => {
    const lx = wx - baseX;
    const lz = wz - baseZ;
    if (lx < 0 || lx >= CHUNK_SIZE || lz < 0 || lz >= CHUNK_SIZE) return;
    if (y < 0 || y >= WORLD_HEIGHT) return;
    const i = blockIndex(lx, y, lz);
    if (!overwrite && blocks[i] !== AIR) return;
    blocks[i] = id;
  };

  for (let dz = -3; dz < CHUNK_SIZE + 3; dz++) {
    for (let dx = -3; dx < CHUNK_SIZE + 3; dx++) {
      const wx = baseX + dx;
      const wz = baseZ + dz;
      if (!treeAt(wx, wz, seed)) continue;

      const { height } = columnInfo(wx, wz, seed);
      const trunkHeight = 4 + Math.floor(rand3(wx, 7, wz, mix32(seed)) * 3);
      const canopyY = height + trunkHeight - 1;

      for (let y = height + 1; y <= height + trunkHeight; y++) setLocal(wx, y, wz, LOG, true);

      // Spherical canopy: trim cells outside a radius so trees read as round
      // rather than as stacked cubes.
      // Each canopy layer is a disc: radius 2 in the middle bands and radius 1 at
      // the top and bottom. The centre column is always filled so the top of the
      // trunk is never exposed, and corners are trimmed for a rounded silhouette.
      for (let dy = -2; dy <= 2; dy++) {
        const radius = Math.abs(dy) === 2 ? 1 : 2;
        const limit = radius * radius + 0.5;
        for (let ddz = -radius; ddz <= radius; ddz++) {
          for (let ddx = -radius; ddx <= radius; ddx++) {
            if (ddx === 0 && ddz === 0 && dy < 1) continue; // keep the trunk visible
            if (ddx * ddx + ddz * ddz > limit) continue;
            if (Math.abs(ddx) === radius && Math.abs(ddz) === radius
              && rand3(wx + ddx, canopyY + dy, wz + ddz, seed) < 0.4) continue;
            setLocal(wx + ddx, canopyY + dy, wz + ddz, LEAVES, false);
          }
        }
      }
      setLocal(wx, height, wz, DIRT, true);
    }
  }
}

/**
 * Pick a pleasant starting position: dry land near water, preferring forests.
 * Deterministic for a given seed.
 */
export function findSpawn(seed, options = {}) {
  const { radius = 96, step = 4 } = options;
  let best = null;
  for (let dz = -radius; dz <= radius; dz += step) {
    for (let dx = -radius; dx <= radius; dx += step) {
      const { height, biome } = columnInfo(dx, dz, seed);
      if (height <= SEA_LEVEL + 2 || height > 70) continue;
      let nearWater = false;
      for (const [ox, oz] of [[20, 0], [-20, 0], [0, 20], [0, -20], [28, 28], [-28, -28]]) {
        if (columnInfo(dx + ox, dz + oz, seed).height <= SEA_LEVEL) { nearWater = true; break; }
      }
      const biomeScore = biome === 'forest' ? 8 : biome === 'plains' ? 6 : 2;
      const score = (nearWater ? 20 : 0) + biomeScore - Math.hypot(dx, dz) * 0.05;
      if (!best || score > best.score) best = { x: dx, z: dz, height, biome, score };
    }
  }
  if (best) return best;
  return { x: 0, z: 0, height: columnInfo(0, 0, seed).height, biome: 'plains', score: 0 };
}

/** Rough biome naming used by HUD/telemetry. */
export function biomeName(height) {
  if (height <= SEA_LEVEL + 1) return 'shore';
  if (height > 74) return 'mountain';
  if (height > 58) return 'hills';
  return 'plains';
}
