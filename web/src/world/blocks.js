// Block registry: ids, texture assignment, and physical properties.

export const AIR = 0;
export const STONE = 1;
export const DIRT = 2;
export const GRASS = 3;
export const SAND = 4;
export const WATER = 5;
export const LOG = 6;
export const LEAVES = 7;
export const SNOW = 8;
export const GRAVEL = 9;
export const COBBLE = 10;
export const PLANKS = 11;

export const BLOCK_COUNT = 12;

/** Canonical face order used by the mesher: +X, -X, +Y, -Y, +Z, -Z. */
export const FACE_PX = 0;
export const FACE_NX = 1;
export const FACE_PY = 2;
export const FACE_NY = 3;
export const FACE_PZ = 4;
export const FACE_NZ = 5;

/** Per-face brightness, in the spirit of classic vertex lighting. */
export const FACE_SHADE = [0.78, 0.78, 1.0, 0.52, 0.66, 0.66];

// tile(name) values index into the atlas tiles defined in render/atlas.js.
// faces: [px, nx, py, ny, pz, nz]
const DEFS = {
  [STONE]: ['stone', 'stone', 'stone', 'stone', 'stone', 'stone'],
  [DIRT]: ['dirt', 'dirt', 'dirt', 'dirt', 'dirt', 'dirt'],
  [GRASS]: ['grass_side', 'grass_side', 'grass_top', 'dirt', 'grass_side', 'grass_side'],
  [SAND]: ['sand', 'sand', 'sand', 'sand', 'sand', 'sand'],
  [WATER]: ['water', 'water', 'water', 'water', 'water', 'water'],
  [LOG]: ['log_side', 'log_side', 'log_top', 'log_top', 'log_side', 'log_side'],
  [LEAVES]: ['leaves', 'leaves', 'leaves', 'leaves', 'leaves', 'leaves'],
  [SNOW]: ['snow', 'snow', 'snow', 'snow', 'snow', 'snow'],
  [GRAVEL]: ['gravel', 'gravel', 'gravel', 'gravel', 'gravel', 'gravel'],
  [COBBLE]: ['cobble', 'cobble', 'cobble', 'cobble', 'cobble', 'cobble'],
  [PLANKS]: ['planks', 'planks', 'planks', 'planks', 'planks', 'planks'],
};

/** All tile names referenced by the registry, in a stable order (atlas layout). */
export const TILE_NAMES = [
  'stone', 'dirt', 'grass_top', 'grass_side', 'sand', 'water',
  'log_side', 'log_top', 'leaves', 'snow', 'gravel', 'cobble',
  'planks', 'debug', 'unused_a', 'unused_b',
];

/** Opaque blocks stop light, hide neighbour faces and are rendered first. */
export function isOpaque(id) {
  return id !== AIR && id !== WATER && id !== LEAVES;
}

/**
 * True when the face between `self` and `neighbour` should be skipped.
 *
 * - an opaque neighbour always hides the face;
 * - same block on both sides hides the face (internal water and leaf faces);
 * - water faces against opaque blocks are hidden because they are not visible.
 * A transparent block next to a different transparent block still draws, so the
 * water surface against air or the stone behind the water remains correct.
 */
export function hidesFace(neighbourId, selfId) {
  if (neighbourId === AIR) return false;
  if (neighbourId === selfId) return true;
  if (isOpaque(neighbourId)) return true;
  if (selfId === WATER && isOpaque(neighbourId)) return true;
  return false;
}

export function isTransparent(id) {
  return id === WATER;
}

/** Texture tile name for a block face. */
export function tileFor(blockId, face) {
  const def = DEFS[blockId];
  if (!def) return 'debug';
  return def[face];
}

/** Blocks that contribute to ambient occlusion. */
export function occludes(id) {
  return isOpaque(id);
}
