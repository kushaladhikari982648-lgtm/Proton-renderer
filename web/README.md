# Proton Renderer — runnable build (`proton-web`)

A complete, playable voxel renderer that runs **today**, in a browser or in Node,
with no build step, no GPU and no binary assets. Everything — terrain, chunk
streaming, meshing, ambient occlusion, culling, texturing and rasterisation — is
implemented in this directory and covered by tests.

```sh
cd web
npm start           # http://localhost:5173
npm test            # 76 tests: meshing, culling, physics, golden frames, DOM boot
node tools/selfcheck.mjs
node tools/render-shot.mjs      # writes docs/screenshots/*.png
```

![Forest, beach and ocean](../docs/screenshots/terrain.png)

![Eye-level forest and coastline](../docs/screenshots/terrain-ground.png)

## Why this exists

The Rust workspace in this repository (`crates/`, `zalith-plugin/`) targets Android
and Zalith, but it cannot be built or run without a Rust toolchain, the Android NDK
and a device, and it has never rendered a frame end to end. Progress you cannot
execute is not verifiable progress.

`proton-web` is the opposite: it is a renderer you can launch, drive and measure
right now, on any machine with Node 20+. It implements the same pipeline the Rust
crates describe — chunked world, greedy meshing with baked AO, capability-aware
culling, atlas texturing, fog and water — so the algorithms can be validated and
compared before they are ported to the GLES/Zalith backend.

CPU rendering is a deliberate choice here: it is deterministic (so frame hashes
work as regression tests), needs no driver or GPU, and runs identically in Node
(CI) and the browser (you).

## Play on a phone or without a server

Two extra entry points wrap the same renderer:

- **Touch controls** — on a coarse-pointer device the page shows a movement stick,
  drag-to-look and buttons for break / place / fly / up / down, so it is playable
  on a phone. The movement maths lives in `src/app/touch.js` and is unit tested.
- **Single-file build** — `node tools/bundle.mjs --build <id>` inlines the whole
  module graph and the stylesheet into `dist/proton-renderer.html`. That file runs
  from `file://` by double-clicking, needs no server, and is what the Android demo
  APK (see [../android-renderer](../android-renderer/README.md)) ships as an asset.
  The bundler is covered by `test/bundle.test.mjs`, which boots the produced script
  inside a bare DOM sandbox and renders frames.

## Controls

| Input | Action |
| --- | --- |
| Click | capture the mouse |
| `W` `A` `S` `D` | move |
| `Space` / `Shift` | up / down (fly) or jump / sprint (walk) |
| `F` | toggle fly / walk mode |
| Left click | break block |
| Right click | place block |
| `1`–`8` | select block to place |
| `-` / `=` | render distance |
| `[` / `]` | render resolution |
| `O` | toggle ambient occlusion (remeshes) |
| `G` | toggle greedy meshing (remeshes) |
| `H` | hide HUD / help |
| `R` | respawn |
| `Esc` | release the mouse |

## What is implemented

**World generation** — continent/hill/ridge noise produces oceans (≈35 % of the
map), beaches, plains, forests, deserts, snowy regions and mountains. Biomes pick
surface blocks; trees are placed with a 3-block margin so canopies are complete
across chunk borders. Caves are an opt-in generator flag.

**Chunk streaming** — a sparse chunk map with separate generation and meshing
budgets plus a wall-clock budget, nearest-first load order, neighbour-aware
meshing and unload outside the retention radius. A single-entry block cache keeps
`getBlock` out of the hot path during meshing.

**Meshing** — face culling against all six neighbours, per-vertex ambient
occlusion from the classic three-sample rule, and greedy merging that only merges
quads whose four AO values match (otherwise AO would be smeared). Quads are
emitted with per-quad face and plane metadata used for culling.

**Culling** — two stages: AABB/frustum rejection per chunk, then an exact
one-comparison back-face test per quad (a planar axis-aligned quad faces away
exactly when the camera is behind its plane).

**Rasterisation** — homogeneous near-plane clipping, incremental-edge scanline
rasterisation with exact horizontal spans, perspective-correct UV/tile/light
interpolation, z-buffer, nearest-neighbour atlas sampling with per-tile average
LOD for distance (anti-moiré), fog, sky gradient, underwater tint and blended
water.

**Atlas** — 16 procedural 16×16 tiles generated from seeded noise (grass, dirt,
stone, sand, water, logs, leaves, snow, gravel, cobble, planks, debug). No image
files are involved, so the output is byte-reproducible.

**Gameplay layer** — AABB collision physics with gravity, jumping, swimming,
sprint and fly modes; voxel DDA raycast for block breaking/placing with the
edited chunk (and border neighbours) remeshed; adaptive resolution that keeps
frame time under budget.

## Measured performance

Node 22, 2 vCPU sandbox, render distance 5 (81 meshed chunks, ~39k quads):

| Resolution | Frame time | FPS | Triangles | Shaded pixels |
| --- | --- | --- | --- | --- |
| 480×270 | 8.1 ms | 124 | 12.4k | 106k |
| 640×360 | 11.7 ms | 86 | 12.4k | 188k |
| 960×540 | 21.3 ms | 47 | 12.4k | 423k |

Render distance 8 (197 meshed chunks, ~84k quads): 11.0 ms / 15.4 ms / 27.0 ms
at the same resolutions. Building all 197 chunks synchronously takes ≈2.1 s; the
streaming path spreads that over frames at roughly 6 ms per chunk.

These are CPU numbers on shared virtual hardware, not GPU or phone claims.

## Architecture

```
web/
├── index.html, styles.css        page shell, HUD and menus
├── server.mjs                    static server + /api/selftest + /api/health
├── src/
│   ├── math/                     mat4 (column-major), frustum extraction, AABB tests
│   ├── world/
│   │   ├── noise.js              seeded value noise, fBm
│   │   ├── blocks.js             block registry, face rules, texture assignment
│   │   ├── terrain.js            column heights, biomes, trees, caves, spawn search
│   │   └── world.js              chunk map, streaming budgets, edits, raycast
│   ├── render/
│   │   ├── atlas.js              procedural texture atlas + per-tile averages
│   │   ├── mesher.js             face culling, AO, greedy merging, quad metadata
│   │   ├── rasterizer.js         culling, clipping, scanline raster, shading
│   │   └── png.js                PNG encoder + pixel hashing (Node)
│   └── app/
│       ├── player.js             movement, collision, picking (DOM-free)
│       ├── selftest.js           deterministic golden-frame scene
│       └── main.js               browser bootstrap, input, HUD, adaptive resolution
├── test/                         76 tests (node:test)
└── tools/                        render-shot.mjs, selfcheck.mjs
```

Frame flow: input → player physics → world streaming → scene assembly →
camera-relative view/projection → per-chunk frustum test → per-quad plane test →
clip/transform → scanline raster → HUD/adaptive resolution.

All rendering is camera-relative: geometry is offset by the camera's block
position before projection, keeping float32 precision usable far from the origin.

## Testing

```sh
npm test                      # everything below
node --test test/mesher.test.mjs
```

| Area | Coverage |
| --- | --- |
| mesher | isolated block = 6 quads, shared faces culled, greedy merging (576 → 6 quads on a slab), outward winding, plane metadata, AO darkening and limits, water/leaf rules |
| rasterizer | sky gradient, back-face and plane culling, z-buffer ordering, clipping, fog, frustum statistics, determinism, resize |
| terrain | height bounds, ocean/land ratio, determinism, water fill, sealed floor, surface rules, trees, spawn, caves, generation speed |
| world | streaming budgets, unloading, block edits dirtying neighbours, raycast, surface height, determinism |
| player | falling/landing, wall collision, jumping, flight, sprint, pitch clamp, out-of-world recovery |
| atlas/png | tile geometry, determinism, opacity/variance, UV insets, PNG headers and pixel round-trip |
| app | boots the real `main.js` against a DOM shim and renders frames, checks HUD and canvas sizing |
| golden | pinned pixel hash of a fixed scene, plus guards that it is not an empty frame |

`SELF_TEST_HASH` in `src/app/selftest.js` is the contract: if a change alters
rendered pixels, that hash changes and the test fails. Update it only for
intentional visual changes, together with the screenshots.

The same scene is rendered by the browser and by `GET /api/selftest`; the page
compares both hashes and shows `self-test pass` in the HUD. That is a live check
that the code you are looking at is the code the tests cover.

## Limitations (accurate, not decorative)

- This is a voxel **renderer and demo**, not Minecraft: there are no Minecraft
  assets, blocks, entities, lighting models, launcher or version shims, and it
  cannot load a Minecraft world.
- It is CPU-only and single-threaded. There is no worker offload yet, so chunk
  streaming can still cause hitches on slow machines, and 1080p at long render
  distances is not interactive.
- Distance texture filtering is a per-tile average blend, not true mipmapping or
  anisotropic filtering; extreme grazing angles still alias.
- Transparency is a single unsorted blended pass; overlapping water surfaces rely
  on the depth test and can show order-dependent edges.
- AO is baked per vertex and does not account for sky light or block light; there
  are no shadows, PBR, or post-processing.
- The Rust crates in this repository are **not** used by `proton-web`; they remain
  a separate, unverified backend for Android/Zalith. See the root README.
