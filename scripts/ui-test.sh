#!/usr/bin/env bash
# Runs the interface tests in tests/ui against the real program, without showing a window.
# usage: scripts/ui-test.sh [name...]
set -euo pipefail
cd "$(dirname "$0")/.."

scripts/cargo-win.sh build --quiet --profile fast --features script
cargo=$(ls /mnt/c/Users/*/.cargo/bin/cargo.exe | head -1)
data=${cargo%/.cargo/bin/cargo.exe}/AppData/Local
exe=$data/kilat-target/fast/kilat.exe
work=$(mktemp -d "$data/Temp/kilat-ui-XXXXXX")
trap 'rm -rf "$work"' EXIT
failed=0

for test in "${@:-}"; do
  for file in tests/ui/${test:-*}.txt; do
    name=$(basename "$file" .txt)
    mkdir -p "$work/$name"
    cp "$file" "$work/$name/script.txt"

    for _ in 1 2 3 4 5; do
      code=0
      output=$(cd "$work/$name" && KILAT_DATA=$(wslpath -w "$work/$name/data") \
        KILAT_SCRIPT=$(wslpath -w "$work/$name/script.txt") WSLENV=KILAT_SCRIPT:KILAT_DATA \
        timeout 60 "$exe" 2>&1 </dev/null) || code=$?
      # WSL sometimes fails to start a Windows program under load; then nothing ran.
      [[ $output == *UtilAcceptVsock* ]] || break
      sleep 2
    done

    if [ "$code" = 0 ]; then
      echo "ok    $name"
    else
      echo "FAIL  $name"
      echo "$output"
      failed=1
    fi
  done
done

exit $failed
