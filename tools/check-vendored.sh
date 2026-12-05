#!/usr/bin/env bash
# Fails unless Cargo.lock holds each crate under vendor/ exactly once, as the
# path package. Each one replaces a published crate through
# [patch.crates-io], and Cargo only warns when a patch matches nothing, so a
# dependency update could build the unpatched crate instead.
set -euo pipefail
cd "$(dirname "$0")/.."

status=0
for dir in vendor/*/; do
  name=$(basename "$dir")
  # One line per locked package named $name: its source, or `path`.
  sources=$(awk -v name="$name" '
    function done() { if (found) print (source == "" ? "path" : source) }
    /^\[\[package\]\]/ { done(); found = 0; source = ""; next }
    $0 == "name = \"" name "\"" { found = 1 }
    /^source = / { source = $3 }
    END { done() }
  ' Cargo.lock)
  if [[ $sources != path ]]; then
    echo "Cargo.lock must hold $name once, from $dir; it holds: ${sources:-nothing}" >&2
    status=1
  fi
done
exit $status
