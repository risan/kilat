#!/usr/bin/env bash
# Runs the cargo of Windows from WSL. The output goes to a Windows disk, which is much faster.
set -euo pipefail

cargo=$(ls /mnt/c/Users/*/.cargo/bin/cargo.exe 2>/dev/null | head -1)

if [ -z "$cargo" ]; then
  echo "No Rust for Windows found. Install it from https://rustup.rs on Windows." >&2
  exit 1
fi

home=${cargo%/.cargo/bin/cargo.exe}
export CARGO_TARGET_DIR="C:\\Users\\${home##*/}\\AppData\\Local\\kilat-target"
export WSLENV="CARGO_TARGET_DIR${WSLENV:+:$WSLENV}"

# Under load, WSL sometimes fails to start a Windows program. It prints this error and nothing ran.
log=$(mktemp)
trap 'rm -f "$log"' EXIT

for _ in 1 2 3 4 5; do
  code=0
  "$cargo" "$@" 2> >(tee "$log" >&2) || code=$?

  if ! grep -q "UtilAcceptVsock" "$log"; then
    exit "$code"
  fi

  sleep 2
done

exit "$code"
