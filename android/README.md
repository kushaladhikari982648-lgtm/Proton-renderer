# Proton Android smoke test

This is a **private debug test app**, not a Minecraft renderer, launcher plugin,
performance benchmark, or production build. It uses Android's NativeActivity and
Rust to create a GLES 2 EGL context and display a small, static, atlas-textured
block scene rendered by the existing Proton world renderer. The scene is redrawn
on window creation, resize, or Android redraw requests; it is not an animated FPS
test. The app requests no network or storage permissions.

## Build a debug APK

On a machine with internet access to the standard Android/Rust repositories,
install:

- JDK 17, Gradle 8.9 (Android Gradle Plugin 8.7.3).
- Android SDK platform 35 and compatible SDK build tools.
- Android NDK and `cargo-ndk` (for example `cargo install cargo-ndk`).
- A Rust toolchain and Android targets:
  `rustup target add aarch64-linux-android armv7-linux-androideabi`.

Set `ANDROID_HOME` to the SDK directory; set `ANDROID_NDK_HOME` if cargo-ndk
cannot find the installed NDK. From the repository root:

```sh
./scripts/build-android-apk.sh
```

The script builds native libraries for arm64-v8a and armeabi-v7a, then runs
Gradle's `assembleDebug`. The APK is at
`android/app/build/outputs/apk/debug/app-debug.apk`. Gradle creates/uses a local
debug signing key; **do not publish this debug APK**. No signing key or generated
APK is checked into the repository. This project has not yet been built or
validated on Android in the current environment.

## Device test

On a physical Android 6.0+ device with GLES 2, install and open the debug APK:

```sh
adb install -r android/app/build/outputs/apk/debug/app-debug.apk
adb shell am start -n org.protonrenderer.smoke/android.app.NativeActivity
adb logcat -s ProtonSmoke:I '*:S'
```

Expected: four colored block faces on a dark background, a `rendered test
scene` log message, and `EGL vendor`, `EGL version`, `GL vendor`, `GL renderer`,
`GL version`, and `GLSL version` entries in the `ProtonSmoke` log. These values
identify the provider used by this diagnostic context only; they do not establish
which provider Zalith uses. Rotate the phone or background and reopen the app to
exercise window recreation. If the screen is blank, capture the full `ProtonSmoke`
log along with device model, Android version, GPU and driver. Exit/uninstall via
the normal Android controls. There is currently no in-app status UI, FPS meter,
touch controls, Minecraft loading, launcher hook or automated device test. A
single successful draw does not establish device compatibility or performance.
