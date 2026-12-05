#!/usr/bin/env bash
# Runs a cargo command for x86_64-pc-windows-msvc on Linux, e.g.
#   tools/windows-cargo.sh clippy --workspace --all-targets --locked -- -D warnings
# `cargo check` and `clippy` link nothing, but `ring` still compiles C, so the
# C compiler is `true` and the archiver only creates its output file. Needs
# the target (`rustup target add x86_64-pc-windows-msvc`) and `llvm-rc`.
set -euo pipefail
(($#)) || { sed -n '2,6s/^# \{0,1\}//p' "$0" >&2; exit 2; }
cd "$(dirname "$0")/.."

# A fixed path: cc reruns its build scripts when the archiver path changes.
stub=${CARGO_TARGET_DIR:-target}/windows-stub
mkdir -p "$stub"
printf '#!/bin/sh\nfor a; do case $a in -out:*) touch "${a#-out:}";; esac; done\n' >"$stub/noar"
chmod +x "$stub/noar"

command=$1
shift
CC_x86_64_pc_windows_msvc=true AR_x86_64_pc_windows_msvc=$PWD/$stub/noar \
  cargo "$command" --target x86_64-pc-windows-msvc "$@"
