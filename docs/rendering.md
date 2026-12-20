# Renderer integration

There are two renderers in this repository.

## 1. Runnable CPU renderer (`web/`)

The renderer you can run, test and measure today. It lives in `web/` and needs
only Node 20+: `cd web && npm start`, then `npm test` for the 69-test suite.
See [web/README.md](../web/README.md) for the architecture and limitations.

The rest of this document describes the Rust/GLES host API, which is a separate,
unverified path.

## 2. Rust / GLES host API


This is a host-driven GLES rendering path, not a Minecraft launcher integration.
See `crates/proton-gl/examples/egl_smoke.rs` for a compiled, offscreen example
that creates a context, loads GL functions, uploads and draws a world, tests
worker results, and tears down resources.

## Lifecycle

1. Create a GLES 2+ context and make it current. Populate `Gl` with the correct
   entry points for that context. On GLES 3, create and bind a VAO. Configure a
   complete framebuffer, viewport, depth/culling/blend state, and unpack state.
2. Construct an `AtlasLayout` and upload a tightly packed RGBA8 `AtlasTexture`.
   Rows and tile numbers start at the bottom. Atlas data, mapping from block ID
   and face to tile, and resource ownership are the host's responsibility.
3. Populate a `ChunkWorld` with 16-cubed chunks. Nonzero IDs currently mean
   opaque cubes; missing neighbors are air. Create a `WorldRenderer` attached to
   this particular world and atlas layout.
4. Each frame, choose one of the following preparation paths:
   - Call `WorldRenderer::sync` with a maximum number of uploads. It scans
     revisions, meshes and uploads synchronously on the current-context thread.
   - Take `ChunkWorld::snapshot` copies, submit them with `MeshWorker::try_submit`,
     poll `try_receive`, and submit completed builds with
     `WorldRenderer::upload_mesh` on the current-context thread. Track queued
     positions/revisions in the host, retry full queues, and cap uploads per
     frame. `UploadResult::Stale` means the world changed and the result was
     intentionally discarded. To retire unloaded buffers in this mode, also call
     `sync` with a zero upload budget.
5. Call `draw` with the same world and atlas, a chunk-coordinate origin, and an
   OpenGL column-major view-projection matrix expressed relative to that origin.
   For example, if the camera is at world block position `(origin * 16) + local`,
   the view matrix must use `local`, not the absolute world position. `DrawStats`
   reports drawn, culled, pending and out-of-range chunks. Chunks with stale or
   missing buffers are intentionally not rendered until rebuilt.
6. Before context destruction, explicitly destroy `WorldRenderer` and then the
   atlas while the correct context is current. After actual context loss, do not
   call GL deletion on old names: discard old handles and recreate resources in
   the new context. Dropping handles without destruction leaks their GL names
   until the owning context is destroyed.

Changing block-to-tile mapping requires `WorldRenderer::invalidate` followed by
rebuilds. Neither renderer methods nor the worker restore host GL state. A worker
contains bounded job/result queues, but snapshot creation copies up to seven
chunks, and worker shutdown can wait for an in-flight mesh. Upload counts bound
neither time nor driver stalls. The synchronous path sorts chunk coordinates and
can starve later chunks under sustained edits. GPU fences, asynchronous shared
contexts, transparency, lighting, texture packs, actual Minecraft blocks and
version shims remain future work.
