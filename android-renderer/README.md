# Proton Renderer — Android demo APK

A single-activity Android app that runs the **working** CPU voxel renderer from
`web/` full-screen on a phone or tablet. It exists so the renderer can be run and
measured on real hardware without a browser or a Minecraft install.

**This is not a launcher renderer plugin.** PojavLauncher, FCL, Mojo and Zalith
load *GL translation layers* (`libGL.so` implementations such as GL4ES,
MobileGlues, ANGLE or Virgl) to run Minecraft's Java Edition. That is a different
artifact — see `zalith-plugin/`, which builds the Zalith `zalithRendererPlugin`
descriptor but does not yet implement desktop OpenGL 1.1.

## What it does

- Loads `assets/index.html` — the whole renderer bundled into one file by
  `web/tools/bundle.mjs` (no server, no network, no permissions).
- Keeps the screen awake, hides the system bars, locks to landscape.
- Uses the renderer's touch controls: left stick to move, drag to look, buttons
  for break / place / fly / up / down.

## Build

Requires Node 20+, JDK 17, Gradle 8.9 and Android SDK platform 35:

```sh
export ANDROID_HOME=/path/to/android-sdk
./scripts/build-renderer-apk.sh
```

Output: `artifacts/Proton-Renderer-demo.apk` (debug-signed, not for distribution).
CI builds and publishes the same APK; see `.github/workflows/renderer-apk.yml`.

## Performance expectations

Rendering happens in JavaScript on the CPU inside a WebView. A PowerVR GE8300
class device should be expected to run at the low end of the adaptive resolution
range (the app lowers its internal resolution automatically to hold ~20 ms
frames), so treat the on-device numbers as a demonstration of the renderer rather
than as a competitive benchmark.
