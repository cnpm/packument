#!/usr/bin/env bash
# Build the addon once and record how long it took.
#
#   .github/forge-bench/build.sh <name> <cargo|forge> <clean|touch|keep>
#
# clean: `cargo clean` first (cold target/), touch: rebuild after editing
# src/lib.rs, keep: build with whatever target/ holds.
# Writes $OUT/<name>.time ("real user sys" seconds), $OUT/<name>.log and
# copies the addon to $OUT/<name>.node.
set -euo pipefail

name=$1
front=$2
mode=$3
out=${OUT:?OUT must be set}
target=${TARGET:?TARGET must be set}
read -r -a napi_flags <<<"${NAPI_FLAGS:-}"

case $mode in
  clean) cargo clean --quiet ;;
  touch) touch src/lib.rs ;;
  keep) ;;
  *)
    echo "unknown mode: $mode" >&2
    exit 1
    ;;
esac

rm -f "$APP_NAME".*.node
TIMEFORMAT='%R %U %S'
if ! { time CARGO=$front ./node_modules/.bin/napi build --platform --release --esm --target "$target" ${napi_flags[@]+"${napi_flags[@]}"} >"$out/$name.log" 2>&1; } 2>"$out/$name.time"; then
  cat "$out/$name.log"
  exit 1
fi

node=$(ls "$APP_NAME".*.node)
cp "$node" "$out/$name.node"
echo "$name: $(cat "$out/$name.time") (real user sys)"
grep -E '^forge: ' "$out/$name.log" || true
