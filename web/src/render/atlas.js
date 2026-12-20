// Procedural texture atlas. No binary assets are required, and the output is
// byte-for-byte deterministic, which makes golden-image tests meaningful.

import { TILE_NAMES } from '../world/blocks.js';
import { rand3, mix32 } from '../world/noise.js';

export const TILE_SIZE = 16;
export const ATLAS_COLS = 4;
export const ATLAS_ROWS = 4;
export const ATLAS_WIDTH = TILE_SIZE * ATLAS_COLS;
export const ATLAS_HEIGHT = TILE_SIZE * ATLAS_ROWS;

const clampByte = (v) => (v < 0 ? 0 : v > 255 ? 255 : v | 0);

class TilePainter {
  constructor(data, tileX, tileY, seed) {
    this.data = data;
    this.ox = tileX * TILE_SIZE;
    this.oy = tileY * TILE_SIZE;
    this.seed = seed;
  }

  set(x, y, r, g, b, a = 255) {
    if (x < 0 || y < 0 || x >= TILE_SIZE || y >= TILE_SIZE) return;
    const i = ((this.oy + y) * ATLAS_WIDTH + (this.ox + x)) * 4;
    this.data[i] = clampByte(r);
    this.data[i + 1] = clampByte(g);
    this.data[i + 2] = clampByte(b);
    this.data[i + 3] = clampByte(a);
  }

  noise(x, y) {
    return rand3(x + this.ox, y + this.oy, 0x51ed, this.seed);
  }

  /** Fill with a base colour modulated by per-pixel noise. */
  fill(base, variance) {
    for (let y = 0; y < TILE_SIZE; y++) {
      for (let x = 0; x < TILE_SIZE; x++) {
        const n = (this.noise(x, y) - 0.5) * 2 * variance;
        this.set(x, y, base[0] + n, base[1] + n, base[2] + n);
      }
    }
  }

  speckle(count, color, variance = 14) {
    for (let i = 0; i < count; i++) {
      const x = Math.floor(this.noise(i * 3 + 1, 0) * TILE_SIZE);
      const y = Math.floor(this.noise(0, i * 5 + 2) * TILE_SIZE);
      const n = (this.noise(x * 7, y * 11) - 0.5) * 2 * variance;
      this.set(x, y, color[0] + n, color[1] + n, color[2] + n);
    }
  }
}

function paintStone(p) {
  p.fill([124, 124, 128], 20);
  p.speckle(18, [96, 96, 100], 12);
  p.speckle(10, [148, 148, 152], 10);
}

function paintDirt(p) {
  p.fill([134, 96, 62], 16);
  p.speckle(24, [106, 74, 48], 12);
  p.speckle(12, [158, 118, 78], 12);
}

function paintGrassTop(p) {
  p.fill([98, 158, 62], 18);
  p.speckle(26, [78, 136, 48], 12);
  p.speckle(14, [122, 184, 78], 12);
}

function paintGrassSide(p) {
  paintDirt(p);
  // A thicker, jagged grass fringe reads much better at a distance than a
  // single-pixel green line.
  for (let x = 0; x < TILE_SIZE; x++) {
    const depth = 5 + Math.floor(p.noise(x, 0) * 3);
    for (let y = 0; y < depth; y++) {
      const n = (p.noise(x, y) - 0.5) * 26;
      p.set(x, y, 98 + n, 158 + n, 62 + n);
    }
    // Sparse blades hanging below the fringe.
    if (p.noise(x, 9) < 0.35) {
      const y = 5 + Math.floor(p.noise(x, 2) * 3);
      const n = (p.noise(x, y) - 0.5) * 22;
      p.set(x, y, 92 + n, 148 + n, 58 + n);
    }
  }
}

function paintSand(p) {
  p.fill([214, 202, 145], 12);
  p.speckle(20, [190, 178, 124], 10);
}

function paintWater(p) {
  p.fill([48, 104, 190], 12);
  for (let y = 0; y < TILE_SIZE; y++) {
    if (y % 5 !== 2) continue;
    for (let x = 0; x < TILE_SIZE; x++) {
      const n = (p.noise(x, y) - 0.5) * 26;
      p.set(x, y, 74 + n, 136 + n, 214 + n);
    }
  }
}

function paintLogSide(p) {
  p.fill([104, 78, 48], 10);
  for (let x = 0; x < TILE_SIZE; x++) {
    if (p.noise(x, 3) < 0.42) {
      for (let y = 0; y < TILE_SIZE; y++) {
        const n = (p.noise(x, y) - 0.5) * 18;
        p.set(x, y, 84 + n, 60 + n, 36 + n);
      }
    }
  }
}

function paintLogTop(p) {
  p.fill([150, 116, 72], 10);
  const cx = 7.5, cy = 7.5;
  for (let y = 0; y < TILE_SIZE; y++) {
    for (let x = 0; x < TILE_SIZE; x++) {
      const d = Math.hypot(x - cx, y - cy);
      const ring = Math.sin(d * 2.1) > 0.25;
      if (ring) p.set(x, y, 118, 88, 52);
    }
  }
}

function paintLeaves(p) {
  p.fill([58, 118, 46], 22);
  p.speckle(40, [40, 92, 34], 14);
  p.speckle(18, [86, 148, 66], 14);
}

function paintSnow(p) {
  p.fill([236, 242, 248], 8);
  p.speckle(14, [216, 226, 240], 8);
}

function paintGravel(p) {
  p.fill([124, 118, 112], 18);
  p.speckle(30, [92, 86, 82], 14);
  p.speckle(20, [158, 150, 144], 12);
}

function paintCobble(p) {
  p.fill([120, 120, 124], 14);
  const cell = 4;
  for (let y = 0; y < TILE_SIZE; y++) {
    for (let x = 0; x < TILE_SIZE; x++) {
      const gx = Math.floor(x / cell), gy = Math.floor(y / cell);
      const edge = x % cell === 0 || y % cell === 0;
      if (edge) {
        p.set(x, y, 78, 78, 82);
      } else {
        const n = (p.noise(gx * 13, gy * 7) - 0.5) * 26;
        p.set(x, y, 132 + n, 132 + n, 136 + n);
      }
    }
  }
}

function paintPlanks(p) {
  p.fill([168, 132, 82], 10);
  for (let y = 0; y < TILE_SIZE; y++) {
    if (y % 4 === 0) {
      for (let x = 0; x < TILE_SIZE; x++) p.set(x, y, 120, 90, 54);
    } else if (y % 4 === 2) {
      for (let x = 0; x < TILE_SIZE; x += 7) p.set(x, y, 140, 108, 66);
    }
  }
}

function paintDebug(p) {
  for (let y = 0; y < TILE_SIZE; y++) {
    for (let x = 0; x < TILE_SIZE; x++) {
      const on = ((x >> 2) + (y >> 2)) % 2 === 0;
      p.set(x, y, on ? 240 : 24, on ? 24 : 24, on ? 240 : 24);
    }
  }
}

const PAINTERS = {
  stone: paintStone,
  dirt: paintDirt,
  grass_top: paintGrassTop,
  grass_side: paintGrassSide,
  sand: paintSand,
  water: paintWater,
  log_side: paintLogSide,
  log_top: paintLogTop,
  leaves: paintLeaves,
  snow: paintSnow,
  gravel: paintGravel,
  cobble: paintCobble,
  planks: paintPlanks,
  debug: paintDebug,
};

/** Build the RGBA8 atlas plus UV lookup for every tile name. */
export function buildAtlas(seed = 0x9e3779b9) {
  const data = new Uint8ClampedArray(ATLAS_WIDTH * ATLAS_HEIGHT * 4);
  TILE_NAMES.forEach((name, index) => {
    const tileX = index % ATLAS_COLS;
    const tileY = Math.floor(index / ATLAS_COLS);
    const painter = new TilePainter(data, tileX, tileY, mix32(seed + index * 0x9e37));
    const fn = PAINTERS[name];
    if (fn) fn(painter);
    else painter.fill([128, 0, 128], 20); // visible "missing texture" magenta
  });

  // Average colour per tile: the rasterizer blends toward it with distance,
  // which acts as a cheap mip level and removes moiré on large flat surfaces.
  const tileAverage = new Uint8Array(TILE_NAMES.length * 3);
  TILE_NAMES.forEach((name, index) => {
    const tileX = index % ATLAS_COLS;
    const tileY = Math.floor(index / ATLAS_COLS);
    let r = 0, g = 0, b = 0;
    for (let y = 0; y < TILE_SIZE; y++) {
      for (let x = 0; x < TILE_SIZE; x++) {
        const i = (((tileY * TILE_SIZE + y) * ATLAS_WIDTH) + tileX * TILE_SIZE + x) * 4;
        r += data[i]; g += data[i + 1]; b += data[i + 2];
      }
    }
    const n = TILE_SIZE * TILE_SIZE;
    tileAverage[index * 3] = Math.round(r / n);
    tileAverage[index * 3 + 1] = Math.round(g / n);
    tileAverage[index * 3 + 2] = Math.round(b / n);
  });

  const tileUV = new Map();
  TILE_NAMES.forEach((name, index) => {
    const tileX = index % ATLAS_COLS;
    const tileY = Math.floor(index / ATLAS_COLS);
    // Half-texel inset keeps nearest sampling away from tile borders.
    const insetU = 0.5 / ATLAS_WIDTH;
    const insetV = 0.5 / ATLAS_HEIGHT;
    tileUV.set(name, {
      index,
      u0: tileX / ATLAS_COLS + insetU,
      u1: (tileX + 1) / ATLAS_COLS - insetU,
      v0: tileY / ATLAS_ROWS + insetV,
      v1: (tileY + 1) / ATLAS_ROWS - insetV,
    });
  });

  return { width: ATLAS_WIDTH, height: ATLAS_HEIGHT, data, tileUV, tileAverage };
}

/** Stable 32-bit FNV-1a hash of the atlas bytes (used by golden tests). */
export function hashBytes(bytes) {
  let h = 0x811c9dc5;
  for (let i = 0; i < bytes.length; i++) {
    h ^= bytes[i];
    h = Math.imul(h, 0x01000193);
  }
  return h >>> 0;
}
