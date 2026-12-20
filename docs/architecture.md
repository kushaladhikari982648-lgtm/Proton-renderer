# Proton Renderer: architecture and staged plan

## Status and boundaries

This is a design and an initial proof-of-concept, not a completed renderer.
Implemented: resource-aware CPU render-graph scheduling, opaque block meshing,
sparse chunk revision tracking, bounded CPU-worker meshing, GLES capability querying and triangle,
debug and atlas-textured chunk draw paths using host-supplied
function pointers. An opt-in Linux EGL smoke example validates pixel readback
and cleanup with recreated software contexts. CI builds and statically checks a
renderer-plugin debug APK on every push and publishes it as a pre-release, but
there is no launcher hook verified on a device, no Minecraft integration, no
physical-GPU validation and no benchmark result yet. An unvalidated NativeActivity
smoke app is also included. Proposed modules below are not implemented unless
stated otherwise.

## Intended workspace

- **proton-core** (started): graph compilation and execution; later frame
  scheduler, resource lifetime tracking and device-independent handles.
- **proton-gl** (started): GLES capability discovery and tiered command backend.
  Presently draws a buffered triangle and debug-colored or atlas-textured chunk meshes; reported tiers do not yet select different render paths.
- **proton-vk** (future, optional): Vulkan backend behind the same resource and
  scheduling contracts; no claim of GLES feature equivalence.
- **proton-shader** (future): frontends, validation, lowering and cached output.
- **proton-compat** (started): GLES core ABI forwarding, a desktop GL 1.1
  fixed-function emulation (state, client arrays, display lists, lighting/fog/
  alpha test, immediate mode) and a token-level desktop GLSL to ES 3.00
  translator; EGL lifecycle, per-version adapters and any device validation
  remain future work.
- **proton-jni** (future): narrow JNI/launcher boundary and lifecycle handling.

## Render graph and frame lifecycle

Today passes have graph-scoped handles, explicit ordering edges and declared
whole-resource accesses. Write/read, read/write and write/write hazards imply
edges in pass insertion order; an unimported resource must be written before it
is read. An explicit edge conflicting with this order results in a cycle. Imported
resources are assumed initialized by the host on every execution. Compilation
and read validation happen before execution, and pass errors stop subsequent
work. The deterministic FIFO topological sort recompiles and allocates every
execution. These are logical dependencies only: no GPU resource creation, memory
barriers, subresource hazards, or synchronization are provided. The host is
responsible for making callback work and GPU lifetimes safe.

Next: typed generational GPU resource handles, subresource access declarations,
backend barriers, cached compiled schedules, transient lifetime analysis and
aliasing. A frame scheduler should bound frames in flight and retire resources
after GPU completion. Record deterministic CPU work separately from context-bound
submission; never assume CPU callback completion means GPU completion.

## Prototype chunk path

A 16-cubed block array meshes nonzero IDs as opaque full cubes, eliminating
internal and caller-specified neighbor-boundary faces. Missing neighbors are a
host policy and require remeshing on changes. It emits positions, normals, UVs,
block IDs and 32-bit indices with outward winding. The debug GLES renderer expands
indices to a position/color buffer for GLES 2 compatibility and applies a host
MVP matrix. The debug colors are not textures; faces have no lighting or transparency.
The optional textured path maps a host-provided RGBA atlas to block faces with
nearest filtering; it does not load Minecraft textures. `ChunkWorld` stores
sparse chunks, meshes against loaded neighbors, and tracks independent mesh
revisions. `WorldRenderer` shares a shader across chunk buffers, synchronizes a
bounded number of revisions per call, retires removed buffers and frustum-culls
camera-relative bounds. Stale or unbuilt chunks are skipped, and chunks beyond
the f32-safe camera-relative range are counted rather than drawn inaccurately.
Each frame traverses and sorts all loaded revisions; continuous edits can starve
later coordinates. Upload and meshing on the synchronous path can block the
calling thread; a count budget is not a frame-time guarantee.

Alternatively, a bounded single `MeshWorker` can build cloned immutable chunk
and neighbor snapshots off-thread. `WorldRenderer::upload_mesh` rejects stale
world identities/revisions before making GL calls. The host schedules requests,
handles full queues and limits uploads; snapshot copies, GL submission and
buffer retirement are still synchronous, and dropping the worker may wait for an
in-flight build. These paths favor clarity over target memory and speed, and no
performance claims follow from them.

## Memory, uploads, and visibility (planned)

GPU objects need context/device-bound ownership, generation checks and deferred
retirement after fences. The current triangle uses explicit `destroy` rather than
a destructor because a GL context may not be current during drop. A future
context-owned deletion queue may provide RAII safely. Persistent mapping is an
extension-dependent optimization; otherwise use fenced ring buffers, with
bounded staging and backpressure. Upload worker threads can prepare CPU data;
GL uploads require a properly synchronized shared current context, or bounded
render-thread submission when sharing is unavailable. Never promise that all
uploads avoid render-thread cost. Measure allocator alternatives before choosing a
mobile global allocator; frame arenas must not outlive in-flight references.

Select ETC2/ASTC only if format and device support are established, keeping
fallbacks for GLES2. Chunk frustum culling is integrated into the prototype world path; HZB occlusion,
tile visibility and chunk/entity LOD are planned, with conservative visibility to avoid missing geometry. Dynamic
resolution and quality scaling require hysteresis, bounded changes and frame-time
measurement; an FPS cap trades latency for power rather than equalizing devices.

## Shader pipeline (planned)

Parse and validate supported GLSL dialects, lower to an intermediate form,
translate to the selected GLES profile, and test semantic equivalence. SPIR-V
may be used where tooling and input semantics support it; it does not make all
legacy GLSL or shader packs automatically translatable. Apply precision inference,
constant folding and dead-code elimination only when correctness is preserved.
Cache keys must include source and include hashes, defines, translator version,
target features, GPU/driver identity and relevant options. Treat program binaries
as untrusted driver-specific cache entries: validate lengths, recover from failed
loads and fall back to source compilation. UBOs require GLES3 or extensions;
GLES2 needs uniform fallback. Iris/OptiFine support is an explicitly scoped and
tested subset, not a compatibility promise. Cold compilation under 500 ms is
an unverified target, especially with an empty cache.

## Zalith integration status

A separate `zalith-plugin/` prototype uses the legacy Zalith/FCL renderer
metadata format and builds a package with `libproton_renderer.so`. Discovery is
disabled by default. The library forwards GLES core ABI calls where the driver provides them and
must not be used for Minecraft: desktop GL semantics, general GLSL translation, dynamic
procedure resolution, launcher EGL/provider behavior and compatibility tests
remain unimplemented. See `zalith-plugin/README.md` for source references and
explicit limitations. An opt-in GLSL 1.50-to-ES 3.00 source rewrite handles only
a narrow smoke-test subset; it is not a general translator. The standalone
Android smoke app is not the plugin.

## Compatibility and integration (planned)

Detect Minecraft version from reliable launcher-provided metadata, select a
version adapter, and reject unknown or unsupported variants explicitly. Legacy
immediate/fixed-function emulation, VBO-era interfaces and modern shader/render
APIs require separate adapters; version number alone is not a complete API
contract. Test 1.0, 1.7.10, 1.8.9, 1.12.2, 1.16.5, 1.20.4, 1.21.x and 26.x
against actual supported builds, documenting precise patch versions and launcher
configurations. JNI must manage JVM/thread attachment, references, context
lifecycle and exception boundaries; no unwinding across FFI. Interception and
TOML per-device presets are future work. Desktop and Android library build
scripts exist; Android requires the NDK, cargo-ndk and Rust Android targets,
and remains untested here. The NativeActivity smoke app has a debug APK build
script but has not been built or tested on Android; it is not a JNI launcher bridge.

## Measurement and release gates

Targets (2x MobileGlues FPS, half LTW VRAM, 60 FPS at 8 chunks on specified
low-end devices, <2 ms frame-time variance and <500 ms cold startup) are
hypotheses, not demonstrated results. Define the statistical meaning of
variance before accepting that target. Identical performance on different
hardware is not physically assured. Compare matching versions, worlds, camera
paths, render distance, display resolution and quality; record renderer and
launcher revisions, GPU/driver, clocks, power/thermal state and settings. Use
real devices including Snapdragon 4xx and Mali-G52 devices, randomized repeated
runs, warm and truly cold cache trials, thermal stabilization and raw per-frame
timings. Report median FPS, frame-time percentiles and dispersion, startup
latency, memory methodology/availability and confidence intervals. Android GPU
memory counters can be vendor-specific; do not compare unlike estimates.
Publish raw data and harness configuration; iterate on measured bottlenecks.
`proton-bench` analyzes externally captured frame times and optional memory and
startup values, but does not run scenes or capture counters. Its input and
limitations are documented in `docs/benchmarking.md`. No baselines exist yet.

## Validation milestones

1. Continue validating on native GLES2/GLES3 drivers and Android: readback,
   cleanup, failure paths, real context loss and physical-GPU behavior. The
   software ANGLE test reported GLES 3.1 for both requested context versions.
2. Add GPU barriers and backend tests, integrate actual Minecraft assets and
   build a measurable, textured world-rendering path.
3. Introduce shims, shader translation, launcher integration and version matrix
   incrementally, with visual regression tests per supported combination.
4. Run clippy with warnings denied, Miri on pure Rust core, and audit every FFI
   safety boundary. Benchmark on physical hardware before making any claims.
