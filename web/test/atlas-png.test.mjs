import test from 'node:test';
import assert from 'node:assert/strict';
import { inflateSync } from 'node:zlib';

import {
  buildAtlas, hashBytes, TILE_SIZE, ATLAS_COLS, ATLAS_ROWS, ATLAS_WIDTH, ATLAS_HEIGHT,
} from '../src/render/atlas.js';
import { TILE_NAMES } from '../src/world/blocks.js';
import { encodePNG, hashPixels } from '../src/render/png.js';

test('the atlas has the expected geometry', () => {
  const atlas = buildAtlas();
  assert.equal(atlas.width, ATLAS_WIDTH);
  assert.equal(atlas.height, ATLAS_HEIGHT);
  assert.equal(atlas.data.length, ATLAS_WIDTH * ATLAS_HEIGHT * 4);
  assert.equal(ATLAS_WIDTH, TILE_SIZE * ATLAS_COLS);
  assert.equal(ATLAS_HEIGHT, TILE_SIZE * ATLAS_ROWS);
  assert.equal(atlas.tileUV.size, TILE_NAMES.length);
});

test('atlas construction is deterministic', () => {
  const a = buildAtlas();
  const b = buildAtlas();
  assert.equal(hashBytes(a.data), hashBytes(b.data));
  const c = buildAtlas(12345);
  assert.notEqual(hashBytes(a.data), hashBytes(c.data));
});

test('every tile is opaque and textured', () => {
  const atlas = buildAtlas();
  TILE_NAMES.forEach((name, index) => {
    const rect = atlas.tileUV.get(name);
    assert.ok(rect, `missing tile ${name}`);
    assert.equal(rect.index, index);
    const tileX = index % ATLAS_COLS;
    const tileY = Math.floor(index / ATLAS_COLS);
    const colors = new Set();
    for (let y = 0; y < TILE_SIZE; y++) {
      for (let x = 0; x < TILE_SIZE; x++) {
        const px = tileX * TILE_SIZE + x;
        const py = tileY * TILE_SIZE + y;
        const i = (py * ATLAS_WIDTH + px) * 4;
        assert.equal(atlas.data[i + 3], 255, `tile ${name} must be opaque`);
        colors.add(`${atlas.data[i]},${atlas.data[i + 1]},${atlas.data[i + 2]}`);
      }
    }
    const minimum = name === 'debug' ? 2 : 3; // the debug tile is a checkerboard
    assert.ok(colors.size >= minimum, `tile ${name} looks flat (${colors.size} colours)`);
  });
});

test('tile UVs stay inside their tile and are inset', () => {
  const atlas = buildAtlas();
  TILE_NAMES.forEach((name, index) => {
    const { u0, u1, v0, v1 } = atlas.tileUV.get(name);
    assert.ok(u0 > 0 && u0 < u1 && u1 < 1);
    assert.ok(v0 > 0 && v0 < v1 && v1 < 1);
    const cellWidth = 1 / ATLAS_COLS;
    assert.ok(u1 - u0 < cellWidth, 'UV must not cross into the neighbouring tile');
  });
});

function parsePng(buffer) {
  assert.deepEqual([...buffer.subarray(0, 8)], [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);
  let offset = 8;
  const chunks = [];
  while (offset < buffer.length) {
    const length = buffer.readUInt32BE(offset);
    const type = buffer.toString('ascii', offset + 4, offset + 8);
    const data = buffer.subarray(offset + 8, offset + 8 + length);
    chunks.push({ type, data });
    offset += 12 + length;
  }
  return chunks;
}

test('the PNG encoder writes valid headers and pixel data', () => {
  const width = 7;
  const height = 5;
  const pixels = new Uint8ClampedArray(width * height * 4);
  for (let i = 0; i < width * height; i++) {
    pixels[i * 4] = i * 7;
    pixels[i * 4 + 1] = 255 - i;
    pixels[i * 4 + 2] = (i * 3) % 256;
    pixels[i * 4 + 3] = 255;
  }
  const png = encodePNG(width, height, pixels);
  const chunks = parsePng(png);
  assert.equal(chunks[0].type, 'IHDR');
  assert.equal(chunks[0].data.readUInt32BE(0), width);
  assert.equal(chunks[0].data.readUInt32BE(4), height);
  assert.equal(chunks[0].data[8], 8, 'bit depth');
  assert.equal(chunks[0].data[9], 6, 'colour type RGBA');
  assert.equal(chunks.at(-1).type, 'IEND');

  const idat = chunks.find((c) => c.type === 'IDAT').data;
  const raw = inflateSync(idat);
  assert.equal(raw.length, (width * 4 + 1) * height);
  assert.equal(raw[0], 0, 'first row uses filter type 0');
  // Reconstruct the first row and compare a few pixels.
  for (let x = 0; x < width; x++) {
    const src = x * 4;
    const dst = 1 + x * 4;
    assert.equal(raw[dst], pixels[src]);
    assert.equal(raw[dst + 1], pixels[src + 1]);
    assert.equal(raw[dst + 2], pixels[src + 2]);
  }
});

test('pixel hashing is stable and sensitive to change', () => {
  const a = new Uint8ClampedArray([10, 20, 30, 255, 40, 50, 60, 255]);
  const b = new Uint8ClampedArray([10, 20, 30, 255, 40, 50, 60, 255]);
  const c = new Uint8ClampedArray([10, 20, 31, 255, 40, 50, 60, 255]);
  assert.equal(hashPixels(a), hashPixels(b));
  assert.notEqual(hashPixels(a), hashPixels(c));
});
