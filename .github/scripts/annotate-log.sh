#!/usr/bin/env bash
# Emit selected excerpts of a log as check annotations. Runner log storage can be
# unavailable, while annotations are always retrievable through the API.
set -uo pipefail
file=$1; shift
[[ -f "$file" ]] || { echo "::error::missing log $file"; exit 0; }
out=$(mktemp)
for pattern in "$@"; do
  grep -E -A 8 -- "$pattern" "$file" >> "$out" 2>/dev/null || true
done
head -60 "$out" | while IFS= read -r line; do
  line=${line//'%'/'%25'}; line=${line//$'\r'/'%0D'}; line=${line//$'\n'/'%0A'}
  echo "::error::${line}"
done
rm -f "$out"
