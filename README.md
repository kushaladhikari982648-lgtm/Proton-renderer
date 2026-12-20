# Proton Renderer

Proton Renderer is a voxel renderer project in two parts:

1. **`web/` — a runnable, testable renderer.** A complete CPU voxel renderer with
   chunk streaming, greedy meshing, baked ambient occlusion, frustum culling,
   procedural texturing, fog, water, physics and block editing. It runs in any
   browser or in Node, is covered by 69 automated tests and renders to PNG for
   visual inspection. **This is the part you can launch right now.**
2. **`crates/` + `zalith-plugin/` — an Android/Zalith backend in Rust.** An
   experimental GL AXB/ABI forwarding library and renderer pipeline intended for
   Minecraft on Android through the Zalith launcher. It does not launch Minecraft
   today and needs a Rust toolchain, the Android NDK and a device to build.

Nothing here is a drop-in Minecraft renderer yet. The web build is a real
renderer and a real demo; it is not a Minecraft plugin.

![Forest, beach and ocean](docs/screenshots/terrain.png)

## Run the renderer

Requires Node 20 or newer. No dependencies, no build step, no GPU.

```sh
cd web
npm start            # http://localhost:5173 — play it
npm test             # 69 tests: meshing, culling, physics, golden frames, DOM boot
node tools/selfcheck.mjs
node tools/render-shot.mjs    # regenerate docs/screenshots/*.png
```

Click the page to capture the mouse: `WASD` to move, `Space`/`Shift` to fly up
and down, `F` to switch to walking (gravity, jumping, swimming), left click to
break blocks, right click to place them, `1`–`8` to choose a block, `-`/`=`,
`[`/`]` to change render distance and resolution.

Measured on this repository's CI-class hardware (Node 22, 2 vCPU), render
distance 5, 81 meshed chunks and ~37k quads:

| Resolution | Frame time | FPS |
| --- | --- | --- |
| 480×270 | 8.3 ms | 121 |
| 640×360 | 11.8 ms | 85 |
| 960×540 | 22.2 ms | 45 |

The HUD reports frame time, resolution scale, chunks meshed, quads, triangles and
shaded pixels, and the page runs a deterministic self-test that compares its
pixel hash against the one the Node server computes from the same code.

See [web/README.md](web/README.md) for the architecture, the test matrix, and an
explicit list of what is missing.

## Rust backend (Android / Zalith)

Status: **experimental, unverified, not usable as a Minecraft renderer.**

- A Zalith legacy/FCL-style plugin APK descriptor with build and validation
  scripts. CI has built and checked a non-discoverable debug APK for `arm64-v8a`
  and `armeabi-v7a`; launcher installation and game loading remain unverified.
- A GLES forwarding library, `libproton_renderer.so`, with GLES core exports,
  desktop `glClearDepth`/`glDepthRange` conversions and an opt-in legacy
  immediate-mode recorder. Exported functions do not imply desktop GL support.
- Prototype render graph, chunk meshing and storage, a bounded mesh worker,
  frustum culling, and GLES triangle and atlas-textured world rendering that does
  not load Minecraft worlds or assets.
- An offscreen ANGLE/SwiftShader GLES 3.1 software test passes pixel readback and
  cleanup checks with recreated contexts. That is **not** a native GLES 2,
  PowerVR, Android, Zalith or Minecraft launch test.

### Known blocker

Minecraft 1.12.2 was reported to crash with `GL11 not supported` in
`ContextCapabilities.initAllStubs` on a PowerVR GE8300 / Android 9 device using
LWJGL 2.9.4, `LIBGL_ES=2` and `POJAV_RENDERER=opengles2`. The crash has **not**
been reproduced or fixed by this project. The shipped library forwards the real
GLES version string and implements very little desktop GL 1.1, so LWJGL's desktop
capability detection and the missing fixed-function implementation are the likely
causes. Reporting a working renderer requires closing this gap, not hiding it: do
not spoof a desktop version or stub missing functions.

### Remaining work on the Rust side

1. **Desktop GL 1.1 emulation:** reproduce the launch failure, capture EGL and GL
   version/provider details, implement and test the fixed-function entry points
   LWJGL requires (matrix stacks, immediate mode, textures, display lists,
   client arrays) and their actual behaviour.
2. **Launcher and EGL integration:** connect context creation, make-current,
   thread switching, surface changes, context loss and destruction to renderer
   state; make GL procedure resolution use the same provider as EGL.
3. **GL state and resource safety:** resource lifetime, cleanup, error handling,
   multithreaded context ownership, and restoring state the renderer changes.
4. **Desktop graphics and shaders:** implement the fixed-function features and
   the shader dialects each target version needs, with a GLES 2 fallback.
5. **Plugin packaging:** discovery, install, ABI matching, signing, upgrades and
   loading on real devices. Keep discovery disabled until a renderer passes launch
   and stability gates.

Documentation for the Rust side: [architecture](docs/architecture.md),
[rendering integration](docs/rendering.md), [benchmarking](docs/benchmarking.md),
[plugin details](zalith-plugin/README.md),
[Android smoke app](android/README.md).

## Testing the Rust crates

Install Rust 1.70+ (`rustup`), then:

```sh
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo +nightly miri test -p proton-core
```

Optional Linux EGL software smoke test:

```sh
EGL_PLATFORM=surfaceless cargo run -p proton-gl --features egl-smoke --example egl_smoke
```

These crates cannot be built in the environment that produced `web/` (no Rust
toolchain, no EGL/GLES libraries), which is why the runnable path is the CPU
renderer.

## Roadmap

- **Now:** keep `proton-web` green — tests, golden frames, screenshots — and use
  it as the reference implementation for algorithms ported to the Rust backend.
- **Next:** move chunk generation and meshing to Web Workers so resolution and
  render distance can grow without frame hitches; add real mipmaps.
- **Then:** share the mesher and culling logic with `proton-core` and validate
  parity between the CPU and GLES paths.
- **Later:** desktop GL 1.1 emulation and launcher lifecycle for the Zalith
  plugin, then version coverage from 1.12.2 up and down.

Progress is tracked by tested capabilities, not by the existence of an APK or a
screenshot. GPL-3.0-only; see [LICENSE](LICENSE).
