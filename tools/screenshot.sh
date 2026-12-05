#!/usr/bin/env bash
# Captures the signed-in app as PNGs, without a Path of Exile account: starts
# the core tests' fake servers with a seeded data directory (`demo_servers`
# in core/tests/core/demo.rs), runs the debug app on it in temp XDG
# directories as an X11 window, then runs the actions in order and captures
# the window at each --shot. Prints the PNG paths. Linux with X11 or XWayland;
# needs xdotool and ImageMagick's `import`.
set -euo pipefail

usage() {
  cat <<'EOF'
Usage: tools/screenshot.sh [--out DIR] [--size WxH] [--settle S] [ACTION]...

Actions, applied in order:
  --click X,Y    left-click at X,Y (window coordinates)
  --move X,Y     move the pointer to X,Y, e.g. to hover a tooltip
  --key KEYS     send keys as xdotool names them (e.g. Escape, ctrl+f)
  --type TEXT    type TEXT
  --wait S       wait S seconds
  --shot NAME    capture the window to DIR/NAME.png
Without any --shot, captures DIR/net-worth.png at the end. Before the first
action, the app has loaded its prices and had --settle seconds to draw.

Options:
  --out DIR      where the PNGs go (default: target/screenshots)
  --size WxH     window size (default: 1400x900); fails if the window
                 ends up another size, since click positions assume it
  --settle S     seconds to wait after the prices loaded (default: 3)
  -h, --help     this help

Example at 1400x900: Net worth, a trend tooltip of the item table, the net
worth chart, then Settings > Prices:
  tools/screenshot.sh --shot net-worth --move 757,431 --wait 1 --shot trend \
    --click 450,235 --wait 1 --shot chart \
    --click 28,157 --click 119,258 --wait 1 --shot prices
EOF
}

out=
size=1400x900
settle=3
actions=()
shot=
while (($#)); do
  case $1 in
    -h | --help) usage; exit 0 ;;
    --out | --size | --settle)
      (($# >= 2)) || { usage >&2; exit 2; }
      case $1 in --out) out=$2 ;; --size) size=$2 ;; --settle) settle=$2 ;; esac
      shift 2 ;;
    --click | --move | --key | --type | --wait | --shot)
      (($# >= 2)) || { usage >&2; exit 2; }
      [[ $1 == --shot ]] && shot=1
      actions+=("$1" "$2")
      shift 2 ;;
    *) echo "screenshot: unknown argument $1" >&2; usage >&2; exit 2 ;;
  esac
done
[[ -n $shot ]] || actions+=(--shot net-worth)
for tool in xdotool import identify; do
  command -v "$tool" >/dev/null || { echo "screenshot: needs $tool" >&2; exit 2; }
done

if [[ -n $out ]]; then
  mkdir -p "$out"
  out=$(cd "$out" && pwd)
fi
cd "$(dirname "$0")/.."
out=${out:-$PWD/target/screenshots}
mkdir -p "$out"

cargo build -p exilence-gpui --locked
app_bin=${CARGO_TARGET_DIR:-target}/debug/exilence-gpui
demo_bin=$(cargo test -p exilence-core --test core --locked --no-run --color never 2>&1 |
  sed -n 's/.*Executable .*(\(.*\))$/\1/p' | tail -n 1)
[[ -n $demo_bin ]] || { echo "screenshot: cannot find the core test binary" >&2; exit 2; }

tmp=$(mktemp -d)
# The app's data directory under XDG_DATA_HOME.
app_dir=$tmp/data/com.exilence.exilence-ce-ng
app_log=$app_dir/logs/exilence-ce-ng.log
demo_pid=
app_pid=
cleanup() {
  for pid in $app_pid $demo_pid; do
    kill "$pid" 2>/dev/null || true
    wait "$pid" 2>/dev/null || true
  done
  rm -rf "$tmp"
}
trap cleanup EXIT

fail() {
  echo "screenshot: $1" >&2
  for log in "$tmp/demo.log" "$tmp/app.log" "$app_log"; do
    [[ -s $log ]] && { echo "--- $log" >&2; tail -n 40 "$log" >&2; }
  done
  exit 1
}

mkdir "$tmp/data" "$tmp/config" "$tmp/cache" "$tmp/state"
EXILENCE_DEMO_DATA_DIR=$app_dir EXILENCE_DEMO_URL_FILE=$tmp/urls.env \
  TMPDIR=$tmp "$demo_bin" --ignored --exact demo::demo_servers --nocapture >"$tmp/demo.log" 2>&1 &
demo_pid=$!
for _ in $(seq 120); do
  [[ -f $tmp/urls.env ]] && break
  kill -0 "$demo_pid" 2>/dev/null || fail "the demo servers stopped"
  sleep 0.5
done
[[ -f $tmp/urls.env ]] || fail "the demo servers did not start within 60 s"
mapfile -t urls <"$tmp/urls.env"

env -u WAYLAND_DISPLAY -u EXILENCE_WAYLAND "${urls[@]}" \
  XDG_DATA_HOME="$tmp/data" XDG_CONFIG_HOME="$tmp/config" XDG_CACHE_HOME="$tmp/cache" \
  XDG_STATE_HOME="$tmp/state" "$app_bin" >"$tmp/app.log" 2>&1 &
app_pid=$!
window=
for _ in $(seq 120); do
  window=$(xdotool search --pid "$app_pid" --name '^Exilence CE NG$' 2>/dev/null | tail -n 1) || true
  [[ -n $window ]] && break
  kill -0 "$app_pid" 2>/dev/null || fail "the app exited"
  sleep 0.5
done
[[ -n $window ]] || fail "the app window did not open within 60 s"

# Hyprland tiles the window, which then ignores a size it did not choose.
if command -v hyprctl >/dev/null; then
  hypr=${HYPRLAND_INSTANCE_SIGNATURE:-$(ls "${XDG_RUNTIME_DIR:-/run/user/$(id -u)}/hypr" 2>/dev/null | head -n 1)}
  if [[ -n $hypr ]]; then
    # Hyprland maps the window a little after X11 has it.
    for _ in $(seq 20); do
      HYPRLAND_INSTANCE_SIGNATURE=$hypr hyprctl clients | grep -q "pid: $app_pid\$" && break
      sleep 0.25
    done
    HYPRLAND_INSTANCE_SIGNATURE=$hypr hyprctl dispatch \
      "hl.dsp.window.float({ action = \"enable\", window = \"pid:$app_pid\" })" >/dev/null || true
  fi
fi
xdotool windowsize "$window" "${size%x*}" "${size#*x}"
for _ in $(seq 120); do
  grep -q 'loaded [0-9]* prices of' "$app_log" 2>/dev/null && break
  kill -0 "$app_pid" 2>/dev/null || fail "the app exited"
  sleep 0.5
done
grep -q 'loaded [0-9]* prices of' "$app_log" || fail "the app did not load prices within 60 s"
sleep "$settle"

# A window manager may refuse the size, and X11 then still reports the asked
# size; the capture shows the real one. Clicks aimed for the asked size would
# miss.
import -window "$window" "$tmp/size.png"
actual=$(identify -format '%wx%h' "$tmp/size.png")
[[ $actual == "$size" ]] ||
  fail "the window is $actual, not $size; click positions for $size would miss, so pass --size $actual"

# Two moves: a hover that renders on the next pointer motion shows too.
pointer() {
  xdotool mousemove --window "$window" "$((${1%,*} + 1))" "${1#*,}"
  sleep 0.1
  xdotool mousemove --window "$window" "${1%,*}" "${1#*,}"
}
shots=()
set -- "${actions[@]}"
while (($#)); do
  kill -0 "$app_pid" 2>/dev/null || fail "the app exited"
  case $1 in
    --click) pointer "$2"; xdotool click 1 ;;
    --move) pointer "$2" ;;
    --key) xdotool windowactivate --sync "$window" key "$2" ;;
    --type) xdotool windowactivate --sync "$window" type "$2" ;;
    --wait) sleep "$2" ;;
    --shot)
      import -window "$window" "$out/$2.png"
      shots+=("$out/$2.png") ;;
  esac
  shift 2
done
printf '%s\n' "${shots[@]}"
