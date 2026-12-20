#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."

discoverable=false
case "${1:-}" in
  "") ;;
  --discoverable) discoverable=true ;;
  *) echo "Usage: $0 [--discoverable]" >&2; exit 2 ;;
esac

for tool in cargo gradle java; do
  if ! command -v "$tool" >/dev/null; then echo "Missing $tool; see zalith-plugin/README.md" >&2; exit 1; fi
done
if ! cargo ndk --version >/dev/null 2>&1; then echo 'Missing cargo-ndk; see zalith-plugin/README.md' >&2; exit 1; fi
if [[ -z "${ANDROID_HOME:-${ANDROID_SDK_ROOT:-}}" ]]; then echo 'Set ANDROID_HOME to the Android SDK.' >&2; exit 1; fi

# The shipped library now carries the fixed-function pipeline: state upload,
# client-array binding, display lists and fixed-function shading are compiled in
# and active by default. `proton_state_set_enabled(0)` turns them off at run time
# without rebuilding.
cargo ndk -t arm64-v8a -t armeabi-v7a -o zalith-plugin/app/src/main/jniLibs build \
  -p proton-compat --release --features experimental-fixed-state
gradle -p zalith-plugin --no-daemon :app:assembleDebug "-PprotonDiscoverable=$discoverable"
./scripts/check-zalith-prototype.sh "$discoverable"

apk='zalith-plugin/app/build/outputs/apk/debug/app-debug.apk'
if [[ "$discoverable" == true ]]; then
  printf '\nDiscoverable engineering-test APK (not a working Minecraft renderer): %s\n' "$apk"
else
  printf '\nNondiscoverable prototype APK: %s\n' "$apk"
fi
