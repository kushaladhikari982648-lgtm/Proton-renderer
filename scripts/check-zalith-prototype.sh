#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
: "${ANDROID_HOME:?Set ANDROID_HOME to the Android SDK}"
: "${ANDROID_NDK_HOME:?Set ANDROID_NDK_HOME to the Android NDK}"
apk="zalith-plugin/app/build/outputs/apk/debug/app-debug.apk"
aapt="$ANDROID_HOME/build-tools/35.0.0/aapt"
readelf="$ANDROID_NDK_HOME/toolchains/llvm/prebuilt/linux-x86_64/bin/llvm-readelf"
[[ -f "$apk" ]] || { echo "Missing APK: $apk" >&2; exit 1; }
"$ANDROID_HOME/build-tools/35.0.0/apksigner" verify --verbose "$apk"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
"$aapt" dump xmltree "$apk" AndroidManifest.xml > "$tmp/manifest.txt"
python3 - "$tmp/manifest.txt" <<'PY'
import pathlib, sys
text = pathlib.Path(sys.argv[1]).read_text()
lines = text.splitlines()
for i, line in enumerate(lines):
    if '"zalithRendererPlugin"' in line:
        value = next((x for x in lines[i+1:i+5] if 'android:value' in x), None)
        if value and '(type 0x12)0x0' in value:
            break
        raise SystemExit('Prototype plugin unexpectedly discoverable or metadata malformed')
else:
    raise SystemExit('Missing Zalith plugin metadata')
for required in ('libproton_renderer.so', 'libEGL.so', 'pojavEnv', 'Proton prototype (not for Minecraft)'):
    if required not in text:
        raise SystemExit(f'Missing expected descriptor value: {required}')
print('Zalith descriptor present and discovery disabled')
PY
for abi in arm64-v8a armeabi-v7a; do
  unzip -p "$apk" "lib/$abi/libproton_renderer.so" > "$tmp/$abi.so"
  [[ -s "$tmp/$abi.so" ]] || { echo "Missing native library for $abi" >&2; exit 1; }
  "$readelf" -Ws "$tmp/$abi.so" > "$tmp/$abi.symbols"
  for symbol in glClear glClearDepth glDepthRange glXGetProcAddress glXGetProcAddressARB glGetString glGetError glGetStringi glMapBufferRange glBindVertexArray glDispatchCompute glDebugMessageCallback proton_renderer_abi_version; do
    grep -Eq "GLOBAL.*DEFAULT.*[[:space:]]$symbol$" "$tmp/$abi.symbols" || { echo "$abi missing $symbol" >&2; exit 1; }
  done
  echo "$abi: native library and basic exports present"
done
