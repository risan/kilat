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
# The same tests on a folder inside WSL, where files are saved in another way.
wsl_work=$(mktemp -d)
trap 'rm -rf "$work" "$wsl_work"' EXIT

run_test() {
  local file=$1 folder=$2/$(basename "$1" .txt) output code

  for _ in 1 2 3 4 5; do
    rm -rf "$folder"
    mkdir -p "$folder"
    cp "$file" "$folder/script.txt"
    code=0
    output=$(cd "$folder" && KILAT_DATA=$(wslpath -w "$folder/data") \
      KILAT_SCRIPT=$(wslpath -w "$folder/script.txt") WSLENV=KILAT_SCRIPT:KILAT_DATA \
      timeout 60 "$exe" 2>&1 </dev/null) || code=$?
    # Under load, WSL sometimes starts no program for up to 30 seconds, in both directions. Kilat
    # then says so and changes nothing, so the test starts again.
    [[ $output == *UtilAcceptVsock* || $output == *"WSL does not answer"* ]] || break
    echo "again $(basename "$file" .txt)  $3  (WSL did not answer)"
    sleep 2
  done

  if [ "$code" = 0 ]; then
    echo "ok    $(basename "$file" .txt)  $3"
  else
    printf 'FAIL  %s  %s\n%s\n' "$(basename "$file" .txt)" "$3" "$output"
    return 1
  fi
}

for test in "${@:-*}"; do
  # shellcheck disable=SC2086
  for file in tests/ui/$test.txt; do
    run_test "$file" "$work" "Windows disk" &
    windows=$!
    run_test "$file" "$wsl_work" "WSL disk" || failed=1
    wait $windows || failed=1
  done
done

exit ${failed:-0}
