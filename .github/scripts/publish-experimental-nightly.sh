#!/usr/bin/env bash
set -euo pipefail
source_apk=zalith-plugin/app/build/outputs/apk/debug/app-debug.apk
name=Proton-Zalith-Prototype-debug.apk
cp "$source_apk" "$name"
"$ANDROID_HOME/build-tools/35.0.0/apksigner" verify --verbose "$name"
"$ANDROID_HOME/build-tools/35.0.0/aapt" dump xmltree "$name" AndroidManifest.xml > /tmp/proton-nightly-manifest.txt
python3 - /tmp/proton-nightly-manifest.txt <<'PY'
import pathlib, sys
text = pathlib.Path(sys.argv[1]).read_text()
lines = text.splitlines()
for i, line in enumerate(lines):
    if '"zalithRendererPlugin"' in line:
        value = next((x for x in lines[i+1:i+5] if 'android:value' in x), '')
        if '(type 0x12)0xffffffff' not in value:
            raise SystemExit('Prototype is not discoverable')
        break
else:
    raise SystemExit('Missing Zalith discovery metadata')
for required in ('libproton_renderer.so', 'libEGL.so', 'pojavEnv'):
    if required not in text:
        raise SystemExit('Missing metadata value: ' + required)
print('Zalith discovery metadata verified')
PY
unzip -l "$name" | grep 'lib/.*libproton_renderer.so'
sha256sum "$name" | tee "$name.sha256"
cat > /tmp/proton-nightly-notes.md <<'NOTES'
**Experimental, incomplete renderer prototype — not a working Minecraft renderer.**

This debug-signed APK is provided for Zalith Launcher plugin discovery testing.
It enables the Zalith legacy renderer-plugin descriptor and contains ARM64 and
ARMv7 libraries. It has not been tested on a real device. Desktop OpenGL
compatibility, general shader translation and Minecraft integration are not
complete, so game startup and rendering are expected to fail. Do not use it
with worlds you cannot afford to lose; back up your worlds first.

This is one manually requested prerelease; it does not establish an automatic
nightly release schedule. See the attached SHA-256 checksum for the APK.
NOTES
tag="nightly-$(date -u +%Y%m%d)-${GITHUB_SHA:0:7}"
gh release create "$tag" "$name" "$name.sha256" --target "$GITHUB_SHA" --title 'Nightly – experimental Zalith prototype' --notes-file /tmp/proton-nightly-notes.md --prerelease
