#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
for tool in cargo gradle java; do
  if ! command -v "$tool" >/dev/null; then echo "Missing $tool; see zalith-plugin/README.md" >&2; exit 1; fi
done
if ! cargo ndk --version >/dev/null 2>&1; then echo 'Missing cargo-ndk; see zalith-plugin/README.md' >&2; exit 1; fi
if [[ -z "${ANDROID_HOME:-${ANDROID_SDK_ROOT:-}}" ]]; then echo 'Set ANDROID_HOME to the Android SDK.' >&2; exit 1; fi
cargo ndk -t arm64-v8a -t armeabi-v7a -o zalith-plugin/app/src/main/jniLibs build -p proton-compat --release
# Intentionally do not enable discovery: this prototype cannot run Minecraft.
gradle -p zalith-plugin --no-daemon :app:assembleDebug
printf '\nNondiscoverable prototype APK: %s\n' 'zalith-plugin/app/build/outputs/apk/debug/app-debug.apk'
