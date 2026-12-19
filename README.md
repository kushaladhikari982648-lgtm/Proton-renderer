# Proton Renderer

Proton is an early Rust rendering-engine prototype, **not yet a usable Minecraft
renderer**. It contains a resource-aware render graph, CPU opaque-block chunk
meshing, sparse chunk storage and a bounded CPU meshing worker, plus GLES
triangle, debug-colored and atlas-textured world drawing with frustum culling and
GLES capability probing.
It does not yet load Minecraft worlds, texture assets, shader packs or launchers.
A [Zalith Launcher 2 plugin prototype](zalith-plugin/README.md) is under
construction; it is not discoverable by default and cannot run Minecraft. See
[architecture and roadmap](docs/architecture.md), and [integration guide](docs/rendering.md).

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
Android builds and the app have not yet been verified here.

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
GLES 3 hosts must bind a VAO. GL bindings and attributes are modified and not
restored. See API safety contracts; after real context loss, abandon the old
handles instead of issuing GL calls through them.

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
