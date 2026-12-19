#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
for tool in cargo gradle java; do
  if ! command -v "$tool" >/dev/null; then echo "Missing $tool; see android/README.md" >&2; exit 1; fi
done
if ! cargo ndk --version >/dev/null 2>&1; then echo 'Missing cargo-ndk; see android/README.md' >&2; exit 1; fi
if [[ -z "${ANDROID_HOME:-${ANDROID_SDK_ROOT:-}}" ]]; then echo 'Set ANDROID_HOME to the Android SDK; see android/README.md' >&2; exit 1; fi
# The NDK, Android Rust targets and SDK platform 35 must already be installed.
cargo ndk -t arm64-v8a -t armeabi-v7a -o android/app/src/main/jniLibs build -p proton-android --release
gradle -p android --no-daemon :app:assembleDebug
printf '\nPrivate debug APK: %s\n' 'android/app/build/outputs/apk/debug/app-debug.apk'
