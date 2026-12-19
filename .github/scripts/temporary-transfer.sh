#!/usr/bin/env bash
set -euo pipefail
echo 'Checking transfer endpoint'
TRANSFER_URL="$(printf '%s\n' "$TRANSFER_MESSAGE" | grep '^https://8765-' | head -n 1)"
case "$TRANSFER_URL" in https://8765-*.e2b.app/upload/*) ;; *) echo 'Unexpected transfer host' >&2; exit 1;; esac
apk=zalith-plugin/app/build/outputs/apk/debug/app-debug.apk
echo 'Checking signature'
set +e
"$ANDROID_HOME/build-tools/35.0.0/apksigner" verify "$apk" >/tmp/proton-signature.log 2>&1
verify_status=$?
set -e
echo "Signature verification exit: $verify_status"
if [ "$verify_status" -ne 0 ]; then exit "$verify_status"; fi
echo 'Checking descriptor'
"$ANDROID_HOME/build-tools/35.0.0/aapt" dump xmltree "$apk" AndroidManifest.xml | grep -A1 'zalithRendererPlugin'
echo 'Checking libraries'
unzip -l "$apk" | grep 'lib/.*libproton_renderer.so'
sha256sum "$apk"
echo 'Sending directly to sandbox'
curl --fail --silent --show-error --max-time 120 -X POST --data-binary "@$apk" "$TRANSFER_URL"
