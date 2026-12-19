# Zalith Launcher 2 renderer plugin prototype

**Not a usable Minecraft renderer. Do not select this prototype to launch a
world.** The debug package is deliberately **not discoverable by default**:
`zalithRendererPlugin` is false. It exists to develop the native-library and
packaging boundary without making a broken renderer appear in the user's list.
There is no launcher, UI, Minecraft integration, release APK, or performance
claim here.

`proton-compat` builds `libproton_renderer.so` for both Android ABIs. Its GL ABI
exports GLES core 2.0 through 3.2 ABI forwarders to the system GLES driver.
These entry points only work when the current provider implements them; an
exported symbol is **not** a capability claim.
It returns the driver's actual version and does not claim desktop OpenGL. It
has no EGL implementation, desktop GL translation, GLX/procedure lookup,
legacy fixed function, shader translation, or Minecraft support. Android
launcher GL/EGL library loading and same-provider behavior have not been tested.
When system GLES is not the active provider (e.g. ANGLE), forwarding to it is
not valid. A host can explicitly provide a resolver **before any call** using
`proton_renderer_set_resolver`, but Zalith has not been shown to call it.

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

## Build only

With JDK 17, Gradle 8.9, Android SDK 35/build tools, Android NDK, cargo-ndk and
Rust Android targets installed (see `android/README.md`), run:

```sh
./scripts/build-zalith-prototype.sh
```

The debug APK under `zalith-plugin/app/build/outputs/apk/debug/` is intentionally
not discoverable and has not been tested in Zalith. For isolated **discovery-only
engineering tests**, Gradle accepts `-PprotonDiscoverable=true`; this must never
be mistaken for a functional renderer or used to start Minecraft. Keep debug
builds private; do not publish them. The previously built standalone smoke app
under `android/` is a separate diagnostic, not this plugin.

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
```

Only core GLES commands are included, not desktop OpenGL commands or extension
entry points. They pass arguments straight through without adapting semantics.
Missing driver functions set a thread-local `GL_INVALID_OPERATION` and return a
zero/null fallback. Calling code must still check the real context version and
extensions. Export tests do not prove the driver provides these functions or
that desktop applications can run.
