// Chunk meshing.
//
// Produces indexed triangles with per-vertex light (face shade × ambient
// occlusion) and tile-space texture coordinates. Coplanar, same-block quads can
// optionally be merged (greedy meshing) when their four AO values also match,
// which is the usual way to keep AO correct while merging.
//
// Vertex layout (stride 7): x, y, z, u, v, tile, light
//   u,v    tile-local coordinates in [0..n]; the rasterizer takes the
//          fractional part, so a merged quad still repeats the tile n times.
//   tile   atlas tile index (constant per quad).

import {
  AIR, FACE_SHADE, tileFor, hidesFace, occludes, isTransparent,
} from '../world/blocks.js';
import { CHUNK_SIZE, WORLD_HEIGHT } from '../world/terrain.js';
import { buildAtlas } from './atlas.js';

export const VERTEX_STRIDE = 7;

// u = (axis + 1) % 3, v = (axis + 2) % 3 for each face index 0..5 (+X,-X,+Y,-Y,+Z,-Z).
const AXIS_U = [1, 1, 2, 2, 0, 0];
const AXIS_V = [2, 2, 0, 0, 1, 1];
const FACE_AXIS = [0, 0, 1, 1, 2, 2];

// Corner order in (u,v) space: (0,0), (1,0), (1,1), (0,1).
const CORNER_U = [0, 1, 1, 0];
const CORNER_V = [0, 0, 1, 1];

const AO_FACTORS = [1.0, 0.78, 0.6, 0.45];

class Growable {
  constructor(Type, initial = 4096) {
    this.Type = Type;
    this.array = new Type(initial);
    this.length = 0;
  }
  push(...values) {
    this.ensure(values.length);
    this.array.set(values, this.length);
    this.length += values.length;
  }
  ensure(extra) {
    if (this.length + extra <= this.array.length) return;
    let size = this.array.length * 2;
    while (size < this.length + extra) size *= 2;
    const next = new this.Type(size);
    next.set(this.array.subarray(0, this.length));
    this.array = next;
  }
  result() {
    return this.array.slice(0, this.length);
  }
  get count() {
    return this.length;
  }
}

class MeshBuilder {
  constructor() {
    this.vertices = new Growable(Float32Array, 8192);
    this.indices = new Growable(Uint32Array, 8192);
    this.quadFaces = new Growable(Uint8Array, 1024);
    this.quadPlanes = new Growable(Float32Array, 1024);
    this.quads = 0;
  }
  get vertexCount() {
    return this.vertices.count / VERTEX_STRIDE;
  }
  get quadCount() {
    return this.quads;
  }
  finish() {
    return {
      vertices: this.vertices.result(),
      indices: this.indices.result(),
      // Per-quad metadata lets the rasterizer reject back-facing quads with one
      // comparison instead of projecting and testing every triangle.
      quadFaces: this.quadFaces.result(),
      quadPlanes: this.quadPlanes.result(),
      vertexCount: this.vertexCount,
      indexCount: this.indices.count,
      quadCount: this.quads,
    };
  }
}

let cachedAtlas = null;
export function defaultAtlas() {
  if (!cachedAtlas) cachedAtlas = buildAtlas();
  return cachedAtlas;
}

/** Reusable scratch buffers keyed by capacity so repeated meshing does not churn. */
const scratch = {
  id: new Int32Array(0),
  flag: new Uint8Array(0),
  ao: new Uint8Array(0),
  ensure(cells) {
    if (this.id.length >= cells) return;
    let size = Math.max(cells, 1024);
    this.id = new Int32Array(size);
    this.flag = new Uint8Array(size);
    this.ao = new Uint8Array(size * 4);
  },
};

/**
 * Build a chunk mesh.
 *
 * @param {(wx:number, wy:number, wz:number) => number} sample block sampler (world coordinates)
 * @param {number} cx chunk X
 * @param {number} cz chunk Z
 * @param {object} [options]
 * @param {boolean} [options.greedy] merge coplanar quads (default true)
 * @param {boolean} [options.ambientOcclusion] per-vertex AO (default true)
 * @param {{width:number,height:number,data:Uint8ClampedArray,tileUV:Map}} [options.atlas]
 * @param {number} [options.yMin] lowest Y to consider (default 0)
 * @param {number} [options.yMax] highest Y to consider (default WORLD_HEIGHT-1)
 */
export function meshChunk(sample, cx, cz, options = {}) {
  const {
    greedy = true,
    ambientOcclusion = true,
    atlas = defaultAtlas(),
    yMin = 0,
    yMax = WORLD_HEIGHT - 1,
  } = options;

  const opaque = new MeshBuilder();
  const transparent = new MeshBuilder();
  const baseX = cx * CHUNK_SIZE;
  const baseZ = cz * CHUNK_SIZE;

  const at = (x, y, z) => (y < 0 || y >= WORLD_HEIGHT ? AIR : sample(baseX + x, y, baseZ + z));

  for (let face = 0; face < 6; face++) {
    const axis = FACE_AXIS[face];
    const positive = (face & 1) === 0;
    const u = AXIS_U[face];
    const v = AXIS_V[face];
    const du = u === 1 ? WORLD_HEIGHT : CHUNK_SIZE;
    const dv = v === 1 ? WORLD_HEIGHT : CHUNK_SIZE;
    const layers = axis === 1 ? WORLD_HEIGHT : CHUNK_SIZE;
    const shade = FACE_SHADE[face];

    for (let layer = 0; layer < layers; layer++) {
      if (axis === 1 && (layer < yMin || layer > yMax)) continue;
      scratch.ensure(du * dv);
      const { id, flag, ao } = scratch;
      let any = false;

      const pos = [0, 0, 0];
      for (let jj = 0; jj < dv; jj++) {
        for (let ii = 0; ii < du; ii++) {
          const cell = jj * du + ii;
          id[cell] = 0;
          flag[cell] = 0;
          ao[cell * 4] = 0; ao[cell * 4 + 1] = 0; ao[cell * 4 + 2] = 0; ao[cell * 4 + 3] = 0;

          pos[axis] = layer;
          pos[u] = ii;
          pos[v] = jj;
          if (pos[1] < yMin || pos[1] > yMax) continue;

          const here = at(pos[0], pos[1], pos[2]);
          if (here === AIR) continue;

          const nx = pos[0] + (axis === 0 ? (positive ? 1 : -1) : 0);
          const ny = pos[1] + (axis === 1 ? (positive ? 1 : -1) : 0);
          const nz = pos[2] + (axis === 2 ? (positive ? 1 : -1) : 0);
          const neighbour = at(nx, ny, nz);
          if (hidesFace(neighbour, here)) continue;

          id[cell] = here;
          flag[cell] = isTransparent(here) ? 2 : 1;
          any = true;

          if (ambientOcclusion) {
            for (let corner = 0; corner < 4; corner++) {
              const duSign = CORNER_U[corner] ? 1 : -1;
              const dvSign = CORNER_V[corner] ? 1 : -1;
              const su = [0, 0, 0], sv = [0, 0, 0];
              su[u] = duSign; sv[v] = dvSign;
              const side1 = occludes(at(nx + su[0], ny + su[1], nz + su[2])) ? 1 : 0;
              const side2 = occludes(at(nx + sv[0], ny + sv[1], nz + sv[2])) ? 1 : 0;
              const cornerBlock = occludes(at(
                nx + su[0] + sv[0],
                ny + su[1] + sv[1],
                nz + su[2] + sv[2],
              )) ? 1 : 0;
              const level = side1 && side2 ? 3 : side1 + side2 + cornerBlock;
              ao[cell * 4 + corner] = level;
            }
          }
        }
      }
      if (!any) continue;
      mergeAndEmit({
        du, dv, layer, axis, positive, u, v, shade, atlas, greedy,
        opaque, transparent, ambientOcclusion,
      });
    }
  }

  return { opaque: opaque.finish(), transparent: transparent.finish() };
}

function mergeAndEmit(ctx) {
  const { du, dv, greedy, opaque, transparent } = ctx;
  const { id, flag, ao } = scratch;

  for (let jj = 0; jj < dv; jj++) {
    for (let ii = 0; ii < du;) {
      const cell = jj * du + ii;
      if (!flag[cell]) { ii++; continue; }

      let width = 1;
      if (greedy) {
        while (ii + width < du) {
          const next = cell + width;
          if (!flag[next] || id[next] !== id[cell] || flag[next] !== flag[cell]) break;
          if (!sameAo(ao, next, cell)) break;
          width++;
        }
      }

      let height = 1;
      if (greedy) {
        grow: while (jj + height < dv) {
          const rowBase = (jj + height) * du + ii;
          for (let k = 0; k < width; k++) {
            const next = rowBase + k;
            if (!flag[next] || id[next] !== id[cell] || flag[next] !== flag[cell]) break grow;
            if (!sameAo(ao, next, cell)) break grow;
          }
          height++;
        }
      }

      emitQuad(ctx, cell, ii, jj, width, height, flag[cell] === 2 ? transparent : opaque);

      for (let h = 0; h < height; h++) {
        const rowBase = (jj + h) * du + ii;
        for (let w = 0; w < width; w++) flag[rowBase + w] = 0;
      }
      ii += width;
    }
  }
}

function sameAo(ao, a, b) {
  const ba = b * 4, aa = a * 4;
  return ao[ba] === ao[aa] && ao[ba + 1] === ao[aa + 1] && ao[ba + 2] === ao[aa + 2] && ao[ba + 3] === ao[aa + 3];
}

function emitQuad(ctx, cell, i, j, width, height, builder) {
  const { axis, positive, u, v, shade, atlas } = ctx;
  const { ao } = scratch;
  const blockId = scratch.id[cell];
  const tileName = tileFor(blockId, faceIndexOf(axis, positive));
  const rect = atlas.tileUV.get(tileName) ?? atlas.tileUV.get('debug');
  const tileIndex = rect ? rect.index : 0;

  const base = builder.vertexCount;
  const corners = [
    [i, j],
    [i + width, j],
    [i + width, j + height],
    [i, j + height],
  ];
  const tileUVs = [[0, 0], [width, 0], [width, height], [0, height]];

  for (let corner = 0; corner < 4; corner++) {
    const pos = [0, 0, 0];
    pos[axis] = ctx.layer + (positive ? 1 : 0);
    pos[u] = corners[corner][0];
    pos[v] = corners[corner][1];
    const level = ctx.ambientOcclusion ? ao[cell * 4 + corner] : 0;
    builder.vertices.push(
      pos[0], pos[1], pos[2],
      tileUVs[corner][0], tileUVs[corner][1],
      tileIndex + 0.5,
      shade * AO_FACTORS[level],
    );
  }
  void AO_FACTORS;

  if (positive) {
    builder.indices.push(base, base + 1, base + 2, base, base + 2, base + 3);
  } else {
    builder.indices.push(base, base + 2, base + 1, base, base + 3, base + 2);
  }
  builder.quadFaces.push(faceIndexOf(axis, positive));
  builder.quadPlanes.push(ctx.layer + (positive ? 1 : 0));
  builder.quads++;
}

/** Face index from axis and direction (matches blocks.js FACE_* constants). */
export function faceIndexOf(axis, positive) {
  return axis * 2 + (positive ? 0 : 1);
}

/** Number of quads a single isolated block produces (6 faces). */
export const ISOLATED_BLOCK_QUADS = 6;
