# Zalith Launcher 2 renderer plugin prototype

**Not a usable Minecraft renderer. Do not select this prototype to launch a
world.** The debug package is deliberately **not discoverable by default**:
`zalithRendererPlugin` is false. It exists to develop the native-library and
packaging boundary without making a broken renderer appear in the user's list.
There is no launcher, UI, Minecraft integration or performance claim here; the
only published build is the engineering pre-release described below.

`proton-compat` builds `libproton_renderer.so` for both Android ABIs. Its GL ABI
exports GLES core 2.0 through 3.2 ABI forwarders to the system GLES driver.
These entry points only work when the current provider implements them; an
exported symbol is **not** a capability claim.
It returns the driver's actual version and does not claim desktop OpenGL. It
has no EGL implementation, no complete GLX support, no general shader compiler
(only the token-level translator described below) and no Minecraft support.
Legacy fixed function is emulated for the GL 1.x subset the pipeline models —
see "Fixed-function state pipeline" and the sections after it — and none of that
path has run on a GPU or a device. Its
`glXGetProcAddress` and `glXGetProcAddressARB` return shim wrapper addresses only;
they are not proof of driver or desktop GL capability. Two
desktop depth functions are translated to their GLES float equivalents; this is
only a small initial part of a compatibility layer. Android
launcher GL/EGL library loading and same-provider behavior have not been tested.
When system GLES is not the active provider (e.g. ANGLE), forwarding to it is
not valid. A host can explicitly provide a resolver **before any call** using
`proton_renderer_set_resolver`, but Zalith has not been shown to call it. Custom resolver results are
resolved per call rather than cached across contexts; a missing symbol can be
retried. This does not select the right provider automatically, and the system
backend selection itself is still process-wide.

## Protocol and scope

The initial descriptor follows the legacy Zalith/FCL metadata reader in
ZalithLauncher2 revision `51ad6fb6981445d9af6f782fcb96cae70f48bc89`:
`zalithRendererPlugin`, `des`, `renderer` (`id:GL library:EGL library`) and
`pojavEnv`. The launcher loads the APK's `nativeLibraryDir` and library. The
newer `fclPlugin_V2` format is not implemented here. Metadata alone does not
make an incomplete GL wrapper compatible. No Minecraft version range is claimed.
Different Zalith versions or forks may require different integration.

Sources inspected:
- https://github.com/ZalithLauncher/ZalithLauncher2/blob/51ad6fb6981445d9af6f782fcb96cae70f48bc89/ZalithLauncher/src/main/java/com/movtery/zalithlauncher/game/plugin/renderer/RendererPluginManager.kt
- https://github.com/ZalithLauncher/ZalithLauncher2/blob/51ad6fb6981445d9af6f782fcb96cae70f48bc89/ZalithLauncher/src/main/java/com/movtery/zalithlauncher/game/plugin/renderer/RendererPlugin.kt

## Build and discovery-only testing

With JDK 17, Gradle 8.9, Android SDK 35/build tools, Android NDK, cargo-ndk and
Rust Android targets installed (see `android/README.md`), the normal build stays
nondiscoverable:

```sh
./scripts/build-zalith-prototype.sh
```

For a **private launcher-discovery check only**, explicitly opt in:

```sh
./scripts/build-zalith-prototype.sh --discoverable
```

This enables the Zalith legacy renderer-plugin descriptor so the package can
appear in the launcher. It does **not** make the renderer functional: Minecraft
startup/rendering is unsupported and may crash. Do not use it for a world you
care about. Both commands produce the debug APK at
`zalith-plugin/app/build/outputs/apk/debug/app-debug.apk`; the build script checks
the descriptor mode, signature, ABIs and exported symbols. Keep debug builds
private; do not publish them. The standalone smoke app under `android/` is a
separate diagnostic, not this plugin.

`.github/workflows/zalith-plugin-apk.yml` builds the discoverable APK and its
SHA-256 on `arena/46e9412f-proton-renderer` or on manual dispatch, and publishes
them to the `zalith-plugin-nightly` **pre-release** so they can be installed
without access to Actions artifacts. The APK is an engineering test for launcher
discovery and symbol export, not for Minecraft gameplay.

Required before any game-testing APK: documented Zalith GL/EGL loading behavior,
compatible context/provider handling, enough desktop GL and LWJGL entry points,
GLSL translation, legacy/modern version handling, a real-device test suite, and
explicit fallback/error behavior. None are proven by the current unit tests.

## Reproducing the GLES ABI wrappers

The GLES core command signatures in `crates/proton-compat/src/gles_generated.rs`
are generated from Khronos OpenGL-Registry `xml/gl.xml`, revision
`6af574a14089ccfee87efe230ebcdd8742859813`:

```sh
python3 scripts/generate-gles-exports.py /path/to/OpenGL-Registry/xml/gl.xml
python3 scripts/generate-gl-proc-table.py
```

Only core GLES commands are included, not desktop OpenGL commands or extension
entry points. They pass arguments straight through without adapting semantics.
Missing driver functions set a thread-local `GL_INVALID_OPERATION` and return a
zero/null fallback. Calling code must still check the real context version and
extensions. Export tests do not prove the driver provides these functions or
that desktop applications can run.

## Desktop GLSL translation (`proton-compat::glsl`)

`crates/proton-compat/src/glsl.rs` translates desktop GLSL to `#version 300 es`.
It is a token-level rewriter, not a compiler: the preprocessor is not evaluated,
types are not checked, and the GLES driver still compiles the result and reports
its own errors.

Supported:

- `#version 100` through `#version 150` (including `core`/`compatibility`
  profiles). `#version 300 es` passes through untouched; anything else is
  rejected and the original source is submitted unchanged.
- Precision-free source: the translator prepends stage-appropriate precision
  statements (and sampler precision, which ES 3.00 requires).
- `attribute` → `in` (vertex) and `varying` → `out` (vertex) / `in` (fragment).
- The `texture2D` / `texture2DProj` / `texture2DLod` / `texture2DProjLod` /
  `textureCube` / `textureCubeLod` / `shadow2D` family → `texture` /
  `textureProj` / `textureLod` / `textureProjLod`.
- `gl_FragColor` → a declared `out highp vec4`, so fragment shaders keep writing
  their colour. `gl_FragData` is rejected rather than guessed at.
- The fixed-function built-ins an older engine actually uses:
  `gl_Vertex`, `gl_Normal`, `gl_Color`, `gl_MultiTexCoord0..7`, `gl_FrontColor`,
  `gl_TexCoord[]`, `gl_FogFragCoord`, `gl_ModelViewMatrix`,
  `gl_ProjectionMatrix`, `gl_ModelViewProjectionMatrix`, `gl_NormalMatrix`,
  `gl_TextureMatrix[]` and `ftransform()`. Each becomes a `proton_`-prefixed
  name with a generated declaration, because `gl_` names are reserved in GLSL ES.
- `#extension` and `#pragma` lines are dropped; `#define`, `#if`/`#ifdef`,
  `#line` and the rest of the preprocessor are preserved.
- Comments, member access (`object.texture2D`), user identifiers, macros and
  struct members are never rewritten.

`Translation::compat` reports which compatibility inputs the shader depends on
(`matrices`, `attributes`, `varyings`, `frag_color`, `ftransform`), so a host can
bind exactly those.

**What is not done yet:** EGL, device validation, and translation being on by
default. The state those declarations expect does now exist and is uploaded on
each draw (`fixed_state`, `state_entry`, `draw_path`), client arrays and display
lists feed the same pipeline, and lighting, fog and the alpha test are modelled —
see the sections below. Translation itself is still opt-in via
`PROTON_EXPERIMENTAL_GLSL=1` (the older `PROTON_EXPERIMENTAL_GLSL150=1` is still
accepted) and is **not** enabled in the plugin APK: it rewrites `#version 100` to
`#version 300 es`, while the shipped descriptor asks for a GLES 2 context, so
turning it on by default needs a guard on the real context version first.

The unit tests in `glsl.rs` cover simple and medium shaders — a legacy 1.20
vertex/fragment pair with fog, two samplers, a normal-matrix style lighting helper,
conditionals and `discard` — plus rejection cases, comment/member safety and stage
mapping. They run under `cargo test -p proton-compat`.

## Fixed-function state pipeline (`proton-compat::fixed_state`)

A translated shader declares `proton_ModelViewProjectionMatrix`, `proton_Vertex`,
`proton_TexCoord[]` and friends. `crates/proton-compat/src/fixed_state.rs` owns the
desktop-GL state those declarations need and turns it into bindings:

- **Matrix stacks** — modelview, projection and one texture stack per unit
  (`glMatrixMode`, `glPushMatrix`/`glPopMatrix`, `glLoadIdentity`, `glLoadMatrix`,
  `glMultMatrix`, `glTranslate`/`glRotate`/`glScale`, `glOrtho`/`glFrustum`), each
  bounded at 32 entries and failing on overflow/underflow instead of corrupting.
- **Derived matrices** — `modelview * projection` composition for
  `proton_ModelViewProjectionMatrix`, and the inverse-transpose of the modelview
  upper-left 3x3 for `proton_NormalMatrix`, laid out column-major as
  `glUniformMatrix3fv` expects. A singular modelview (zero scale) reports
  `normal_singular` and falls back to the identity rather than emitting NaN.
- **Texture matrices** — one per unit, exposed as a `mat4[8]` array binding.
- **Current attributes** — colour, secondary colour, normal and eight texture
  coordinates, i.e. what `glColor*`, `glNormal*` and `glTexCoord*`/`glMultiTexCoord*`
  set, exposed as the constant values for `proton_ColorIn`, `proton_Normal` and
  `proton_MultiTexCoord0..7`, while `proton_Vertex` is marked `PerVertex`.
- **Plans** — `plan_uniforms`, `plan_attributes` and `draw_plan` combine a
  `glsl::Translation` (which now reports the names it declared) with the state to
  produce exactly the bindings a draw needs.

The values are checkable by hand. With an orthographic frustum of
`(-8..8, -4.5..4.5)` and a modelview translated by `(2, 1, -10)`, the pipeline
reports `clip(origin) = [0.2500, 0.2222, -0.8182, 1.0000]` and a projection matrix
of `0.125`, `0.222`, `-0.020`, `-1.020` — the exact `2/16`, `2/9`, `-2/99`,
`-101/99` values. That output is printed by the `glsl_dump` example and asserted
in the unit tests.

**Not done yet:** EGL lifecycle and any device run. The plan *is* uploaded now:
`state_glue` turns it into `glUniform*`/`glVertexAttrib*` calls behind a
per-program location cache, `glUseProgram` tracks the bound program, and the draw
path flushes before `glDrawArrays`/`glDrawElements`. Client arrays, display lists,
lighting, fog and the alpha test all feed this same pipeline. Two gaps remain: a
`glBegin` batch replayed from a display list has no submission path (counted in
`list_unsupported`), and the matrix stacks still duplicate those inside
`legacy`/`immediate` recorders, so folding them onto `FixedState` for one source of
truth is still pending.

## Desktop entry points and plan upload (`proton-compat::state_entry`)

With `--features experimental-fixed-state`, the crate implements the desktop
fixed-function entry points that write into `FixedState`:

`glMatrixMode`, `glPushMatrix`, `glPopMatrix`, `glLoadIdentity`, `glLoadMatrixf/d`,
`glMultMatrixf/d`, `glTranslatef/d`, `glRotatef/d`, `glScalef/d`, `glOrtho`,
`glFrustum`, `glColor3f/4f`, `glNormal3f`, `glTexCoord2f/4f`,
`glMultiTexCoord4f`, plus two host helpers:

- `proton_state_active_texture(unit)` — selects the texture unit (and therefore
  the texture matrix stack). `glActiveTexture` itself is already a forwarded
  GLES symbol in this crate and cannot be redefined, so hosts call this too.
- `proton_state_reset()` — restore default state when the current context changes.
  State is thread-local, which matches GL's threading rule but does not follow a
  context that migrates between threads.

`proton_state_flush(program)` derives the plan from the current state, uploads
every `proton_*` uniform (including the `mat4[8]` texture matrix array) and the
constant attributes through the crate's GLES forwarders, caches locations per
program, and returns the number of uniforms uploaded. A singular modelview raises
`GL_INVALID_OPERATION` so the undefined normals are visible in a trace instead of
silent.

This feature defines the same symbols as `experimental-legacy-ffi`; the crate
refuses to build with both enabled.

**Still missing before this draws anything:** a draw path (nothing calls
`proton_state_flush` automatically), client arrays (`glVertexPointer` and friends),
display lists, lighting/fog/alpha-test emulation, per-context rather than
thread-local state, and scene capture from those draws.

## Draw-path interception (`proton-compat::draw_path`)

The shim now has a draw path. `glUseProgram` records the bound program, and
`glDrawArrays`/`glDrawElements` count the draw and flush the fixed-function plan
to that program before forwarding to GLES. The flush reuses the same
`state_glue::upload_plan` machinery, with a per-program location cache, so the
steady-state cost is a handful of cached location lookups and the uniform uploads
that actually exist in the program.

Flushing is **opt-in**: it runs only when the crate is built with
`experimental-fixed-state` or the host sets `PROTON_STATE_FLUSH=1`. With it off,
the interceptors only count draws and forward exactly as before, so installing
this build cannot change rendering on its own. Two exported counters make the
path observable in a device log:

- `proton_state_draws()` — intercepted draws on this thread,
- `proton_state_flushes()` — state flushes performed.

Draws with no program bound (the fixed-function pipeline) are counted but not
flushed, since there is nothing to upload to. Only the non-instanced draw entry
points are intercepted; the instanced variants are generated forwarders.

The thread-local state now lives in `fixed_state`, so the entry points and the
draw path share one source of truth, and the GL sink lives in `state_glue`, so
flushing works without the entry-point feature.

**Still missing:** per-vertex data. `proton_Vertex` is reported as `PerVertex` and
nothing supplies it yet — client arrays (`glVertexPointer`, `glDrawArrays` with
pointer state), display lists, lighting/fog/alpha-test emulation, per-context
rather than thread-local state, and enabling translation in the shipped APK. So a
draw now flushes correct state into correct uniforms, but the geometry path is
still the host's own vertex data.

## Why Minecraft said `GL11 not supported` (`proton-compat::gl11_entry`)

The reported device failure was:

```
Couldn't set pixel format
org.lwjgl.LWJGLException: GL11 not supported
```

Both lines are one event. `Display.create` throws, Minecraft logs the first line
around it, and the cause is the second. In LWJGL 2.9.4 the generated
`ContextCapabilities` builds one boolean AND-chain over **every** function address
of `GL11` (`src/templates/org/lwjgl/opengl/GL11.java`, all 229 native names, none
of them `@Optional`):

```java
if (!GL11_initNativeFunctionAddresses(forwardCompatible))
    throw new LWJGLException("GL11 not supported");
```

and each term is `(glAccum = GLContext.getFunctionAddress("glAccum")) != 0 & …`.
**One missing address fails the whole check**, no matter which function is
missing and no matter what the context can actually do. The library answered 112
of the 229 names, so the context was rejected before a single frame was drawn.

`crates/proton-compat/src/gl11_entry.rs` adds the other 117, in three groups:

- **Real conversions.** Desktop GL specifies several widths for the same state and
  the pipeline took only one: `glColor3b/d`, `glColor4b/d`, `glNormal3b/d/i`,
  `glTexCoord1d/2d/3d/4d`, `glVertex2i/3i/4i`, `glRectf/d/i`. These convert
  exactly as the specification says (`byte / 127` clamped, doubles truncated to
  float, `glRect*` as one `GL_QUADS` block of four corners) and call the same
  entry point the float form does. They are unit tested against the same state the
  float forms write.
- **Answers this layer can give honestly.** `glAreTexturesResident` returns true —
  nothing here is ever paged out. `glRenderMode` always reports `GL_RENDER`; there
  is no selection or feedback mode to return to.
- **Calls GLES cannot express.** Evaluators (`glMap*`, `glEval*`), selection,
  feedback and picking names, raster position, `glBitmap`, `glDrawPixels`/
  `glCopyPixels`, pixel transfer and zoom, polygon stipple, texture generation,
  clip planes, 1D textures, and the attribute/client-attribute stacks. They are
  exported so capability detection passes, then **counted**, never faked:

  ```text
  proton: ignored glRasterPos3f (no GLES equivalent)
  ```

  each name logged once, and `gl11_ignored=` in the diagnostics line, with
  `proton_state_ignored_calls()` for a host that wants the number directly.

That counter is the point of the split. The next device capture says which of the
117 the application actually reaches, which is what deciding to implement one of
them has to rest on.

A test walks all 117 names and asserts `glXGetProcAddressARB` returns a non-null
address for each, so a name cannot quietly fall out of the procedure table again,
and `scripts/check-zalith-prototype.sh` checks a sample of them in both ABIs of
the packaged APK.

**What this does and does not settle.** It removes the *address-count* cause of
`GL11 not supported`: LWJGL no longer finds a zero address while building its
capability table. It does not prove Minecraft gets further — the layer still has
no EGL context management, and the capability table it now succeeds in building
describes a GLES context, not a desktop one. The next device log decides. A
`glRasterPos*`/`glPushAttrib` heavy renderer will hit the counted no-ops above and
should expect missing state or geometry there, not silence.


## What this APK contains, and how to test it on a device

The nightly pre-release is built with `--features experimental-fixed-state`, so
the fixed-function pipeline is **compiled in and active**:

- state tracking and uniform upload (`glMatrixMode`, `glTranslate*`, `glColor*`, …),
- client arrays bound to the program's `proton_*` attributes on each draw,
- display lists (`glGenLists`, `glNewList`, `glCallList`, `glCallLists`, …),
- lighting, fog and the alpha test, plus the fixed-function shader generator,
- immediate mode: `glBegin`/`glEnd` with `glVertex*`, `glColor*` and `glTexCoord*`,
- GLSL translation of the application's own shaders — implemented but **off by
  default** (`PROTON_EXPERIMENTAL_GLSL=1`); see the caveat in the GLSL section.
- the whole desktop GL 1.1 entry set LWJGL asks for (229 names), including the
  ones GLES cannot express, which are counted rather than faked — see below.

`scripts/check-zalith-prototype.sh` verifies those symbols are exported in both
ABIs, so a suspicion that "the feature was not actually compiled in" is checkable
from the APK itself.

### Immediate mode (`glBegin`/`glEnd`)

The `glBegin` family used to exist only behind `experimental-legacy-ffi`, which
required the host to create and bind a context object before any call worked —
useless for an application that simply calls `glBegin`. It is now part of the
fixed-state build as host-free entry points, so one .so exports the whole desktop
GL 1.1 call set the pipeline models.

A `glBegin` block is transformed with the matrices current at `glBegin` (desktop
GL semantics), so a completed batch is in clip space. It goes to a submitter the
host installs:

```c
// mode, interleaved clip-space vertices, count, user; return non-zero on success
int32_t submit(uint32_t mode, const Vertex* v, uint32_t count, void* user);
proton_immediate_set_submitter(submit, user);   // NULL clears it
```

`Vertex` is `{ float position[4]; float color[4]; float tex_coord[4]; }`, and the
pointer is borrowed for the call only.

With **no submitter installed the layer draws the batch itself**
(`proton-compat::batch_upload`): the vertices are packed interleaved
(`position vec4, colour vec4, texcoord vec4`, 48 bytes each), uploaded to one
reused streaming VBO, bound to the current program's `proton_Vertex`,
`proton_ColorIn` and `proton_MultiTexCoord0`, drawn with `glDrawArrays`, and the
vertex state is restored afterwards. Attributes the program does not declare are
reported, not treated as errors.

That draw needs the **pre-transformed** shader variant
(`FixedFeatures::pre_transformed`), which is what a batch requires: it sets
`gl_Position = proton_Vertex`, passes the colour and texture coordinate straight
through, asks for no matrices and no normal, and reports a fog coordinate of 0
(the eye-space depth was lost when the block was baked). The uploader binds those
names, so a host linking that variant gets immediate-mode geometry on screen.

If nothing can draw the batch — no program bound, no attribute locations, the
driver refused — it is counted rather than dropped silently: `im_unsubmitted` in
the log line, `proton_state_immediate_unsubmitted()`. Successful built-in draws
show up as `im_uploaded`. A batch issued while a display list is compiling is
refused (it would bake record-time matrices) and marks that list partial.

**Limits of this path:** a batch carries no normals, so immediate-mode geometry is
unlit even when fixed-function lighting is enabled; only texture unit 0 is used;
a batch is non-indexed by construction.

### Reading the log

The library prints one line when the host installs its resolver:

```
proton: resolver installed proton: draws=0 flushes=0 arrays=0 program=0 lists=0 ...
```

and a host can ask for the same line at any time:

- `proton_state_dump()` — prints it to stderr, which Android files under the
  `System.err` tag;
- `proton_state_report(buffer, size)` — copies it into a buffer, returning the
  byte count or -1 when it does not fit;
- `proton_state_set_enabled(0|1)` — turns the whole pipeline off or on at run
  time and returns the previous value, so a misbehaving path can be switched off
  without rebuilding.

```sh
adb logcat -c
adb logcat -s System.err | grep 'proton:'
```

Field meanings: `draws`/`flushes`/`arrays` are draw calls seen, state uploads and
client-array binds; `program` is the bound program; `lists`/`list_calls`/
`list_ops` are compiled lists, executions and replayed operations;
`list_partial` counts lists compiled while commands the recorder could not store
were issued; `list_unsupported` counts `glBegin` batches replayed with no
submission path; `lights`/`lighting`/`fog`/`alpha_test` show the shading state;
`ignored_caps` counts desktop-only capabilities (for example `GL_TEXTURE_2D`)
that were accepted instead of being forwarded as `GL_INVALID_ENUM`;
`im_begins`/`im_batches`/`im_vertices`/`im_unsubmitted`/`im_uploaded` are
immediate-mode begin/end blocks, completed batches, submitted vertices, batches
nothing drew, batches this layer drew itself, and `gl11_ignored` is the count of
desktop GL 1.1 calls this layer accepted but cannot perform (each such name is
also logged once).

A healthy capture for a real frame has non-zero `draws` and `flushes`, and
`list_partial=0 list_unsupported=0`. Anything else is the signal to look at
**what is still missing** below, not a rendering bug to chase.

### Still expected to fail

The `GL11 not supported` failure this build targets was an address-count failure
(see the section above), and the 117 missing addresses are now exported. Whether
Minecraft 1.12.2 gets past `ContextCapabilities` is **unverified** — nothing here
has been run on a GPU or a device yet. What is still missing regardless: no EGL
context management, desktop GLSL translation off by default, ~100 exported
desktop calls that GLES cannot express and are only counted, a `glBegin` block
*inside a display list* that compiles and replays its state but is not submitted
(`list_unsupported`), immediate batches that are unlit, single-texture-unit and
non-indexed, and no spot lights, attenuation or multi-texture.

## Fixed-function shading: lighting, fog, alpha test (`proton-compat::lighting`, `fog`, `alpha_test`, `fixed_shader`, `pipeline_entry`)

Program 0 is the desktop fixed-function pipeline: transform, per-vertex
lighting, texture application, fog and the alpha test. GLES 3 has none of it, so
the layer now models that pipeline rather than only its matrices.

**State.** `lighting` holds the eight `GL_LIGHTn` lights, the front material,
`GL_LIGHT_MODEL_AMBIENT`/`TWO_SIDE`/`LOCAL_VIEWER`, `GL_COLOR_MATERIAL` and the
shade model; `fog` holds mode/start/end/density/colour; `alpha_test` holds the
eight `glAlphaFunc` comparisons. Each module ships a **CPU reference** of its
equation (`LightingState::shade`, `Fog::factor`, `AlphaFunc::passes`) so the
shader can be checked against numbers instead of trusted by eye.

`glLightfv(GL_POSITION)` transforms the position by the modelview current at the
call, which is why positions are stored in eye space.

**Shader generation.** `fixed_shader::generate` emits a complete GLSL ES 3.00
vertex/fragment pair: modelview/projection transform, the lighting equation with
`GL_COLOR_MATERIAL` substitution, one texture unit with the texture matrix and
division by `q`, fog on eye-space depth, and the alpha test as `discard` with the
comparison passed as a uniform (so `glAlphaFunc` never forces a relink).
`GL_FLAT` becomes a `flat` varying. Only the code the state needs is emitted.

**Entry points.** `pipeline_entry` defines `glLight*`, `glLightModel*`,
`glMaterial*`, `glShadeModel`, `glColorMaterial`, `glFog*` and `glAlphaFunc`, and
consumes the capabilities GLES rejects: `glEnable(GL_LIGHTING)`,
`glEnable(GL_LIGHTn)`, `glEnable(GL_FOG)`, `glEnable(GL_ALPHA_TEST)`,
`glEnable(GL_COLOR_MATERIAL)` are routed to state instead of being forwarded as
`GL_INVALID_ENUM`. `glEnable(GL_BLEND)` and other GLES capabilities still go to
the driver.

A host fetches the program with `proton_fixed_shader_vertex(textured, buffer,
size)` and `proton_fixed_shader_fragment(...)`; the return value is the byte
count, or -1 when the buffer is too small. **This crate does not compile or link
that program behind the application's back** — the host does, on its own context.

Counters for a device log: `proton_state_lights()`, `proton_state_lighting()`,
`proton_state_fog_mode()`, `proton_state_alpha_test()`.

**Not modelled, and therefore not claimed:** `GL_SPOT_*` parameters and light
attenuation (a spot light behaves as a point light), `GL_LIGHT_MODEL_TWO_SIDE`,
multi-texture beyond unit 0, texture coordinate generation, `GL_FOG_HINT`, and
per-fragment lighting. A list that issues any of these commands is marked partial
because display lists cannot store them yet.

## Display lists (`proton-compat::display_list`, `list_entry`)

GLES has no display lists, and Minecraft 1.12.2 uses them constantly, so the
layer owns them. A list stores *translated* operations — `Translate`, `Rotate`,
`Enable`, `BindTexture`, … — rather than raw GL calls. That is what makes replay
work: a stored `Multiply` re-derives and re-uploads the compatibility uniforms on
the GLES side, where a captured `glMultMatrixf` would have been a no-op.

`glGenLists` hands out one contiguous name block, names are callable only after
`glEndList`, `glCallList(0)` and empty lists do nothing, and a list that calls
itself (directly or through another list) is refused with
`GL_INVALID_OPERATION`. `glCallLists` decodes byte, short, int, float and the
packed `GL_2/3/4_BYTES` name encodings and applies `glListBase`.

Recording follows the same switch as flushing: when the fixed-function pipeline
is off, `glNewList`/`glEndList` are accepted but nothing is captured, so the layer
never half-emulates a list. While a list compiles, the state entry points store
their operation and skip execution (`GL_COMPILE`); `GL_COMPILE_AND_EXECUTE`
stores and executes.

Replay applies transform/attribute state to `fixed_state` and forwards raster
state (`glEnable`, `glDisable`, `glBindTexture`, `glActiveTexture`) to GLES.

**Honesty counters** — a list is only as good as what it captured:

- `proton_state_list_partial()` — lists compiled while commands the recorder
  cannot store were issued (client array pointers and capability switches today,
  or a draw that happened with the list open). Zero is healthy; anything else
  means that list is incomplete.
- `proton_state_list_unsupported()` — `glBegin`/`glEnd` batches replayed without
  a submission path, counted instead of being silently dropped.
- `proton_state_lists()`, `proton_state_list_calls()`, `proton_state_list_ops()`
  — compiled lists, executions and applied operations.

A list full of `glBegin`/`glVertex` blocks therefore does **not** render yet. The
batch uploader exists and draws a *live* `glBegin` block, but the list executor
does not call it, so replaying a list still only replays its state and reports
the batches it could not submit. That gap closes when the executor submits
replayed batches through `batch_upload`.

## Client arrays (`proton-compat::client_arrays`)

Desktop GL describes geometry in client memory; GLES wants attributes. This
module closes that gap for the GL 1.x call set:

- `glEnableClientState`/`glDisableClientState` for `GL_VERTEX_ARRAY`,
  `GL_NORMAL_ARRAY`, `GL_COLOR_ARRAY` and `GL_TEXTURE_COORD_ARRAY`,
- `glVertexPointer`, `glNormalPointer`, `glColorPointer`, `glTexCoordPointer`,
- `glClientActiveTexture`, which selects the unit `glTexCoordPointer` targets.

On every flushed draw the enabled arrays are bound to the program's `proton_*`
locations with `glVertexAttribPointer` + `glEnableVertexAttribArray`, so
`proton_Vertex` finally carries real per-vertex positions. Attributes with no
enabled array fall back to the current-state constants from `fixed_state` — and
their array is disabled first, so stale attribute state from an earlier draw
cannot leak in. Locations are cached per program.

Type mapping: `GL_FLOAT`, `GL_BYTE`, `GL_UNSIGNED_BYTE`, `GL_SHORT`,
`GL_UNSIGNED_SHORT`, `GL_INT`, `GL_UNSIGNED_INT` and `GL_HALF_FLOAT` map to their
GLES equivalents, with normalisation set for the integer types as desktop GL
interprets them. `GL_DOUBLE` and the packed types (`GL_2_BYTES`, …) are reported
as unsupported and the attribute is disabled: converting them needs a copy, which
is not implemented.

`proton_state_array_binds()` reports how many draws bound arrays, so a device log
shows whether the path engaged.

**Limits:** pointers are handed to GLES as client memory, which is legal in GLES
2/3 with no `GL_ARRAY_BUFFER` bound but will need a packing path on a driver that
refuses client arrays. Index arrays for `glDrawElements` are still supplied by the
host, and there are no secondary-colour/edge-flag/fog-coordinate arrays.

## Compatibility and performance development

`glClearDepth` and `glDepthRange` now translate desktop double arguments into
GLES float calls. The matrix math/stack in `crates/proton-compat/src/matrix.rs`
has an opt-in test-host interface but is **not wired to actual EGL lifecycle or
Minecraft**. The fixed-function side it feeds now exists and is unit-tested —
matrix and attribute entry points, lighting semantics, client arrays, display
lists, immediate mode — but none of it has been run against a real driver, a real
GPU or a device. Modern Minecraft requires a further set of desktop GL and GLSL
compatibility features (multi-texture, shader-permutation handling, VAOs, FBO
formats). These additions do not make the published APK compatible with either.

`proton-bench` can now report low-percentile FPS and long-frame frequencies
from externally captured frame intervals (see `docs/benchmarking.md`). There
are still no Proton Minecraft recordings, FPS improvements or stability claims.
Measurements must use the same real device and settings as the comparison.

### Immediate-mode experiment

`proton-compat::immediate::Recorder` is a context-owned Rust prototype for
recording unlit legacy-style vertices, colors and one set of texture coordinates,
matrix transforms, and assembling points, lines, triangles, strips, fans, quads
and quad strips.
An experimental Rust context registry supports independent state, explicit
binding and destruction, but it is not connected to EGL lifecycle events.
The `egl_smoke` example feeds a recorded textured quad to a small GLES test
shader and checks a pixel using the selected GLES implementation. This validates only that
isolated pipeline, not desktop GL compatibility: the recorder is **not wired to Minecraft or the launcher**. A feature-gated
experimental desktop GL ABI is available to explicit hosts, but neither the
normal APK nor Zalith uses it. Lighting, multitexturing, texture environments,
client arrays, display lists, EGL lifecycle integration and many other semantics
remain unimplemented. Software ANGLE is not a hardware or FPS test.

A previous device report confirmed that the game used another renderer rather
than this prototype. The reported frame rates therefore do not measure Proton.

### Opt-in legacy entry points (host testing only)

Build `proton-compat` with `--features experimental-legacy-ffi` to expose an
experimental subset of desktop `glBegin`/`glEnd`, vertex, color, texture
coordinate and matrix functions. The feature is **off in all standard APKs**.
This is not a complete OpenGL API; do not enable it in Minecraft and expect it
to work. A limited GLES draw backend exists separately in `proton-gl`; it is
not automatically wired into the APK or EGL lifecycle.

An explicit host must create state with `proton_legacy_create`, and bind it on
the thread with `proton_legacy_bind`, providing a synchronous draw callback and
user pointer. It must bind/unbind alongside the real EGL context, unbind before
context switching/destruction and destroy the legacy state after unbinding. The
callback receives GLES primitive mode, a pointer to `immediate::Vertex` (C
layout: four f32 clip coordinates, four f32 color values, four f32 homogeneous
texture coordinates), count and user pointer. It must consume or copy the data
before returning, never unwind, and save/restore any GLES state it changes. It
returns nonzero on success. Any host pointer and callback must remain valid until
unbind. The host is responsible for choosing textures, managing real EGL
lifecycle/context loss and preserving all GL state touched by the callback.
`proton-gl`'s opt-in `legacy-host` feature provides an explicit host and a GLES
backend for unlit vertex colors and one optional texture. The backend changes
program, buffer, vertex attributes, and possibly texture state. It restores the
program, array-buffer and texture bindings it changes, and vertex attribute 0–2
descriptors and enable states. It does not restore the VAO binding; the embedding
application must supply a dedicated VAO on GLES 3, preserve/restore other state,
and call create/bind/unbind/destroy around the matching EGL context. The host and
the desktop entry points must share the **same linked instance** of
`proton-compat`; loading another copy creates separate registries.
The experimental ABI includes scalar and pointer-vector variants of selected
vertex, color and texture-coordinate calls; these do not complete GL 1.1.
Zalith and the released APK do not currently perform this integration.

The Linux smoke example supports `PROTON_TEST_LEGACY_FFI=1` with an explicitly
feature-enabled shim; it drives the ABI through a host callback, then draws a
textured quad with the current GLES provider. This is an isolated test, not a
Minecraft compatibility or performance result.

The software smoke test also exercises the explicit `legacy-host` feature: it
submits calls through the linked experimental ABI, renders textured and untextured
quads through the reusable GLES backend, unbinds/rebinds and checks readback.
Run with `cargo run -p proton-gl --features egl-smoke,legacy-host --example
egl_smoke` plus the EGL environment noted in the root README. Software ANGLE
may return GLES 3.1 even when GLES 2 was requested; this is not genuine GLES 2
coverage or a Minecraft/real-device test.
