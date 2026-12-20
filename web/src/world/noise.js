// Deterministic, dependency-free value noise.
// Every function is a pure function of its coordinates and a 32-bit seed, so
// terrain generation is bit-reproducible across Node and the browser.

/** 32-bit integer mix (based on the "lowbias32" finalizer by Chris Wellons). */
export function mix32(x) {
  x ^= x >>> 16;
  x = Math.imul(x, 0x7feb352d);
  x ^= x >>> 15;
  x = Math.imul(x, 0x846ca68b);
  x ^= x >>> 16;
  return x >>> 0;
}

function hash3(x, y, z, seed) {
  let h = seed | 0;
  h = mix32(h ^ Math.imul(x | 0, 0x27220a95));
  h = mix32(h ^ Math.imul(y | 0, 0x165667b1));
  h = mix32(h ^ Math.imul(z | 0, 0x9e3779b1));
  return h;
}

/** Uniform float in [0,1) from three integer coordinates. */
export function rand3(x, y, z, seed) {
  return hash3(x, y, z, seed) / 4294967296;
}

export function rand2(x, y, seed) {
  return rand3(x, y, 0x51ed270b, seed);
}

/** Uniform float in [0,1) for scattered decoration such as trees. */
export function randColumn(x, z, seed) {
  return hash3(x, 0x2f6e2b1, z, mix32(seed ^ 0x9d2c5680)) / 4294967296;
}

const smooth = (t) => t * t * (3 - 2 * t);

export function valueNoise2(x, y, seed) {
  const x0 = Math.floor(x), y0 = Math.floor(y);
  const fx = smooth(x - x0), fy = smooth(y - y0);
  const n00 = rand2(x0, y0, seed);
  const n10 = rand2(x0 + 1, y0, seed);
  const n01 = rand2(x0, y0 + 1, seed);
  const n11 = rand2(x0 + 1, y0 + 1, seed);
  const nx0 = n00 + (n10 - n00) * fx;
  const nx1 = n01 + (n11 - n01) * fx;
  return nx0 + (nx1 - nx0) * fy;
}

export function valueNoise3(x, y, z, seed) {
  const x0 = Math.floor(x), y0 = Math.floor(y), z0 = Math.floor(z);
  const fx = smooth(x - x0), fy = smooth(y - y0), fz = smooth(z - z0);
  const lerp = (a, b, t) => a + (b - a) * t;
  const n000 = rand3(x0, y0, z0, seed);
  const n100 = rand3(x0 + 1, y0, z0, seed);
  const n010 = rand3(x0, y0 + 1, z0, seed);
  const n110 = rand3(x0 + 1, y0 + 1, z0, seed);
  const n001 = rand3(x0, y0, z0 + 1, seed);
  const n101 = rand3(x0 + 1, y0, z0 + 1, seed);
  const n011 = rand3(x0, y0 + 1, z0 + 1, seed);
  const n111 = rand3(x0 + 1, y0 + 1, z0 + 1, seed);
  const x00 = lerp(n000, n100, fx);
  const x10 = lerp(n010, n110, fx);
  const x01 = lerp(n001, n101, fx);
  const x11 = lerp(n011, n111, fx);
  return lerp(lerp(x00, x10, fy), lerp(x01, x11, fy), fz);
}

/** Fractal Brownian motion over 2D value noise. Result is roughly [0,1]. */
export function fbm2(x, y, seed, octaves = 4, lacunarity = 2, gain = 0.5) {
  let sum = 0, amp = 1, norm = 0, freq = 1;
  for (let i = 0; i < octaves; i++) {
    sum += amp * valueNoise2(x * freq, y * freq, seed + i * 1013);
    norm += amp;
    amp *= gain;
    freq *= lacunarity;
  }
  return sum / norm;
}

export function fbm3(x, y, z, seed, octaves = 3, lacunarity = 2, gain = 0.5) {
  let sum = 0, amp = 1, norm = 0, freq = 1;
  for (let i = 0; i < octaves; i++) {
    sum += amp * valueNoise3(x * freq, y * freq, z * freq, seed + i * 2749);
    norm += amp;
    amp *= gain;
    freq *= lacunarity;
  }
  return sum / norm;
}
