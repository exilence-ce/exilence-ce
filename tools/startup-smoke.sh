#!/usr/bin/env bash
# Starts the built app on a fresh data directory and waits for its
# "main window open" log line, then checks it still runs a few seconds later
# (its first frames drawn). Fails on a panic, an early exit or after 60 s.
#
#   cargo build -p exilence-gpui --release
#   tools/startup-smoke.sh target/release/exilence-gpui
#
# Needs a display and a session bus (CI: dbus-run-session -- xvfb-run -a) and
# no running Exilence CE NG (a second instance hands over to it and exits).
set -euo pipefail

bin=$1
home=$(mktemp -d)
mkdir "$home/data" "$home/config" "$home/cache" "$home/state"
log="$home/data/com.exilence.exilence-ce-ng/logs/exilence-ce-ng.log"
XDG_DATA_HOME=$home/data XDG_CONFIG_HOME=$home/config XDG_CACHE_HOME=$home/cache \
  XDG_STATE_HOME=$home/state "$bin" &
pid=$!
trap 'kill "$pid" 2>/dev/null || true; wait "$pid" 2>/dev/null || true; rm -rf "$home"' EXIT

fail() {
  echo "$1"
  cat "$log" 2>/dev/null || true
  exit 1
}

for _ in $(seq 120); do
  grep -q ' panic in thread ' "$log" 2>/dev/null && fail "the app panicked"
  kill -0 "$pid" 2>/dev/null || fail "the app exited before its main window opened"
  if grep -q 'main window open' "$log" 2>/dev/null; then
    sleep 3
    grep -q ' panic in thread ' "$log" && fail "the app panicked"
    kill -0 "$pid" 2>/dev/null || fail "the app exited after its main window opened"
    echo "main window open"
    exit 0
  fi
  sleep 0.5
done
fail "the main window did not open within 60 s"
