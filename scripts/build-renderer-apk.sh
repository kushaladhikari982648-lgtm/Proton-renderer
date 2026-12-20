#!/usr/bin/env bash
# Build the standalone renderer APK: bundles the web renderer into one HTML file,
# drops it in the app's assets and lets Gradle assemble the APK.
#
# Requires node, JDK 17, Gradle 8.9 and Android SDK 35 (see android-renderer/README.md).
set -euo pipefail
cd "$(dirname "$0")/.."

for tool in node gradle; do
  command -v "$tool" >/dev/null || { echo "Missing $tool; see android-renderer/README.md" >&2; exit 1; }
done
if [[ -z "${ANDROID_HOME:-${ANDROID_SDK_ROOT:-}}" ]]; then echo 'Set ANDROID_HOME to the Android SDK.' >&2; exit 1; fi

build_id="${PROTON_BUILD:-$(git rev-parse --short HEAD 2>/dev/null || echo dev)}"
assets=android-renderer/app/src/main/assets
mkdir -p "$assets"

node web/tools/bundle.mjs --build "$build_id" --out "$assets/index.html"
gradle -p android-renderer --no-daemon --stacktrace :app:assembleDebug

apk=android-renderer/app/build/outputs/apk/debug/app-debug.apk
mkdir -p artifacts
cp "$apk" artifacts/Proton-Renderer-demo.apk
sha256sum artifacts/Proton-Renderer-demo.apk | tee artifacts/Proton-Renderer-demo.apk.sha256
printf '\nRenderer demo APK: artifacts/Proton-Renderer-demo.apk (build %s)\n' "$build_id"
