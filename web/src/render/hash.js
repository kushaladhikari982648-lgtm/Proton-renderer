// Pixel hashing shared by the browser self-test and the Node golden tests.
// Kept free of Node builtins so it can be imported in a page.

/** FNV-1a hash over RGB channels of RGBA pixels. */
export function hashPixels(pixels) {
  let h = 0x811c9dc5;
  for (let i = 0; i < pixels.length; i += 4) {
    h ^= pixels[i]; h = Math.imul(h, 0x01000193);
    h ^= pixels[i + 1]; h = Math.imul(h, 0x01000193);
    h ^= pixels[i + 2]; h = Math.imul(h, 0x01000193);
  }
  return h >>> 0;
}
