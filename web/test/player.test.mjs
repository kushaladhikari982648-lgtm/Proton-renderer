import test from 'node:test';
import assert from 'node:assert/strict';

import { Player, PLAYER_HEIGHT } from '../src/app/player.js';
import { AIR, STONE, WATER } from '../src/world/blocks.js';

/** A flat 32x32 stone floor at y = 10 with optional extra blocks. */
function flatWorld(extra = new Map()) {
  return {
    getBlock(x, y, z) {
      const key = `${x},${y},${z}`;
      if (extra.has(key)) return extra.get(key);
      if (x >= -16 && x < 16 && z >= -16 && z < 16) {
        if (y <= 10) return STONE;
        return AIR;
      }
      return AIR;
    },
    surfaceHeight(x, z) {
      return this.getBlock(x, 10, z) === STONE ? 10 : -1;
    },
  };
}

test('a walking player falls and lands on the floor', () => {
  const world = flatWorld();
  const player = new Player({ x: 0.5, y: 20, z: 0.5, flying: false });
  for (let i = 0; i < 200; i++) player.update(1 / 60, world, {});
  assert.ok(player.onGround, 'player should be standing on the floor');
  assert.ok(Math.abs(player.y - 11) < 0.06, `expected feet at y≈11, got ${player.y}`);
});

test('walking into a wall does not pass through it', () => {
  const extra = new Map();
  for (let y = 11; y < 15; y++) for (let z = -4; z < 5; z++) extra.set(`${3},${y},${z}`, STONE);
  const world = flatWorld(extra);
  const player = new Player({ x: 0.5, y: 11, z: 0.5, flying: false, yaw: -Math.PI / 2 });
  // yaw -PI/2 → forward = (-sin(-PI/2), 0, -cos(-PI/2)) = (1, 0, 0)
  for (let i = 0; i < 300; i++) player.update(1 / 60, world, { forward: true });
  assert.ok(player.x < 3, `player walked through the wall to x=${player.x}`);
  assert.ok(player.x > 1.5, 'player should reach the wall');
});

test('jumping leaves the ground and lands again', () => {
  const world = flatWorld();
  const player = new Player({ x: 0.5, y: 11, z: 0.5, flying: false });
  for (let i = 0; i < 30; i++) player.update(1 / 60, world, {});
  assert.ok(player.onGround);

  player.update(1 / 60, world, { jump: true });
  for (let i = 0; i < 20; i++) player.update(1 / 60, world, {});
  assert.ok(player.y > 11.4, `expected the player to rise, y=${player.y}`);

  for (let i = 0; i < 200; i++) player.update(1 / 60, world, {});
  assert.ok(player.onGround, 'player should land again');
});

test('flying ignores gravity and moves vertically', () => {
  const world = flatWorld();
  const player = new Player({ x: 0.5, y: 40, z: 0.5, flying: true });
  for (let i = 0; i < 60; i++) player.update(1 / 60, world, { up: true });
  assert.ok(player.y > 45, `flying up should gain altitude, y=${player.y}`);
  for (let i = 0; i < 60; i++) player.update(1 / 60, world, { down: true });
  assert.ok(player.y < 42, `flying down should lose altitude, y=${player.y}`);
});

test('sprint is faster than walking', () => {
  const world = flatWorld();
  const walk = new Player({ x: 0.5, y: 11, z: 0.5, flying: false });
  const run = new Player({ x: 0.5, y: 11, z: 0.5, flying: false });
  for (let i = 0; i < 120; i++) {
    walk.update(1 / 60, world, { forward: true });
    run.update(1 / 60, world, { forward: true, sprint: true });
  }
  const walked = Math.hypot(walk.x - 0.5, walk.z - 0.5);
  const ran = Math.hypot(run.x - 0.5, run.z - 0.5);
  assert.ok(ran > walked * 1.2, `sprint (${ran.toFixed(2)}) should beat walk (${walked.toFixed(2)})`);
});

test('the look pitch is clamped', () => {
  const player = new Player({});
  player.look(0, 10);
  assert.ok(player.pitch < Math.PI / 2);
  player.look(0, -20);
  assert.ok(player.pitch > -Math.PI / 2);
});

test('a falling player is caught rather than lost', () => {
  const world = flatWorld();
  const player = new Player({ x: 0.5, y: -30, z: 0.5, flying: false });
  player.update(1 / 60, world, {});
  assert.ok(player.y > -10, 'player must be recovered to the surface');
});

test('eye height and collision box are sane', () => {
  const player = new Player({ x: 0, y: 10, z: 0 });
  assert.ok(player.eyeY > player.y);
  assert.ok(player.eyeY < player.y + PLAYER_HEIGHT);
  const world = flatWorld(new Map([['0,10,0', STONE]]));
  assert.equal(Player.collides(world, 0.5, 10, 0.5), true);
  assert.equal(Player.collides(world, 0.5, 12, 0.5), false);
  assert.equal(Player.isSwimming({ getBlock: () => WATER }, 0.5, 10, 0.5), true);
});
