// Boots the real browser entry point against a minimal DOM shim.
//
// There is no browser in CI, so this test catches import errors, missing DOM
// APIs, exceptions in the frame loop and broken HUD updates before the page is
// ever opened by a human.

import test from 'node:test';
import assert from 'node:assert/strict';

import { createDomSandbox } from './helpers/dom-shim.mjs';

test('the browser entry point boots and renders frames', async () => {
  const dom = createDomSandbox();
  const restore = dom.install();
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
    restore();
  }
});
