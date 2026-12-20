# Proton Renderer

Proton Renderer is a voxel renderer project in two parts:

1. **`web/` — a runnable, testable renderer.** A complete CPU voxel renderer with
   chunk streaming, greedy meshing, baked ambient occlusion, frustum culling,
   procedural texturing, fog, water, physics and block editing. It runs in any
   browser or in Node, is covered by 76 automated tests and renders to PNG for
   visual inspection. **This is the part you can launch right now.**
2. **`crates/` + `zalith-plugin/` — an Android/Zalith backend in Rust.** An
   experimental GL ABI forwarding library and renderer pipeline intended for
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
npm test             # 76 tests: meshing, culling, physics, golden frames, DOM boot, touch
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

### Play it on a phone

The renderer has on-screen controls (left stick to move, drag to look, buttons for
break / place / fly / up / down), and two downloadable builds are published:

| Download | What it is |
| --- | --- |
| [Proton-Renderer-demo.apk](https://github.com/kushaladhikari982648-lgtm/Proton-renderer/releases/download/renderer-apk-nightly/Proton-Renderer-demo.apk) | The **working renderer** as a standalone Android app. Install, open, play. No permissions, no network, no Minecraft. |
| [Proton-Zalith-Prototype-debug.apk](https://github.com/kushaladhikari982648-lgtm/Proton-renderer/releases/download/zalith-plugin-nightly/Proton-Zalith-Prototype-debug.apk) | The **Zalith renderer-plugin** package (engineering test — see the warning below). |
| `web/dist/proton-renderer.html` | Single-file build of the same renderer; double-click to play, no server needed. Build with `node web/tools/bundle.mjs`. |

The demo APK is built by `.github/workflows/renderer-apk.yml`, which runs the test
suite, bundles the renderer into one HTML file, assembles the APK and verifies its
signature and contents before publishing.

**The demo APK is not a launcher renderer.** PojavLauncher, FCL, Mojo and Zalith
run Minecraft's Java Edition through a GL translation layer — `libGL.so`
implementations such as GL4ES, MobileGlues, ANGLE or Virgl, chosen inside the
launcher. Proton's Rust work is a partial one of those, not an app.

## Rust backend (Android / Zalith)

Status: **experimental, unverified, not usable as a Minecraft renderer.**

A downloadable plugin APK exists (`zalith-plugin-nightly` release, built by
`.github/workflows/zalith-plugin-apk.yml`). It installs and declares the
`zalithRendererPlugin` descriptor so a launcher can discover it, and its
`libproton_renderer.so` forwards the GLES core ABI to the system driver. On top of
that forwarding it carries a desktop GL 1.1 fixed-function emulation compiled in
and enabled: state and matrix stacks with per-draw uniform upload, client arrays,
display lists, lighting/fog/alpha test with a generated GLSL ES 3.00 shader pair,
`glBegin`/`glEnd` batches drawn through a streaming VBO, and a desktop-GLSL
translator (still off unless `PROTON_EXPERIMENTAL_GLSL=1`). It still has no EGL
context creation of its own and none of that path has run on a GPU or a device, so
Minecraft 1.12.2 still fails its `GL11` capability check — the blocker documented
below. Producing a working equivalent of MobileGlues or GL4ES means closing those
gaps and validating them on a real device; that work has not been done.

- A Zalith legacy/FCL-style plugin APK descriptor with build and validation
  scripts. CI has built and checked a non-discoverable debug APK for `arm64-v8a`
  and `armeabi-v7a`; launcher installation and game loading remain unverified.
- A GLES forwarding library, `libproton_renderer.so`, with GLES core exports,
  desktop `glClearDepth`/`glDepthRange` conversions, and the desktop GL 1.1
  fixed-function entry set (matrices, client arrays, display lists, lighting/fog/
  alpha test, `glBegin`/`glEnd`) behind `experimental-fixed-state`, which the
  shipped APK compiles in and enables. Exported functions do not imply desktop GL
  support.
- Prototype render graph, chunk meshing and storage, a bounded mesh worker,
  frustum culling, and GLES triangle and atlas-textured world rendering that does
  not load Minecraft worlds or assets.
- An offscreen ANGLE/SwiftShader GLES 3.1 software test passes pixel readback and
  cleanup checks with recreated contexts. That is **not** a native GLES 2,
  PowerVR, Android, Zalith or Minecraft launch test.

### Known blocker

Minecraft 1.12.2 crashed with `GL11 not supported` in
`ContextCapabilities.initAllStubs` on a PowerVR GE8300 / Android 9 device using
LWJGL 2.9.4, `LIBGL_ES=2` and `POJAV_RENDERER=opengles2`, logged together with
`Couldn't set pixel format`.

**Diagnosed.** It is one event, not two. LWJGL's generated `ContextCapabilities`
builds a single boolean AND-chain over all 229 function addresses of `GL11`
(`src/templates/org/lwjgl/opengl/GL11.java`, LWJGL 2.9.4) and throws
`GL11 not supported` if any one of them is zero; `Display.create` propagates it,
and Minecraft logs `Couldn't set pixel format` around the same exception. The
library answered 112 of the 229 names.

**Addressed, not yet verified.** `crates/proton-compat/src/gl11_entry.rs` exports
the missing 117: real conversions for the attribute widths desktop GL specifies
(`glColor3b`, `glNormal3i`, `glVertex3i`, `glRect*`, …), honest answers for
`glAreTexturesResident`/`glRenderMode`, and — for calls GLES cannot express at
all (evaluators, selection/feedback, raster and pixel-transfer operations,
stipple, texture generation, clip planes, 1D textures, attribute stacks) — an
exported symbol that is **counted** (`gl11_ignored`) and logged once by name
rather than faked. Whether that lets Minecraft past capability detection has not
been observed on a device. Reporting a working renderer still requires closing
the remaining gaps, not hiding them: do not spoof a desktop version string.

The GLSL translator and the fixed-function state, client-array, display-list and
shading pipelines that feed its compatibility uniforms and attributes now exist and
are unit-tested, but EGL context management and any device validation do not, so
the blocker stands.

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
4. **Desktop graphics and shaders:** the GLSL side now has a translator
   (`crates/proton-compat/src/glsl.rs`): `#version 100`–`150` to GLSL ES 3.00,
   legacy qualifiers, the `texture2D` family, `gl_FragColor`, and the
   fixed-function built-ins (`gl_ModelViewProjectionMatrix`, `gl_Vertex`,
   `gl_TexCoord[]`, `ftransform()`, …) rewritten to generated `proton_`
   declarations. It is unit tested, including a medium fog + two-sampler +
   lighting shader pair, and covered for link-time varying pairing between
   stages.
   The state side now exists too (`crates/proton-compat/src/fixed_state.rs`):
   modelview/projection/per-unit-texture stacks, `glTranslate`-family
   composition, derived MVP and inverse-transpose normal matrices, current
   colour/normal/texcoords, and `draw_plan` producing the exact uniform and
   attribute bindings for a translation. With `--features experimental-fixed-state`
   the desktop entry points (`glMatrixMode`, `glTranslate*`, `glColor*`, …) drive
   that state, and `proton_state_flush(program)` uploads the plan through the
   crate's GLES forwarders with a per-program location cache.
   A draw path now flushes that state automatically: `glUseProgram` tracks the
   bound program and `glDrawArrays`/`glDrawElements` flush the plan before
   forwarding, with `proton_state_draws()`/`proton_state_flushes()` counters for
   device logs. Flushing stays opt-in so the library changes nothing by default.
   Client arrays (`glVertexPointer`, `glNormalPointer`, `glColorPointer`,
   `glTexCoordPointer`, `glEnableClientState`, `glClientActiveTexture`) are
   tracked and bound to the program's `proton_*` attributes on each draw, so
   `proton_Vertex` carries real geometry; disabled arrays fall back to
   current-state constants. Display lists are compiled into translated
   operations and replayed through that same state pipeline
   (`glGenLists`/`glNewList`/`glEndList`/`glCallList`/`glCallLists`/`glListBase`/
   `glIsList`/`glDeleteLists`), with counters for lists the recorder could not
   capture completely and for `glBegin` blocks it cannot submit yet.
   Fixed-function shading is modelled too: lighting (`glLight*`, `glMaterial*`,
   `GL_COLOR_MATERIAL`, `glShadeModel`), fog and the alpha test, each with a CPU
   reference of its equation, plus `fixed_shader::generate` which emits a complete
   GLSL ES 3.00 vertex/fragment pair for program 0 (transform, lighting, one
   texture unit with `q` division, fog, `discard`-based alpha test). A host pulls
   that source out with `proton_fixed_shader_vertex`/`_fragment` and links it
   itself. The shipped nightly APK now compiles that pipeline **in and active**,
   prints a `proton:` diagnostics line with a runtime on/off switch, and the
   packaging check asserts the pipeline symbols are exported in both ABIs.
   `glBegin`/`glEnd` immediate mode is part of that build too: one .so now exports
   the whole desktop GL 1.1 call set the layer models, and completed batches are
   either handed to a host-installed submitter or drawn by the layer itself
   through a streaming VBO and the pre-transformed shader variant.
   **Still missing:** a submission path for `glBegin` batches replayed from a
   display list (they are counted in `list_unsupported`), packing client arrays
   into buffers for drivers that refuse client memory, spot lights/attenuation and
   multi-texture, per-context rather than thread-local state, a GLES 2 fallback,
   EGL context management, and folding the legacy recorders' parallel matrix
   stacks onto `FixedState`.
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
