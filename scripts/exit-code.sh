#!/bin/sh
# Drives the real `meta check` for the EXIT decision in gate.meta and prints
# the exit code it returned.
#   usage: scripts/exit-code.sh <compiles:true|false> <passes:true|false>
set -eu
meta="$(cd "$(dirname "$0")/.." && pwd)/target/debug/meta"
dir="$(mktemp -d)"
trap 'rm -rf "$dir"' EXIT
cd "$dir"
git init -q
if [ "$1" = false ]; then
  printf 'spec x {\n  tier nonsense\n}\n' > gate.meta
elif [ "$2" = true ]; then
  printf 'spec x {\n  file "gate.meta" exists\n}\n' > gate.meta
else
  printf 'spec x {\n  file "missing.txt" exists\n}\n' > gate.meta
fi
git add -A && git -c user.name=t -c user.email=t@t commit -qm init
code=0
"$meta" check >/dev/null 2>&1 || code=$?
echo "$code"
