// Browser entry point: wires the world, the software renderer, input and HUD.
// Everything runs on the CPU — no WebGL, no assets, no build step.

import { buildAtlas } from '../render/atlas.js';
import { SoftwareRenderer } from '../render/rasterizer.js';
import { VoxelWorld } from '../world/world.js';
import { Player, PLAYER_HALF_WIDTH, PLAYER_HEIGHT } from './player.js';
import {
  AIR, STONE, DIRT, GRASS, SAND, LOG, PLANKS, COBBLE, LEAVES, WATER, SNOW,
} from '../world/blocks.js';
import { CHUNK_SIZE, findSpawn } from '../world/terrain.js';
import { createTouchControls, isTouchDevice } from './touch.js';

const PALETTE = [STONE, DIRT, GRASS, SAND, LOG, PLANKS, COBBLE, LEAVES];
const BLOCK_NAMES = {
  [AIR]: 'air', [STONE]: 'stone', [DIRT]: 'dirt', [GRASS]: 'grass', [SAND]: 'sand',
  [WATER]: 'water', [LOG]: 'log', [LEAVES]: 'leaves', [SNOW]: 'snow', [COBBLE]: 'cobble',
  [PLANKS]: 'planks',
};

const canvas = document.getElementById('viewport');
const ctx = canvas.getContext('2d', { alpha: false });
const hud = {
  fps: document.getElementById('fps'),
  frame: document.getElementById('frame'),
  res: document.getElementById('res'),
  scale: document.getElementById('scale'),
  chunks: document.getElementById('chunks'),
  quads: document.getElementById('quads'),
  tris: document.getElementById('tris'),
  pixels: document.getElementById('pixels'),
  pos: document.getElementById('pos'),
  biome: document.getElementById('biome'),
  mode: document.getElementById('mode'),
  target: document.getElementById('target'),
  selftest: document.getElementById('selftest'),
  help: document.getElementById('help'),
  build: document.getElementById('build'),
  hudPanel: document.getElementById('hud'),
};
const overlay = document.getElementById('overlay');
const startButton = document.getElementById('start');

const SEED = 1337;
const atlas = buildAtlas();
const spawn = findSpawn(SEED);
const world = new VoxelWorld({
  seed: SEED,
  renderDistance: 5,
  atlas,
  greedy: true,
  ambientOcclusion: true,
});
world.lastCenter = [Math.floor(spawn.x / CHUNK_SIZE), Math.floor(spawn.z / CHUNK_SIZE)];

const surface = findSurfaceSafely(spawn.x, spawn.z);
const player = new Player({
  x: spawn.x + 0.5,
  y: surface + 1.2,
  z: spawn.z + 0.5,
  yaw: 0.8,
  pitch: -0.18,
  flying: true,
});

const renderer = new SoftwareRenderer(320, 180);
let imageData = null;
let quality = 0.75; // fraction of the CSS resolution that is actually ray-cast
let selectedBlock = PALETTE[2];
let frameTimeEma = 16;
let lastHudUpdate = 0;
let showPanels = true;
let stats = renderer.stats;

const input = {
  forward: false, back: false, left: false, right: false,
  up: false, down: false, sprint: false, jump: false,
};

// ---------------------------------------------------------------- input ------

const KEY_MAP = {
  KeyW: 'forward', ArrowUp: 'forward',
  KeyS: 'back', ArrowDown: 'back',
  KeyA: 'left', ArrowLeft: 'left',
  KeyD: 'right', ArrowRight: 'right',
  Space: 'jump',
};

window.addEventListener('keydown', (event) => {
  if (event.repeat) return;
  const mapped = KEY_MAP[event.code];
  if (mapped) {
    input[mapped] = true;
    if (mapped === 'jump' && player.flying) input.up = true;
    event.preventDefault();
  }
  if (event.code === 'ShiftLeft' || event.code === 'ShiftRight') {
    input.sprint = true;
    if (player.flying) input.down = true;
  }
  if (event.code === 'KeyF') {
    player.flying = !player.flying;
    input.up = false;
    input.down = false;
  }
  if (event.code === 'KeyH') {
    showPanels = !showPanels;
    hud.help.style.display = showPanels ? '' : 'none';
    hud.hudPanel.style.display = showPanels ? '' : 'none';
  }
  if (event.code === 'KeyR') respawn();
  if (event.code === 'KeyO') {
    world.ambientOcclusion = !world.ambientOcclusion;
    world.markAllDirty();
  }
  if (event.code === 'KeyG') {
    world.greedy = !world.greedy;
    world.markAllDirty();
  }
  if (event.code === 'BracketLeft') quality = Math.max(0.35, quality - 0.05);
  if (event.code === 'BracketRight') quality = Math.min(1.0, quality + 0.05);
  if (event.code === 'Minus') setRenderDistance(world.renderDistance - 1);
  if (event.code === 'Equal') setRenderDistance(world.renderDistance + 1);
  if (/^Digit[1-8]$/.test(event.code)) {
    selectedBlock = PALETTE[Number(event.code.slice(5)) - 1];
  }
});

window.addEventListener('keyup', (event) => {
  const mapped = KEY_MAP[event.code];
  if (mapped) {
    input[mapped] = false;
    if (mapped === 'jump') input.up = false;
  }
  if (event.code === 'ShiftLeft' || event.code === 'ShiftRight') {
    input.sprint = false;
    input.down = false;
  }
});

function breakBlock() {
  const hit = player.pick(world, 6);
  if (!hit) return;
  world.setBlock(hit.x, hit.y, hit.z, AIR);
}

function placeBlock() {
  const hit = player.pick(world, 6);
  if (!hit) return;
  const px = hit.x + hit.normal[0];
  const py = hit.y + hit.normal[1];
  const pz = hit.z + hit.normal[2];
  if (world.getBlock(px, py, pz) === AIR && !blockedByPlayer(px, py, pz)) {
    world.setBlock(px, py, pz, selectedBlock);
  }
}

canvas.addEventListener('mousedown', (event) => {
  if (document.pointerLockElement !== canvas) {
    // Pointer lock is unsupported on touch devices; ignore the rejection there.
    canvas.requestPointerLock()?.catch?.(() => {});
    return;
  }
  if (event.button === 0) breakBlock();
  else if (event.button === 2) placeBlock();
});

canvas.addEventListener('contextmenu', (event) => event.preventDefault());

document.addEventListener('mousemove', (event) => {
  if (document.pointerLockElement !== canvas) return;
  const sensitivity = 0.0022;
  player.look(-event.movementX * sensitivity, -event.movementY * sensitivity);
});

document.addEventListener('pointerlockchange', () => {
  if (document.pointerLockElement !== canvas) {
    input.forward = input.back = input.left = input.right = false;
    input.up = input.down = input.sprint = input.jump = false;
  }
});

window.addEventListener('resize', () => {
  imageData = null;
  resizeCanvas();
});

const touchMode = isTouchDevice();

startButton.addEventListener('click', () => {
  overlay.classList.add('hidden');
  if (touchMode) {
    createTouchControls({
      root: document.getElementById('touch'),
      canvas,
      player,
      input,
      handlers: {
        breakBlock,
        placeBlock,
        toggleFly() {
          player.flying = !player.flying;
          input.up = input.down = false;
        },
      },
    });
    return;
  }
  canvas.requestPointerLock()?.catch?.(() => {});
});

function setRenderDistance(distance) {
  const clamped = Math.max(2, Math.min(10, distance));
  if (clamped === world.renderDistance) return;
  world.renderDistance = clamped;
  world.markAllDirty();
}

/** Would a block at this position intersect the player's body? */
function blockedByPlayer(bx, by, bz) {
  return (
    bx + 1 > player.x - PLAYER_HALF_WIDTH && bx < player.x + PLAYER_HALF_WIDTH
    && by + 1 > player.y && by < player.y + PLAYER_HEIGHT
    && bz + 1 > player.z - PLAYER_HALF_WIDTH && bz < player.z + PLAYER_HALF_WIDTH
  );
}

function respawn() {
  const s = findSurfaceSafely(spawn.x, spawn.z);
  player.x = spawn.x + 0.5;
  player.y = s + 1.2;
  player.z = spawn.z + 0.5;
  player.vx = player.vy = player.vz = 0;
}

function findSurfaceSafely(x, z) {
  const chunkX = Math.floor(x / CHUNK_SIZE);
  const chunkZ = Math.floor(z / CHUNK_SIZE);
  // Make sure the spawn chunk exists before sampling it.
  for (let dz = -1; dz <= 1; dz++) {
    for (let dx = -1; dx <= 1; dx++) world.ensureChunk(chunkX + dx, chunkZ + dz);
  }
  const height = world.surfaceHeight(x, z);
  return height > 0 ? height : 60;
}

// ------------------------------------------------------------- rendering -----

function resizeCanvas() {
  const cssWidth = window.innerWidth;
  const cssHeight = window.innerHeight;
  const baseWidth = Math.min(1280, Math.round(cssWidth));
  const width = Math.max(160, Math.round(baseWidth * quality));
  const height = Math.max(90, Math.round((width * cssHeight) / cssWidth));
  if (renderer.width !== width || renderer.height !== height) {
    renderer.resize(width, height);
    imageData = null;
  }
  // The canvas backing store matches the renderer, and CSS stretches it to the
  // viewport. Without this the browser would crop putImageData to the default
  // 300x150 backing store.
  if (canvas.width !== renderer.width) canvas.width = renderer.width;
  if (canvas.height !== renderer.height) canvas.height = renderer.height;
  canvas.style.width = `${cssWidth}px`;
  canvas.style.height = `${cssHeight}px`;
}

function cameraFromPlayer() {
  return {
    x: player.x,
    y: player.eyeY,
    z: player.z,
    yaw: player.yaw,
    pitch: player.pitch,
    fov: (72 * Math.PI) / 180,
    near: 0.08,
    far: 512,
  };
}

let lastFrame = performance.now();
let frames = 0;
let fpsWindowStart = performance.now();
let fps = 0;

function frame(now) {
  const dt = Math.min(0.1, (now - lastFrame) / 1000);
  lastFrame = now;
  frameTimeEma = frameTimeEma * 0.9 + (now - (frame.last ?? now)) * 0.1;
  frame.last = now;

  const locked = document.pointerLockElement === canvas;
  if (locked || overlay.classList.contains('hidden')) {
    player.update(dt, world, input);
  }

  // Spread chunk generation/meshing over frames but keep each frame bounded.
  world.update(player.x, player.z, { generationBudget: 6, meshBudget: 4, maxMs: 9 });

  const eyeBlock = world.getBlock(
    Math.floor(player.x),
    Math.floor(player.eyeY),
    Math.floor(player.z),
  );

  const distance = world.renderDistance;
  stats = renderer.render(
    { chunks: world.sceneChunks(distance), atlas },
    cameraFromPlayer(),
    {
      fogStart: distance * CHUNK_SIZE * 0.8,
      fogEnd: distance * CHUNK_SIZE * 1.45,
      underwater: eyeBlock === WATER,
    },
  );

  if (!imageData || imageData.width !== renderer.width || imageData.height !== renderer.height) {
    imageData = ctx.createImageData(renderer.width, renderer.height);
  }
  imageData.data.set(renderer.color);
  ctx.putImageData(imageData, 0, 0);

  // Adaptive resolution: keep frames under ~20 ms on slow machines.
  const frameMs = frameTimeEma;
  if (frameMs > 22 && quality > 0.4) quality = Math.max(0.4, quality - 0.01);
  else if (frameMs < 13 && quality < 1) quality = Math.min(1, quality + 0.005);
  const targetWidth = Math.round(Math.min(1280, window.innerWidth) * quality);
  if (Math.abs(targetWidth - renderer.width) > renderer.width * 0.06) resizeCanvas();

  frames++;
  if (now - fpsWindowStart > 500) {
    fps = (frames * 1000) / (now - fpsWindowStart);
    frames = 0;
    fpsWindowStart = now;
  }

  if (now - lastHudUpdate > 200) {
    lastHudUpdate = now;
    updateHud();
  }

  requestAnimationFrame(frame);
}

if (hud.build) {
  const build = globalThis.PROTON_BUILD ?? 'dev';
  hud.build.textContent = build;
  hud.build.title = `Proton renderer build ${build}`;
}

if (touchMode && hud.help) {
  hud.help.textContent = 'stick: move · drag: look · ⛏ break · ▣ place · ✈ fly · ▲▼ up/down';
}

function updateHud() {
  const worldStats = world.stats();
  const target = player.pick(world, 6);
  hud.fps.textContent = fps.toFixed(0);
  hud.frame.textContent = `${frameTimeEma.toFixed(1)} ms`;
  hud.res.textContent = `${renderer.width}×${renderer.height}`;
  hud.scale.textContent = `${Math.round(quality * 100)}%`;
  hud.chunks.textContent = `${worldStats.chunksMeshed}/${worldStats.chunksLoaded}`;
  hud.quads.textContent = `${worldStats.quads + worldStats.waterQuads}`;
  hud.tris.textContent = `${stats.trianglesDrawn}/${stats.trianglesTotal}`;
  hud.pixels.textContent = `${(stats.pixelsShaded / 1000).toFixed(0)}k`;
  hud.pos.textContent = `${player.x.toFixed(1)} ${player.y.toFixed(1)} ${player.z.toFixed(1)}`;
  const column = world.getBlock(Math.floor(player.x), Math.floor(player.y) - 1, Math.floor(player.z));
  hud.biome.textContent = BLOCK_NAMES[column] ?? 'air';
  hud.mode.textContent = player.flying ? 'fly' : (player.onGround ? 'walk' : 'fall');
  hud.target.textContent = target
    ? `${BLOCK_NAMES[target.id] ?? target.id} @ ${target.x},${target.y},${target.z}`
    : '—';
}

// Debug handle for tests and on-device inspection (opt-in, never in normal use).
if (globalThis.PROTON_DEBUG) {
  globalThis.__proton = { player, input, world, renderer, frame, breakBlock, placeBlock };
}

// ------------------------------------------------------------ self-test ------

async function runSelfTest() {
  const { runDeterministicTest, SELF_TEST_HASH } = await import('./selftest.js');
  const local = runDeterministicTest();
  let reference = SELF_TEST_HASH;
  try {
    const response = await fetch('/api/selftest', { cache: 'no-store' });
    if (response.ok) {
      const payload = await response.json();
      if (payload && typeof payload.hash === 'string') reference = String(payload.hash);
    }
  } catch {
    // Offline/file:// usage: compare against the hash baked into the module.
  }
  const pass = local.hash === reference;
  hud.selftest.textContent = pass ? `self-test pass · ${local.hash}` : `self-test FAIL · ${local.hash}`;
  hud.selftest.classList.toggle('pass', pass);
  hud.selftest.classList.toggle('fail', !pass);
  if (!pass) console.warn('Proton self-test mismatch', { local, reference });
}

// ---------------------------------------------------------------- bootup -----

resizeCanvas();
requestAnimationFrame(frame);
setTimeout(runSelfTest, 400);
