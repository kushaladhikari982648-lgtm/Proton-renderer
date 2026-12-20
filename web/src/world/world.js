// Streaming voxel world: chunk storage, generation/meshing budgets, block edits,
// and picking.

import { AIR, isOpaque } from './blocks.js';
import { CHUNK_SIZE, WORLD_HEIGHT, blockIndex, generateChunk } from './terrain.js';
import { meshChunk, defaultAtlas } from '../render/mesher.js';

const NEIGHBOUR_OFFSETS = [
  [-1, -1], [0, -1], [1, -1],
  [-1, 0], [1, 0],
  [-1, 1], [0, 1], [1, 1],
];

export class VoxelWorld {
  constructor(options = {}) {
    const {
      seed = 1337,
      renderDistance = 5,
      caves = false,
      trees = true,
      atlas = defaultAtlas(),
      greedy = true,
      ambientOcclusion = true,
    } = options;
    this.seed = seed | 0;
    this.renderDistance = renderDistance;
    this.caves = caves;
    this.trees = trees;
    this.atlas = atlas;
    this.greedy = greedy;
    this.ambientOcclusion = ambientOcclusion;
    this.chunks = new Map();
    this.generationCount = 0;
    this.meshCount = 0;
    this.lastCenter = null;
  }

  /**
   * Numeric chunk key. Integer keys avoid allocating a string for every block
   * lookup during meshing; the range is safe for |coordinate| < ~900k chunks.
   */
  static key(cx, cz) {
    return cx * 4194304 + cz;
  }

  chunkAt(cx, cz) {
    return this.chunks.get(VoxelWorld.key(cx, cz));
  }

  /** Create the terrain data for a chunk if it does not exist yet. */
  ensureChunk(cx, cz) {
    const key = VoxelWorld.key(cx, cz);
    let chunk = this.chunks.get(key);
    if (chunk) return chunk;
    const generated = generateChunk(cx, cz, this.seed, { caves: this.caves, trees: this.trees });
    chunk = {
      cx,
      cz,
      data: generated.blocks,
      heights: generated.heightMap,
      biome: generated.biome,
      mesh: null,
      dirty: true,
      maxY: maxHeight(generated.heightMap),
      revision: 0,
    };
    this.chunks.set(key, chunk);
    this.generationCount++;
    return chunk;
  }

  getBlock(wx, wy, wz) {
    if (wy < 0 || wy >= WORLD_HEIGHT) return AIR;
    // CHUNK_SIZE is a power of two, so shifts give floor division for negatives.
    const cx = wx >> 4;
    const cz = wz >> 4;
    // Meshing walks one chunk at a time, so a single-entry cache removes almost
    // every map lookup from the hot path.
    const cached = this._cachedChunk;
    let data;
    if (cached !== undefined && cached.cx === cx && cached.cz === cz) {
      data = cached.data;
    } else {
      const chunk = this.chunks.get(cx * 4194304 + cz);
      if (!chunk) return AIR;
      this._cachedChunk = chunk;
      data = chunk.data;
    }
    return data[((wy * CHUNK_SIZE) + (wz - (cz << 4))) * CHUNK_SIZE + (wx - (cx << 4))];
  }

  /** Drop the single-entry chunk cache (call after structural changes). */
  invalidateBlockCache() {
    this._cachedChunk = undefined;
  }

  /** Write a block and mark the affected chunk(s) for remeshing. */
  setBlock(wx, wy, wz, id) {
    if (wy < 0 || wy >= WORLD_HEIGHT) return false;
    const cx = wx >> 4;
    const cz = wz >> 4;
    const chunk = this.chunks.get(cx * 4194304 + cz);
    if (!chunk) return false;
    const lx = wx - cx * CHUNK_SIZE;
    const lz = wz - cz * CHUNK_SIZE;
    chunk.data[blockIndex(lx, wy, lz)] = id;
    this._cachedChunk = chunk;
    chunk.revision++;
    chunk.dirty = true;
    if (wy + 1 > chunk.maxY) chunk.maxY = Math.min(WORLD_HEIGHT - 1, wy + 1);

    // Neighbouring chunks need a remesh when the edited block touches a border,
    // because their face culling and AO depend on this block.
    const borderX = lx === 0 ? -1 : lx === CHUNK_SIZE - 1 ? 1 : 0;
    const borderZ = lz === 0 ? -1 : lz === CHUNK_SIZE - 1 ? 1 : 0;
    for (const [dx, dz] of [[borderX, 0], [0, borderZ], [borderX, borderZ]]) {
      if (dx === 0 && dz === 0) continue;
      const neighbour = this.chunks.get(VoxelWorld.key(cx + dx, cz + dz));
      if (neighbour) {
        neighbour.revision++;
        neighbour.dirty = true;
      }
    }
    return true;
  }

  /** Voxel DDA raycast. Returns the first solid block hit and the face normal. */
  raycast(origin, direction, maxDistance = 8) {
    const len = Math.hypot(direction[0], direction[1], direction[2]) || 1;
    const dx = direction[0] / len, dy = direction[1] / len, dz = direction[2] / len;
    let x = Math.floor(origin[0]), y = Math.floor(origin[1]), z = Math.floor(origin[2]);
    const stepX = Math.sign(dx), stepY = Math.sign(dy), stepZ = Math.sign(dz);
    const tDeltaX = dx === 0 ? Infinity : Math.abs(1 / dx);
    const tDeltaY = dy === 0 ? Infinity : Math.abs(1 / dy);
    const tDeltaZ = dz === 0 ? Infinity : Math.abs(1 / dz);
    let tMaxX = dx === 0 ? Infinity : ((stepX > 0 ? x + 1 - origin[0] : origin[0] - x) * tDeltaX);
    let tMaxY = dy === 0 ? Infinity : ((stepY > 0 ? y + 1 - origin[1] : origin[1] - y) * tDeltaY);
    let tMaxZ = dz === 0 ? Infinity : ((stepZ > 0 ? z + 1 - origin[2] : origin[2] - z) * tDeltaZ);
    let normal = [0, 0, 0];
    let t = 0;

    while (t <= maxDistance) {
      const id = this.getBlock(x, y, z);
      if (id !== AIR && isOpaque(id)) {
        return { x, y, z, id, normal, distance: t };
      }
      if (tMaxX < tMaxY && tMaxX < tMaxZ) {
        x += stepX; t = tMaxX; tMaxX += tDeltaX; normal = [-stepX, 0, 0];
      } else if (tMaxY < tMaxZ) {
        y += stepY; t = tMaxY; tMaxY += tDeltaY; normal = [0, -stepY, 0];
      } else {
        z += stepZ; t = tMaxZ; tMaxZ += tDeltaZ; normal = [0, 0, -stepZ];
      }
    }
    return null;
  }

  /** True when every neighbour needed for correct culling/AO has data. */
  neighboursReady(cx, cz) {
    for (const [dx, dz] of NEIGHBOUR_OFFSETS) {
      if (!this.chunkAt(cx + dx, cz + dz)) return false;
    }
    return true;
  }

  /** Remesh a chunk immediately (synchronous). */
  meshChunkNow(cx, cz) {
    const chunk = this.chunkAt(cx, cz);
    if (!chunk) return false;
    const sample = (wx, wy, wz) => this.getBlock(wx, wy, wz);
    chunk.mesh = meshChunk(sample, cx, cz, {
      greedy: this.greedy,
      ambientOcclusion: this.ambientOcclusion,
      atlas: this.atlas,
      yMin: 0,
      yMax: Math.min(WORLD_HEIGHT - 1, chunk.maxY + 2),
    });
    chunk.dirty = false;
    this.meshCount++;
    return true;
  }

  /**
   * Incrementally generate, mesh and unload chunks around a player position.
   * Budgets bound the work per call so a frame stays responsive.
   */
  update(px, pz, options = {}) {
    const {
      generationBudget = 2,
      meshBudget = 2,
      maxMs = Infinity,
      renderDistance = this.renderDistance,
    } = options;
    const started = performance.now();

    const pcx = Math.floor(px / CHUNK_SIZE);
    const pcz = Math.floor(pz / CHUNK_SIZE);
    this.lastCenter = [pcx, pcz];

    // Coordinates in load order: nearest first so the visible area fills in.
    const wanted = [];
    for (let dz = -renderDistance - 1; dz <= renderDistance + 1; dz++) {
      for (let dx = -renderDistance - 1; dx <= renderDistance + 1; dx++) {
        const d2 = dx * dx + dz * dz;
        if (d2 > (renderDistance + 1) * (renderDistance + 1)) continue;
        wanted.push([pcx + dx, pcz + dz, d2]);
      }
    }
    wanted.sort((a, b) => a[2] - b[2]);

    let generated = 0;
    for (const [cx, cz, d2] of wanted) {
      if (generated >= generationBudget) break;
      if (generated > 0 && performance.now() - started > maxMs) break;
      if (this.chunkAt(cx, cz)) continue;
      this.ensureChunk(cx, cz);
      generated++;
      void d2;
    }

    let meshed = 0;
    for (const [cx, cz, d2] of wanted) {
      if (meshed >= meshBudget) break;
      if (meshed > 0 && performance.now() - started > maxMs) break;
      if (d2 > renderDistance * renderDistance) continue;
      const chunk = this.chunkAt(cx, cz);
      if (!chunk || !chunk.dirty) continue;
      if (!this.neighboursReady(cx, cz)) continue;
      this.meshChunkNow(cx, cz);
      meshed++;
    }

    // Unload chunks that fell outside the retention radius.
    const keep = (renderDistance + 2) * (renderDistance + 2);
    let unloaded = 0;
    for (const [key, chunk] of this.chunks) {
      const dx = chunk.cx - pcx;
      const dz = chunk.cz - pcz;
      if (dx * dx + dz * dz > keep) {
        this.chunks.delete(key);
        unloaded++;
      }
    }
    if (unloaded > 0) this.invalidateBlockCache();

    return { generated, meshed };
  }

  /** Force a remesh of every loaded chunk (after changing meshing options). */
  markAllDirty() {
    for (const chunk of this.chunks.values()) chunk.dirty = true;
  }

  /** Build everything within the render distance synchronously (tests, screenshots). */
  buildAll(renderDistance = this.renderDistance) {
    const center = this.lastCenter ?? [0, 0];
    const R = renderDistance;
    for (let dz = -R - 1; dz <= R + 1; dz++) {
      for (let dx = -R - 1; dx <= R + 1; dx++) {
        this.ensureChunk(center[0] + dx, center[1] + dz);
      }
    }
    for (let dz = -R; dz <= R; dz++) {
      for (let dx = -R; dx <= R; dx++) {
        if (dx * dx + dz * dz > R * R) continue;
        this.meshChunkNow(center[0] + dx, center[1] + dz);
      }
    }
    return this;
  }

  /** Chunk list for the renderer, limited to the currently meshed radius. */
  sceneChunks(renderDistance = this.renderDistance) {
    const center = this.lastCenter ?? [0, 0];
    const out = [];
    const R2 = renderDistance * renderDistance;
    for (const chunk of this.chunks.values()) {
      if (!chunk.mesh) continue;
      const dx = chunk.cx - center[0];
      const dz = chunk.cz - center[1];
      if (dx * dx + dz * dz > R2) continue;
      out.push({ cx: chunk.cx, cz: chunk.cz, mesh: chunk.mesh });
    }
    return out;
  }

  stats() {
    let meshed = 0;
    let quads = 0;
    let waterQuads = 0;
    for (const chunk of this.chunks.values()) {
      if (!chunk.mesh) continue;
      meshed++;
      quads += chunk.mesh.opaque.quadCount;
      waterQuads += chunk.mesh.transparent.quadCount;
    }
    return {
      chunksLoaded: this.chunks.size,
      chunksMeshed: meshed,
      quads,
      waterQuads,
      triangles: (quads + waterQuads) * 2,
      generated: this.generationCount,
      meshesBuilt: this.meshCount,
    };
  }

  /** Highest solid block at a column, or -1 when the chunk is not loaded. */
  surfaceHeight(wx, wz) {
    for (let y = WORLD_HEIGHT - 1; y >= 0; y--) {
      const id = this.getBlock(wx, y, wz);
      if (id !== AIR && isOpaque(id)) return y;
    }
    return -1;
  }
}

function maxHeight(heightMap) {
  let max = 0;
  for (let i = 0; i < heightMap.length; i++) if (heightMap[i] > max) max = heightMap[i];
  // Trees add up to 7 blocks above the surface.
  return Math.min(WORLD_HEIGHT - 1, max + 7);
}
