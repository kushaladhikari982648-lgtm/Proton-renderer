#!/usr/bin/env bash
# Preserve the real command exit status and surface errors as check annotations,
# which remain accessible when the runner's full log storage is unavailable.
set -uo pipefail
log="$(mktemp)"
"$@" >"$log" 2>&1
status=$?
cat "$log"
if (( status != 0 )); then
  while IFS= read -r line; do
    line=${line//'%'/'%25'}; line=${line//$'\r'/'%0D'}; line=${line//$'\n'/'%0A'}
    echo "::error::$line"
  done < <(tail -n 35 "$log")
fi
rm -f "$log"
exit "$status"
