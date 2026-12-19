# Proton Renderer

Proton Renderer is a Rust-based **work-in-progress renderer and Zalith plugin**.
It is **not currently a usable Minecraft renderer**. The goal is a plugin,
not a replacement launcher, supporting Minecraft 1.0 through 26.4.1 where the
Minecraft release, launcher, Java runtime, device and graphics driver allow it.
No version in that range is currently verified to launch with Proton. Universal
compatibility or crash-free operation on all devices cannot be guaranteed.

> **Known blocker:** Minecraft 1.12.2 has been reported to crash with
> `GL11 not supported` at `ContextCapabilities.initAllStubs` on a PowerVR
> GE8300 / Android 9 device using LWJGL 2.9.4, `LIBGL_ES=2` and
> `POJAV_RENDERER=opengles2`. The crash has **not been fixed or reproduced on
> the device by the project**. The current library forwards the real GLES
> version string and lacks much desktop GL 1.1 functionality. LWJGL's desktop
> capability detection and the missing compatibility implementation are likely
> involved, but the report alone does not establish the complete root cause.

The normal plugin build is intentionally **not discoverable** in Zalith. An
[older experimental debug prerelease](https://github.com/kushaladhikari982648-lgtm/Proton-renderer/releases/tag/nightly-20261219-6578502)
was made discoverable for testing, but **cannot be considered a working Minecraft
renderer**, predates recent changes, and should not be used to judge performance.
It is a single prerelease, not an automatically published nightly build.

## What is implemented and tested

These are prototype components and targeted fixes, **not proof that Minecraft
launches or runs**:

- A Zalith legacy/FCL-style plugin APK descriptor and Android build and validation
  scripts. CI has built and checked a nondiscoverable debug APK for `arm64-v8a`
  and `armeabi-v7a`; launcher installation and game loading remain unverified.
- A Rust GLES forwarding library, `libproton_renderer.so`, with GLES core exports,
  desktop `glClearDepth` and `glDepthRange` conversions, and lookup for exported
  shim functions. Exported functions do not imply underlying driver support or
  desktop GL compatibility. Custom resolver results are not cached across
  contexts, and missing function lookups can be retried.
- An **opt-in experimental** legacy immediate-mode recorder, context registry,
  selected matrix, vertex, color and texture-coordinate calls, and an explicit
  host/GLES drawing bridge. This is not wired into Zalith's EGL lifecycle and is
  not a complete GL 1.1 implementation.
- Experimental legacy drawing restores the program, array-buffer and texture
  bindings it changes, plus vertex attribute 0–2 descriptors and enable states.
  GLES 3 hosts must provide a dedicated VAO; other GL state remains host-owned.
- A narrowly scoped, opt-in GLSL 1.50 source adaptation experiment; it is not a
  general desktop shader translator and is not enabled in the plugin.
- Prototype render graph, chunk meshing and storage, bounded worker, frustum
  culling, and GLES triangle and textured world rendering. These do not load
  Minecraft worlds or assets.
- Rust workspace and experimental-feature tests and Clippy have passed. An
  offscreen ANGLE/SwiftShader GLES 3.1 software test passed pixel readback,
  selected shader and legacy drawing tests. It is **not** a native GLES 2,
  PowerVR, Android, Zalith or Minecraft launch test. Miri has not been run.

## In progress and what still needs fixing

The items below are development work, **not completed fixes**, and no background
job or automatic release is implied:

1. **GL11 launch crash and desktop OpenGL:** reproduce with the affected
   launcher/runtime, capture EGL and GL version/provider details, implement and
   test the missing desktop GL 1.1 entry points and their actual behavior, and
   ensure LWJGL capability detection accurately reflects the implementation. The
   separate NativeActivity diagnostic now logs its EGL vendor/version and GLES
   vendor/renderer/version/GLSL version to help collect device evidence; this is
   not a Zalith reproduction. Do not spoof a desktop version or use empty stubs
   to mask missing functionality.
2. **Launcher and EGL integration:** connect context creation, make-current,
   thread switching, surface changes, context loss and destruction to the
   renderer's state; make GL procedure resolution use the same provider as EGL.
   Confirm behavior for the actual Zalith and LWJGL versions in use.
3. **GL state and resource safety:** the experimental legacy draw path now saves
   and restores attributes 0–2 as well as its program, buffer and texture bindings;
   its EGL smoke test checks enabled state, format, buffer and pointer restoration.
   A dedicated VAO is still required on GLES 3, other scene renderers still modify
   state, and resource lifetime, cleanup, error handling and multithreaded context
   ownership need further validation.
4. **Desktop graphics and shaders:** implement the fixed-function features,
   client arrays, display lists, textures and modern desktop GL/GLSL behavior
   actually required by each target version. GLES 2 devices need a supported
   fallback; higher GLES versions cannot be assumed on every device.
5. **Plugin packaging and release:** test discovery, installation, ABI matching,
   signing, upgrades and loading on real Android devices. Keep discovery disabled
   until a renderer can pass the launch and stability gates. Do not present the
   standalone diagnostic app as a plugin.

## Roadmap

- **First launch target:** Minecraft 1.12.2 with Zalith and LWJGL 2 on the reported
  PowerVR GE8300 / Android 9 device. Fix the GL11 failure, reach a world, exercise
  rendering and lifecycle changes, and collect logs and crash evidence.
- **Version coverage:** add and test earlier and later Minecraft versions in
  stages, including their actual Java, LWJGL, desktop GL and shader requirements.
  The requested 1.0–26.4.1 range is a goal, **not a support claim**.
- **Device coverage:** test real low-end and other physical GPUs, including
  genuine GLES 2 and GLES 3 implementations; add device-specific fallbacks only
  after validation. ARM64 and ARMv7 builds alone do not establish compatibility.
- **Quality and performance:** add adaptive quality, resource management and
  reproducible physical-device benchmarks against MobileGlues and LTW. Do not
  claim FPS, memory or startup improvements without controlled measurements.
- **Future backend:** investigate Vulkan only after the integration and
  correctness foundations are in place; Vulkan is not implemented today.

Progress is tracked by tested capabilities, not by the existence of an APK.
See the [plugin details](zalith-plugin/README.md), [architecture](docs/architecture.md),
[integration guide](docs/rendering.md), and [benchmarking guide](docs/benchmarking.md).

## Build and test

Install Rust 1.70 or newer, then:

```sh
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo +nightly miri test -p proton-core
```

`scripts/build-desktop.sh` builds release binaries and libraries. The optional
`scripts/build-android.sh` compiles the library crates for arm64-v8a and
armeabi-v7a with Rust Android targets, cargo-ndk, and an installed Android NDK;
it does not package an APK. A separate NativeActivity smoke
app and debug APK build script are described in [android/README.md](android/README.md).
Android CI has built and checked debug artifacts; neither the plugin nor the
standalone diagnostic has been validated as a Minecraft renderer on a device.
To build a Zalith plugin APK for launcher-discovery testing, use
`./scripts/build-zalith-prototype.sh --discoverable`; it remains an incomplete
prototype and Minecraft startup may crash. The experimental nightly workflow
uploads the APK and checksum as a short-lived Actions artifact and does not
create a GitHub release.

The default tests need no GPU. For the opt-in Linux EGL integration smoke test,
install EGL development libraries and an EGL/GLES implementation (for example
Mesa with a surfaceless software driver), then run:

```sh
EGL_PLATFORM=surfaceless cargo run -p proton-gl --features egl-smoke --example egl_smoke
```

Optionally, build `proton-compat` and set `PROTON_GLES_SHIM` to the absolute
path of its shared library when running this command to exercise the prototype
GL forwarding boundary. This does not test Minecraft or Zalith.

The test requests GLES 2 and 3 contexts, draws a triangle and generated chunk,
reads triangle, debug, textured chunk and world pixels, checks culling, stale
worker results, retry and deletion, probes capabilities, and recreates contexts.
It prints the actual GL version: a driver may return a higher version than
requested. It does not exercise real context loss or Android. For ANGLE built
with its Vulkan SwiftShader backend, `PROTON_EGL_ANGLE=1` selects that backend
instead of the default display; install/configure ANGLE and its Vulkan software
implementation separately. `cargo clippy --workspace --all-targets --all-features
-- -D warnings` additionally checks the optional smoke example.

The host owns the context and constructs the `proton_gl::Gl` table. It must
clear pending GL errors before creating renderers, set framebuffer, viewport and
other state, and explicitly destroy resources with the owning context current.
GLES 3 hosts must bind a VAO. The world and chunk renderers modify GL bindings
and attributes without restoring them. The experimental legacy backend restores
program, array-buffer, texture, and attribute 0–2 state, but requires a dedicated
VAO on GLES 3 and does not preserve every GL state. See API safety contracts;
after real context loss, abandon the old handles instead of issuing GL calls
through them.

## Current limitations

Chunk meshing currently treats every nonzero block as a full opaque cube. The
sparse world tracks revisions and loaded boundary neighbors; missing chunks
are treated as air. `WorldRenderer` detects changed chunks, uploads within a
count budget, skips stale meshes, retires removed buffers and culls current
meshes. Meshes can also be built by a bounded worker and submitted with revision
checks; snapshot copies, GL uploads and rendering still occur on the caller's
thread. Upload budgets do not guarantee latency, and coordinate-sorted scheduling
can starve distant chunks under continuous edits. The textured
path uses a host-provided RGBA atlas with nearest sampling and per-face tile
mapping; no Minecraft asset handling is provided. GLES 2 fragment precision may
cause artifacts with large atlases on some hardware. Both chunk renderers expand
indices on the CPU and do not implement batching, transparency, lighting,
automatic resource streaming, or render-graph integration. `WorldRenderer`
requires a camera-relative origin and skips chunks more than about 8.4 million
blocks away, reporting them in `DrawStats`. It does not preserve GL state. The graph orders logical
whole-resource access but does not allocate GPU resources or issue GPU barriers.

An offscreen ANGLE/SwiftShader GLES 3.1 software run passed textured pixel and cleanup
checks for requested GLES 2 and 3 contexts. This is not a native GLES 2 driver,
physical GPU, Android, context-loss, performance or compatibility validation.
A Rust benchmark analysis tool accepts externally captured frames; see
[benchmarking](docs/benchmarking.md). No FPS, VRAM, startup, frame-time, or
Minecraft-version claims have been measured; the requested targets remain goals. GPL-3.0-only; see [LICENSE](LICENSE).
