// CPU software rasterizer for the Proton voxel renderer.
//
// Deterministic, dependency-free and usable from Node (tests, golden frames) and
// from the browser (blitted to a canvas). It implements:
//   * camera-relative view/projection with a chunk-origin offset
//   * AABB frustum culling
//   * near-plane clipping in homogeneous clip space
//   * back-face culling
//   * a z-buffer with perspective-correct UV, tile and light interpolation
//   * nearest-neighbour atlas sampling, fog, sky gradient and water blending

import { Frustum } from '../math/frustum.js';
import { identity, multiply, perspective, lookAt } from '../math/mat4.js';
import { ATLAS_COLS, ATLAS_ROWS, TILE_SIZE } from './atlas.js';
import { VERTEX_STRIDE } from './mesher.js';
import { CHUNK_SIZE, WORLD_HEIGHT } from '../world/terrain.js';

const NEAR_EPSILON = 1e-4;

export const SKY_TOP = [92, 148, 224];
export const SKY_HORIZON = [196, 220, 244];
export const WATER_ALPHA = 0.72;
export const UNDERWATER_TINT = [32, 84, 148];

const now = typeof performance !== 'undefined' && performance.now
  ? () => performance.now()
  : () => Number(process.hrtime.bigint() / 1000000n) / 1;

export class SoftwareRenderer {
  constructor(width = 640, height = 360) {
    this.width = 0;
    this.height = 0;
    this.frustum = new Frustum();
    this.projection = identity(new Float32Array(16));
    this.view = identity(new Float32Array(16));
    this.viewProjection = identity(new Float32Array(16));
    this.stats = emptyStats();
    this.resize(width, height);
  }

  resize(width, height) {
    const w = Math.max(1, Math.floor(width));
    const h = Math.max(1, Math.floor(height));
    if (w === this.width && h === this.height) return;
    this.width = w;
    this.height = h;
    this.color = new Uint8ClampedArray(w * h * 4);
    this.depth = new Float32Array(w * h);
    this.screen = new Float32Array(0);
    this.clip = new Float32Array(0);
    this.appendBase = 0;
  }

  _ensureScratch(vertexCount) {
    // Four extra slots hold vertices produced by near-plane clipping.
    const n = Math.max(vertexCount + 4, 256);
    if (this.clip.length >= n * 8 && this.screen.length >= n * 8) return;
    let size = 256;
    while (size < n) size *= 2;
    this.clip = new Float32Array(size * 8);
    this.screen = new Float32Array(size * 8);
    this.inFront = new Uint8Array(size);
  }

  /**
   * Render one frame.
   * @param {object} scene  { chunks: [{cx, cz, mesh}], atlas }
   * @param {object} camera { x, y, z, yaw, pitch, fov, near, far }
   */
  render(scene, camera, options = {}) {
    const {
      fogStart = 64,
      fogEnd = 240,
      drawTransparent = true,
      cullBackfaces = true,
      underwater = false,
    } = options;

    const t0 = now();
    const origin = this._setupCamera(camera);
    this._clear(underwater);

    const stats = emptyStats();
    stats.chunksTotal = scene.chunks.length;
    const visible = [];
    for (const chunk of scene.chunks) {
      const wx = chunk.cx * CHUNK_SIZE - origin[0];
      const wz = chunk.cz * CHUNK_SIZE - origin[2];
      const minY = -origin[1];
      if (!this.frustum.intersectsAabb(wx, minY, wz, wx + CHUNK_SIZE, minY + WORLD_HEIGHT, wz + CHUNK_SIZE)) {
        stats.chunksCulled++;
        continue;
      }
      if (chunk.mesh && chunk.mesh.opaque.indexCount > 0) {
        stats.trianglesTotal += chunk.mesh.opaque.indexCount / 3;
      }
      visible.push(chunk);
    }

    const drawOpts = { fogStart, fogEnd, cullBackfaces, alpha: 1, underwater };
    for (const chunk of visible) {
      if (!chunk.mesh) continue;
      this._drawMesh(chunk.mesh.opaque, chunk.cx, chunk.cz, scene.atlas, origin, drawOpts, stats, camera);
      stats.chunksDrawn++;
    }

    if (drawTransparent) {
      const waterOpts = { fogStart, fogEnd, cullBackfaces: false, alpha: WATER_ALPHA, underwater };
      for (const chunk of visible) {
        if (!chunk.mesh || chunk.mesh.transparent.indexCount === 0) continue;
        stats.transparentTriangles += chunk.mesh.transparent.indexCount / 3;
        this._drawMesh(chunk.mesh.transparent, chunk.cx, chunk.cz, scene.atlas, origin, waterOpts, stats, camera);
      }
    }

    stats.renderMs = now() - t0;
    this.stats = stats;
    return stats;
  }

  _setupCamera(camera) {
    const aspect = this.width / this.height;
    perspective(
      this.projection,
      camera.fov ?? (70 * Math.PI) / 180,
      aspect,
      camera.near ?? 0.08,
      camera.far ?? 512,
    );

    const origin = [Math.floor(camera.x), Math.floor(camera.y), Math.floor(camera.z)];
    const eye = [camera.x - origin[0], camera.y - origin[1], camera.z - origin[2]];
    const forward = forwardVector(camera.yaw ?? 0, camera.pitch ?? 0);
    lookAt(this.view, eye, [eye[0] + forward[0], eye[1] + forward[1], eye[2] + forward[2]], [0, 1, 0]);
    multiply(this.viewProjection, this.projection, this.view);
    this.frustum.fromViewProjection(this.viewProjection);
    this.origin = origin;
    return origin;
  }

  _clear(underwater) {
    const { width, height, color, depth } = this;
    const top = underwater ? UNDERWATER_TINT : SKY_TOP;
    const horizon = underwater ? UNDERWATER_TINT : SKY_HORIZON;
    // Write packed RGBA words: ~4x fewer memory operations than per-channel writes.
    if (!this.packed || this.packed.length !== width * height) {
      this.packed = new Uint32Array(color.buffer, color.byteOffset, width * height);
    }
    const packed = this.packed;
    const littleEndian = isLittleEndian();
    for (let y = 0; y < height; y++) {
      // Zenith at the top of the frame, haze near the horizon below.
      const t = 1 - y / (height - 1 || 1);
      const r = (horizon[0] + (top[0] - horizon[0]) * t) | 0;
      const g = (horizon[1] + (top[1] - horizon[1]) * t) | 0;
      const b = (horizon[2] + (top[2] - horizon[2]) * t) | 0;
      const word = littleEndian
        ? ((255 << 24) | (b << 16) | (g << 8) | r) >>> 0
        : ((r << 24) | (g << 16) | (b << 8) | 255) >>> 0;
      const row = y * width;
      packed.fill(word, row, row + width);
    }
    depth.fill(Infinity);
    this.skyHorizon = horizon;
  }

  _drawMesh(mesh, cx, cz, atlas, origin, opts, stats, camera) {
    const indexCount = mesh.indexCount;
    if (indexCount === 0) return;
    const vertexCount = mesh.vertexCount;
    this._ensureScratch(vertexCount);
    this.appendBase = vertexCount;

    const vp = this.viewProjection;
    const m0 = vp[0], m1 = vp[1], m2 = vp[2], m3 = vp[3];
    const m4 = vp[4], m5 = vp[5], m6 = vp[6], m7 = vp[7];
    const m8 = vp[8], m9 = vp[9], m10 = vp[10], m11 = vp[11];
    const m12 = vp[12], m13 = vp[13], m14 = vp[14], m15 = vp[15];

    const offsetX = cx * CHUNK_SIZE - origin[0];
    const offsetY = -origin[1];
    const offsetZ = cz * CHUNK_SIZE - origin[2];

    const camX = camera.x - origin[0];
    const camY = camera.y - origin[1];
    const camZ = camera.z - origin[2];

    const verts = mesh.vertices;
    const clip = this.clip;
    const screen = this.screen;
    const inFront = this.inFront;
    const width = this.width;
    const height = this.height;
    const quadFaces = mesh.quadFaces;
    const quadPlanes = mesh.quadPlanes;
    const quadCount = mesh.quadCount;

    const transformVertex = (v) => {
      const base = v * VERTEX_STRIDE;
      const px = verts[base] + offsetX;
      const py = verts[base + 1] + offsetY;
      const pz = verts[base + 2] + offsetZ;
      const s = v * 8;
      const cw = m3 * px + m7 * py + m11 * pz + m15;
      clip[s] = m0 * px + m4 * py + m8 * pz + m12;
      clip[s + 1] = m1 * px + m5 * py + m9 * pz + m13;
      clip[s + 2] = m2 * px + m6 * py + m10 * pz + m14;
      clip[s + 3] = cw;
      clip[s + 4] = verts[base + 3];
      clip[s + 5] = verts[base + 4];
      clip[s + 6] = verts[base + 5];
      clip[s + 7] = verts[base + 6];
      if (cw <= NEAR_EPSILON) {
        inFront[v] = 0;
        return;
      }
      inFront[v] = 1;
      projectToScreen(clip, s, screen, s, width, height);
    };

    if (!quadFaces || quadFaces.length !== quadCount) {
      // Fallback: no per-quad metadata, transform everything and rasterize all
      // triangles (kept for meshes produced by older code paths).
      for (let v = 0; v < vertexCount; v++) transformVertex(v);
      for (let t = 0; t < indexCount; t += 3) {
        this._emitTriangle(mesh.indices[t], mesh.indices[t + 1], mesh.indices[t + 2], atlas, opts, stats);
      }
      return;
    }

    const camRel = [camX, camY, camZ];
    const offsets = [offsetX, offsetY, offsetZ];

    for (let q = 0; q < quadCount; q++) {
      const face = quadFaces[q];
      const axis = face >> 1;
      const positive = (face & 1) === 0;
      // A planar axis-aligned quad is back-facing exactly when the camera lies
      // behind its plane, so one comparison replaces three projections.
      const plane = offsets[axis] + quadPlanes[q];
      const d = camRel[axis] - plane;
      if (positive ? d <= 0 : d >= 0) {
        stats.quadsCulled++;
        continue;
      }
      stats.quadsDrawn++;

      const v0 = q * 4;
      transformVertex(v0);
      transformVertex(v0 + 1);
      transformVertex(v0 + 2);
      transformVertex(v0 + 3);

      if (positive) {
        this._emitTriangle(v0, v0 + 1, v0 + 2, atlas, opts, stats);
        this._emitTriangle(v0, v0 + 2, v0 + 3, atlas, opts, stats);
      } else {
        this._emitTriangle(v0, v0 + 2, v0 + 1, atlas, opts, stats);
        this._emitTriangle(v0, v0 + 3, v0 + 2, atlas, opts, stats);
      }
    }
  }

  _emitTriangle(i0, i1, i2, atlas, opts, stats) {
    // Count how many vertices are in front of the near plane: 0 = fully behind,
    // 3 = fully visible, anything else must be clipped.
    const front = this.inFront[i0] + this.inFront[i1] + this.inFront[i2];
    if (front === 0) return;
    if (front === 3) {
      this._rasterTri(this.screen, i0 * 8, i1 * 8, i2 * 8, atlas, opts, stats);
    } else {
      this._clipAndRasterize(i0, i1, i2, atlas, opts, stats);
    }
  }

  _clipAndRasterize(i0, i1, i2, atlas, opts, stats) {
    const poly = this.clipTriangle(i0, i1, i2);
    if (poly.length < 3) return;
    // Clipped vertices were written (and projected) at append slots, so the
    // screen buffer offsets line up with the clip buffer offsets.
    for (let k = 1; k + 1 < poly.length; k++) {
      this._rasterTri(this.screen, poly[0] * 8, poly[k] * 8, poly[k + 1] * 8, atlas, opts, stats);
    }
  }

  /**
   * Clip a triangle against the near plane (w >= epsilon) in homogeneous clip
   * space. Interpolated vertices are appended after the mesh vertices in both
   * the clip and screen buffers; the returned list holds vertex indices.
   */
  clipTriangle(i0, i1, i2) {
    const clip = this.clip;
    const input = [i0, i1, i2];
    const out = [];
    let appended = this.appendBase;

    for (let i = 0; i < 3; i++) {
      const curr = input[i];
      const next = input[(i + 1) % 3];
      const cw = clip[curr * 8 + 3];
      const nw = clip[next * 8 + 3];
      const currIn = cw >= NEAR_EPSILON;
      const nextIn = nw >= NEAR_EPSILON;
      if (currIn) out.push(curr);
      if (currIn !== nextIn) {
        const t = (NEAR_EPSILON - cw) / (nw - cw);
        const d = appended * 8;
        for (let k = 0; k < 8; k++) {
          const a = clip[curr * 8 + k];
          const b = clip[next * 8 + k];
          clip[d + k] = a + (b - a) * t;
        }
        projectToScreen(clip, d, this.screen, d, this.width, this.height);
        out.push(appended);
        appended++;
      }
    }
    return out;
  }

  _rasterTri(buf, o0, o1, o2, atlas, opts, stats) {
    const x0 = buf[o0], y0 = buf[o0 + 1];
    const x1 = buf[o1], y1 = buf[o1 + 1];
    const x2 = buf[o2], y2 = buf[o2 + 1];

    const area = (x1 - x0) * (y2 - y0) - (x2 - x0) * (y1 - y0);
    if (area === 0) return;
    // Screen space is y-down, so outward-facing (CCW in NDC) triangles have a
    // negative signed area here.
    if (opts.cullBackfaces && area > 0) return;

    const invArea = 1 / area;
    let minX = Math.floor(Math.min(x0, x1, x2));
    let maxX = Math.ceil(Math.max(x0, x1, x2));
    let minY = Math.floor(Math.min(y0, y1, y2));
    let maxY = Math.ceil(Math.max(y0, y1, y2));
    if (maxX < 0 || maxY < 0 || minX >= this.width || minY >= this.height) return;
    minX = minX < 0 ? 0 : minX;
    minY = minY < 0 ? 0 : minY;
    maxX = maxX >= this.width ? this.width - 1 : maxX;
    maxY = maxY >= this.height ? this.height - 1 : maxY;
    if (minX > maxX || minY > maxY) return;

    stats.trianglesDrawn++;

    const q0 = buf[o0 + 2], q1 = buf[o1 + 2], q2 = buf[o2 + 2];
    const u0 = buf[o0 + 3], u1 = buf[o1 + 3], u2 = buf[o2 + 3];
    const v0 = buf[o0 + 4], v1 = buf[o1 + 4], v2 = buf[o2 + 4];
    const t0 = buf[o0 + 5], t1 = buf[o1 + 5], t2 = buf[o2 + 5];
    const l0 = buf[o0 + 6], l1 = buf[o1 + 6], l2 = buf[o2 + 6];
    const z0 = buf[o0 + 7], z1 = buf[o1 + 7], z2 = buf[o2 + 7];

    // Barycentric edge functions as normalized plane equations:
    //   w0 = A0*x + B0*y + C0   (and likewise for w1, with w2 = 1 - w0 - w1)
    // Evaluated incrementally, this turns the inner loop into a handful of adds.
    const A0 = (y1 - y2) * invArea;
    const B0 = (x2 - x1) * invArea;
    const C0 = (x1 * y2 - x2 * y1) * invArea;
    const A1 = (y2 - y0) * invArea;
    const B1 = (x0 - x2) * invArea;
    const C1 = (x2 * y0 - x0 * y2) * invArea;
    // w2 = 1 - w0 - w1
    const A2 = -(A0 + A1);
    const B2 = -(B0 + B1);
    const C2 = 1 - C0 - C1;

    const width = this.width;
    const color = this.color;
    const depth = this.depth;
    const tex = atlas.data;
    const alpha = opts.alpha;
    const transparent = alpha < 1;
    const fogStart = opts.fogStart;
    const fogSpan = Math.max(1e-3, opts.fogEnd - fogStart);
    const horizon = this.skyHorizon;
    const underwater = opts.underwater;
    const atlasRows = ATLAS_ROWS;
    const tileAverage = atlas.tileAverage ?? NO_TILE_AVERAGE;
    const lodStart = opts.lodStart ?? 26;
    const lodScale = opts.lodScale ?? 1 / 90;
    let shaded = 0;
    let scanned = 0;

    for (let y = minY; y <= maxY; y++) {
      const yc = y + 0.5;
      const b0 = B0 * yc + C0;
      const b1 = B1 * yc + C1;
      const b2 = B2 * yc + C2;
      // Exact horizontal span: intersect the three half-planes with this row.
      let lo = minX;
      let hi = maxX;
      if (A0 > 0) { const t = -b0 / A0; const v = Math.ceil(t - 0.5); if (v > lo) lo = v; }
      else if (A0 < 0) { const t = -b0 / A0; const v = Math.floor(t - 0.5); if (v < hi) hi = v; }
      else if (b0 < 0) continue;
      if (A1 > 0) { const t = -b1 / A1; const v = Math.ceil(t - 0.5); if (v > lo) lo = v; }
      else if (A1 < 0) { const t = -b1 / A1; const v = Math.floor(t - 0.5); if (v < hi) hi = v; }
      else if (b1 < 0) continue;
      if (A2 > 0) { const t = -b2 / A2; const v = Math.ceil(t - 0.5); if (v > lo) lo = v; }
      else if (A2 < 0) { const t = -b2 / A2; const v = Math.floor(t - 0.5); if (v < hi) hi = v; }
      else if (b2 < 0) continue;
      if (lo > hi) continue;

      const span = hi - lo + 1;
      scanned += span;
      let w0 = A0 * (lo + 0.5) + b0;
      let w1 = A1 * (lo + 0.5) + b1;
      let idx = y * width + lo;

      for (let x = lo; x <= hi; x++, w0 += A0, w1 += A1, idx++) {
        const w2 = 1 - w0 - w1;
        if (w0 < 0 || w1 < 0 || w2 < 0) continue;

        const qSum = w0 * q0 + w1 * q1 + w2 * q2;
        if (qSum <= 0) continue;
        const invQ = 1 / qSum;
        const z = (w0 * z0 + w1 * z1 + w2 * z2) * invQ;
        if (z >= depth[idx]) continue;
        if (!transparent) depth[idx] = z;

        const u = (w0 * u0 + w1 * u1 + w2 * u2) * invQ;
        const v = (w0 * v0 + w1 * v1 + w2 * v2) * invQ;
        const light = (w0 * l0 + w1 * l1 + w2 * l2) * invQ;

        // Atlas tiles are a fixed 4x4 grid of 16x16 tiles (64x64 texels), so the
        // tile index decomposes with shifts and the tile-local wrap is the
        // fractional part. u/v are non-negative here.
        const tile = ((w0 * t0 + w1 * t1 + w2 * t2) * invQ) | 0;
        const tileX = tile & (ATLAS_COLS - 1);
        const tileY = (tile >> 2) & (atlasRows - 1);
        const lu = u - (u | 0);
        const lv = v - (v | 0);
        const tx = (tileX << 4) + ((lu * TILE_SIZE) | 0);
        const ty = (tileY << 4) + ((lv * TILE_SIZE) | 0);
        const ti = ((ty << 6) + tx) * 4;

        const dist = invQ;
        // Cheap distance LOD: blend the texel toward its tile average so far
        // surfaces stop aliasing into moiré patterns.
        let r = tex[ti];
        let g = tex[ti + 1];
        let b = tex[ti + 2];
        if (dist > lodStart) {
          let lod = (dist - lodStart) * lodScale;
          if (lod > 0.8) lod = 0.8;
          const inv = 1 - lod;
          const ai = tile * 3;
          r = r * inv + tileAverage[ai] * lod;
          g = g * inv + tileAverage[ai + 1] * lod;
          b = b * inv + tileAverage[ai + 2] * lod;
        }
        r *= light;
        g *= light;
        b *= light;

        if (dist > fogStart) {
          let f = (dist - fogStart) / fogSpan;
          if (f > 1) f = 1;
          r += (horizon[0] - r) * f;
          g += (horizon[1] - g) * f;
          b += (horizon[2] - b) * f;
        }
        if (underwater) {
          r += (UNDERWATER_TINT[0] - r) * 0.28;
          g += (UNDERWATER_TINT[1] - g) * 0.28;
          b += (UNDERWATER_TINT[2] - b) * 0.28;
        }

        const o = idx * 4;
        if (transparent) {
          color[o] = color[o] + (r - color[o]) * alpha;
          color[o + 1] = color[o + 1] + (g - color[o + 1]) * alpha;
          color[o + 2] = color[o + 2] + (b - color[o + 2]) * alpha;
        } else {
          color[o] = r;
          color[o + 1] = g;
          color[o + 2] = b;
        }
        shaded++;
      }
    }
    stats.pixelsShaded += shaded;
    stats.pixelsScanned += scanned;
  }
}

/** Clip-space vertex → screen-space vertex with perspective divide. */
function projectToScreen(clip, src, screen, dst, width, height) {
  const invW = 1 / clip[src + 3];
  const ndcX = clip[src] * invW;
  const ndcY = clip[src + 1] * invW;
  screen[dst] = (ndcX * 0.5 + 0.5) * width;
  screen[dst + 1] = (0.5 - ndcY * 0.5) * height;
  screen[dst + 2] = invW;
  screen[dst + 3] = clip[src + 4] * invW;
  screen[dst + 4] = clip[src + 5] * invW;
  screen[dst + 5] = clip[src + 6] * invW;
  screen[dst + 6] = clip[src + 7] * invW;
  screen[dst + 7] = clip[src + 2] * invW;
}

const NO_TILE_AVERAGE = new Uint8Array(256 * 3);

function isLittleEndian() {
  if (isLittleEndian.cached !== undefined) return isLittleEndian.cached;
  const probe = new Uint16Array([0x0100]);
  isLittleEndian.cached = new Uint8Array(probe.buffer)[0] === 0;
  return isLittleEndian.cached;
}

function emptyStats() {
  return {
    chunksTotal: 0,
    chunksDrawn: 0,
    chunksCulled: 0,
    trianglesTotal: 0,
    trianglesDrawn: 0,
    pixelsShaded: 0,
    pixelsScanned: 0,
    transparentTriangles: 0,
    quadsDrawn: 0,
    quadsCulled: 0,
    renderMs: 0,
  };
}

export function forwardVector(yaw, pitch) {
  const cp = Math.cos(pitch);
  return [-Math.sin(yaw) * cp, Math.sin(pitch), -Math.cos(yaw) * cp];
}
