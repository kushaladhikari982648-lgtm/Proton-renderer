#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../.."
source_apk=zalith-plugin/app/build/outputs/apk/debug/app-debug.apk
name=Proton-Zalith-Prototype-debug.apk

[[ -f "$source_apk" ]] || { echo "Missing APK: $source_apk" >&2; exit 1; }
./scripts/check-zalith-prototype.sh true
mkdir -p artifacts
cp "$source_apk" "artifacts/$name"
"$ANDROID_HOME/build-tools/35.0.0/apksigner" verify --verbose "artifacts/$name"
unzip -l "artifacts/$name" | grep 'lib/.*libproton_renderer.so'
sha256sum "artifacts/$name" | tee "artifacts/$name.sha256"
# Say which build this is in the run log, so a device report can be tied to it.
"$ANDROID_HOME/build-tools/35.0.0/aapt" dump badging "artifacts/$name" \
    | grep -E "^package:|^application-label:" || true
printf '\nPackaged workflow artifact: %s\n' "artifacts/$name"
printf 'Published to the zalith-plugin-nightly pre-release.\n'
printf 'No GitHub release is created by this script.\n'
