#!/bin/bash
set -euo pipefail
NAME="world $(date +%Y) ${HOME:-/root}"
export PATH=$PATH:/bin
greet() {
  local name=$1
  echo "Hello, $name" | tee -a log.txt
}
if [[ -f "$NAME" && $# -gt 0 ]]; then
  for f in *.txt; do greet "$f"; done
fi
case $1 in
  start) run ;;
  *) echo no \
      way ;;
esac
cat <<EOT > out
Hi $NAME
EOT
cat <<'EOT'
Hi $NAME
EOT
make test # done
