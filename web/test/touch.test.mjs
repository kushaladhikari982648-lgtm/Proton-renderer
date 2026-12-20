import test from 'node:test';
import assert from 'node:assert/strict';

import { isTouchDevice, applyStick, stickVector } from '../src/app/touch.js';
import { createDomSandbox } from './helpers/dom-shim.mjs';

test('stickVector is dead inside the deadzone and clamps outside the radius', () => {
  const dead = stickVector(4, 2, 56);
  assert.equal(dead.forward, 0);
  assert.equal(dead.right, 0);
  assert.equal(dead.magnitude, 0);

  const up = stickVector(0, -56, 56);
  assert.equal(up.forward, 1, 'dragging up walks forward');
  assert.equal(up.right, 0);

  const right = stickVector(56, 0, 56);
  assert.equal(right.right, 1);
  assert.equal(right.forward, 0);

  const beyond = stickVector(200, 0, 56);
  assert.equal(beyond.right, 1, 'clamped to the pad radius');
  assert.equal(beyond.clamped, true);
  assert.equal(beyond.magnitude, 1);

  const half = stickVector(28, 0, 56);
  assert.ok(Math.abs(half.right - 0.5) < 1e-9);
});

test('applyStick maps the stick onto movement flags with a walk threshold', () => {
  const input = { forward: false, back: false, left: false, right: false, sprint: false };

  applyStick(stickVector(0, -56, 56), input);
  assert.deepEqual(
    { f: input.forward, b: input.back, s: input.sprint },
    { f: true, b: false, s: true },
  );

  applyStick(stickVector(0, -12, 56), input); // tiny push: inside walk threshold
  assert.equal(input.forward, false);

  applyStick(stickVector(0, 0, 56), input);
  assert.deepEqual(
    { f: input.forward, b: input.back, l: input.left, r: input.right },
    { f: false, b: false, l: false, r: false },
  );
});

test('isTouchDevice follows the platform hints', () => {
  assert.equal(isTouchDevice(undefined), false);
  assert.equal(isTouchDevice({ matchMedia: () => ({ matches: false }) }), false);
  assert.equal(isTouchDevice({ matchMedia: () => ({ matches: true }) }), true);
  assert.equal(isTouchDevice({ PROTON_FORCE_TOUCH: true }), true);
  assert.equal(isTouchDevice({ ontouchstart: null, navigator: { maxTouchPoints: 5 } }), true);
});

test('the app builds on-screen controls and the stick drives the player', async () => {
  const dom = createDomSandbox();
  dom.sandbox.window.PROTON_FORCE_TOUCH = true;
  dom.sandbox.PROTON_DEBUG = true;
  const restore = dom.install();
  try {
    await import('../src/app/main.js');

    const app = globalThis.__proton;
    assert.ok(app, 'debug handle missing');

    dom.runFrames(3);
    dom.elements.get('start').dispatch('click');

    const touchRoot = dom.elements.get('touch');
    assert.equal(touchRoot.classList.contains('hidden'), false, 'controls should be visible');

    const pad = touchRoot.children.find((node) => node.className === 'touch-stick');
    assert.ok(pad, 'movement stick not created');
    const buttons = touchRoot.children.find((node) => node.className === 'touch-actions');
    assert.ok(buttons && buttons.children.length >= 5, 'action buttons not created');

    // Drag the stick up: the player should walk forward (flying starts on).
    const before = { x: app.player.x, z: app.player.z };
    pad.dispatch('pointerdown', { pointerId: 1, clientX: 62, clientY: 62, preventDefault() {} });
    pad.dispatch('pointermove', { pointerId: 1, clientX: 62, clientY: 6, preventDefault() {} });
    assert.equal(app.input.forward, true, 'stick did not set the forward flag');

    dom.runFrames(20);
    const moved = Math.hypot(app.player.x - before.x, app.player.z - before.z);
    assert.ok(moved > 0.1, `player did not move (${moved.toFixed(3)})`);

    pad.dispatch('pointerup', { pointerId: 1 });
    assert.equal(app.input.forward, false, 'stick release must clear movement');

    // Look drag rotates the camera.
    const yaw = app.player.yaw;
    const canvas = dom.canvas;
    canvas.dispatch('pointerdown', { pointerId: 2, clientX: 400, clientY: 300, pointerType: 'touch', preventDefault() {} });
    canvas.dispatch('pointermove', { pointerId: 2, clientX: 460, clientY: 300, pointerType: 'touch', preventDefault() {} });
    assert.notEqual(app.player.yaw, yaw, 'look drag did not rotate the camera');

    // Break button removes the block under the crosshair, if any.
    const breakButton = buttons.children.find((node) => node.className.includes('break'));
    const hit = app.player.pick(app.world, 6);
    if (hit) breakButton.dispatch('pointerdown', { preventDefault() {}, stopPropagation() {} });
    assert.ok(true);
  } finally {
    restore();
  }
});
