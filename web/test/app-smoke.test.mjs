// Boots the real browser entry point against a minimal DOM shim.
//
// There is no browser in CI, so this test catches import errors, missing DOM
// APIs, exceptions in the frame loop and broken HUD updates before the page is
// ever opened by a human.

import test from 'node:test';
import assert from 'node:assert/strict';

class FakeClassList {
  constructor() { this.set = new Set(); }
  add(name) { this.set.add(name); }
  remove(name) { this.set.delete(name); }
  toggle(name, force) {
    const on = force ?? !this.set.has(name);
    if (on) this.set.add(name); else this.set.delete(name);
    return on;
  }
  contains(name) { return this.set.has(name); }
}

function fakeElement(id) {
  const listeners = new Map();
  return {
    id,
    textContent: '',
    style: {},
    classList: new FakeClassList(),
    addEventListener(type, fn) { listeners.set(type, fn); },
    removeEventListener() {},
    dispatch(type, event) { listeners.get(type)?.(event ?? {}); },
    requestPointerLock() { globalThis.document.pointerLockElement = this; },
    getBoundingClientRect() { return { width: 800, height: 600, left: 0, top: 0 }; },
  };
}

function makeContext() {
  return {
    createImageData(width, height) {
      return { width, height, data: new Uint8ClampedArray(width * height * 4) };
    },
    putImageData() {},
    clearRect() {},
    drawImage() {},
    fillRect() {},
    imageSmoothingEnabled: false,
  };
}

function installDom() {
  const elements = new Map();
  const canvas = fakeElement('viewport');
  canvas.width = 0;
  canvas.height = 0;
  canvas.getContext = () => makeContext();
  elements.set('viewport', canvas);

  for (const id of [
    'fps', 'frame', 'res', 'scale', 'chunks', 'quads', 'tris', 'pixels', 'pos',
    'biome', 'mode', 'target', 'selftest', 'help', 'hud', 'start', 'overlay',
  ]) {
    elements.set(id, fakeElement(id));
  }

  const document = {
    getElementById: (id) => elements.get(id) ?? null,
    addEventListener() {},
    pointerLockElement: null,
  };

  const frames = [];
  const sandbox = {
    document,
    window: {
      innerWidth: 800,
      innerHeight: 600,
      devicePixelRatio: 1,
      addEventListener() {},
      requestAnimationFrame: (fn) => { frames.push(fn); return frames.length; },
      setTimeout: () => 0,
    },
    requestAnimationFrame: (fn) => { frames.push(fn); return frames.length; },
    fetch: async () => ({ ok: false, json: async () => ({}) }),
  };

  const originals = {};
  for (const [key, value] of Object.entries(sandbox)) {
    originals[key] = globalThis[key];
    globalThis[key] = value;
  }
  return { frames, canvas, elements, restore: () => {
    for (const [key, value] of Object.entries(originals)) {
      if (value === undefined) delete globalThis[key];
      else globalThis[key] = value;
    }
  } };
}

test('the browser entry point boots and renders frames', async () => {
  const dom = installDom();
  try {
    // Importing the module runs the whole bootstrap: world creation, spawn
    // search, renderer allocation and the first requestAnimationFrame.
    await import(`../src/app/main.js?smoke=${Date.now()}`);
    assert.ok(dom.frames.length > 0, 'expected a frame to be scheduled');

    let time = performance.now();
    // Drive ~1 second of frames so the FPS window and HUD throttle both elapse.
    for (let i = 0; i < 60; i++) {
      const frame = dom.frames.shift();
      assert.ok(frame, `expected frame ${i} to be queued`);
      time += 16.7;
      frame(time);
    }

    // The canvas backing store must match the renderer, otherwise putImageData
    // is cropped to the browser's default 300x150 buffer.
    assert.ok(dom.canvas.width >= 160, `canvas width not set: ${dom.canvas.width}`);
    assert.ok(dom.canvas.height >= 90, `canvas height not set: ${dom.canvas.height}`);

    const fps = dom.elements.get('fps').textContent;
    assert.notEqual(fps, '', 'HUD should have received an FPS value');
    assert.ok(Number(fps) > 0, `unexpected fps value: ${fps}`);
    assert.match(dom.elements.get('res').textContent, /^\d+×\d+$/);
    assert.match(dom.elements.get('chunks').textContent, /^\d+\/\d+$/);
    assert.match(dom.elements.get('pos').textContent, /-?\d+\.\d/);

    // The "Enter world" button hides the overlay and requests pointer lock.
    dom.elements.get('overlay').classList.remove('hidden');
    dom.elements.get('start').dispatch('click');
    assert.ok(dom.elements.get('overlay').classList.contains('hidden'));
  } finally {
    dom.restore();
  }
});
