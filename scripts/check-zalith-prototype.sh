#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."

expected_discoverable=false
case "${1:-false}" in
  true|--discoverable) expected_discoverable=true ;;
  false|"") expected_discoverable=false ;;
  *) echo "Usage: $0 [true|false|--discoverable]" >&2; exit 2 ;;
esac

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
python3 - "$tmp/manifest.txt" "$expected_discoverable" <<'PY'
import pathlib, sys
text = pathlib.Path(sys.argv[1]).read_text()
expected_discoverable = sys.argv[2] == 'true'
expected_value = '(type 0x12)0xffffffff' if expected_discoverable else '(type 0x12)0x0'
lines = text.splitlines()
for i, line in enumerate(lines):
    if '"zalithRendererPlugin"' in line:
        value = next((x for x in lines[i+1:i+5] if 'android:value' in x), None)
        if value and expected_value in value:
            break
        state = 'discoverable' if expected_discoverable else 'nondiscoverable'
        raise SystemExit(f'Prototype is not {state} or metadata is malformed')
else:
    raise SystemExit('Missing Zalith plugin metadata')
for required in ('libproton_renderer.so', 'libEGL.so', 'pojavEnv', 'Proton prototype (not for Minecraft)'):
    if required not in text:
        raise SystemExit(f'Missing expected descriptor value: {required}')
state = 'enabled for launcher discovery testing' if expected_discoverable else 'disabled'
print(f'Zalith descriptor verified; discovery {state}')
PY
for abi in arm64-v8a armeabi-v7a; do
  unzip -p "$apk" "lib/$abi/libproton_renderer.so" > "$tmp/$abi.so"
  [[ -s "$tmp/$abi.so" ]] || { echo "Missing native library for $abi" >&2; exit 1; }
  "$readelf" -Ws "$tmp/$abi.so" > "$tmp/$abi.symbols"
  # GLES forwarding plus the fixed-function pipeline. The pipeline symbols are
  # what proves the feature was actually compiled into this APK.
  for symbol in glClear glClearDepth glDepthRange glXGetProcAddress glXGetProcAddressARB glGetString glGetError glGetStringi glMapBufferRange glBindVertexArray glDispatchCompute glDebugMessageCallback proton_renderer_abi_version \
    glMatrixMode glTranslatef glColor4f glEnableClientState glVertexPointer glBegin glVertex3f glColor3f glEnd glNewList glCallList glGenLists glLightfv glMaterialfv glAlphaFunc glFogf \
    glAccum glRasterPos3f glPushAttrib glRectf glColor3d glVertex3i glPointSize glMap1f glPrioritizeTextures glTexImage1D \
    proton_state_flush proton_state_report proton_state_dump proton_state_set_enabled proton_state_immediate_batches proton_state_immediate_uploaded proton_immediate_set_submitter proton_fixed_shader_vertex proton_fixed_shader_fragment proton_state_ignored_calls; do
    grep -Eq "GLOBAL.*DEFAULT.*[[:space:]]$symbol$" "$tmp/$abi.symbols" || { echo "$abi missing $symbol" >&2; exit 1; }
  done
  echo "$abi: native library and basic exports present"
done
