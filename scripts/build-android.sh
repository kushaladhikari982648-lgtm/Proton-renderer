#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
if ! cargo ndk --version >/dev/null 2>&1; then
  echo 'Install cargo-ndk and the Android NDK first; see docs/architecture.md.' >&2
  exit 1
fi
# Compiles Rust libraries (including the NativeActivity cdylib); does not package an APK.
cargo ndk -t arm64-v8a -t armeabi-v7a build --workspace --lib --release
