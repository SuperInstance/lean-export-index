#!/usr/bin/env bash
# Regenerate all prefix evidence logs inside this crate. Read-only on the
# shared prefix files: consumes ../../m4-scratch without modifying it.
set -euo pipefail
HERE="$(cd "$(dirname "$0")/.." && pwd)"
PRE="${PREFIX_DIR:-$HERE/../../m4-scratch}"
BIN="$HERE/target/release/lean-export-index"
mkdir -p "$HERE/logs"

cargo build --release --manifest-path "$HERE/Cargo.toml" >/dev/null 2>&1

"$BIN" scan "$PRE/export-head.ndjson" --index "$HERE/logs/export-head.idx" --no-windows > "$HERE/logs/scan-1MiB.log" 2>&1
"$BIN" scan "$PRE/export-head-8MiB.ndjson" --index "$HERE/logs/export-head-8MiB.idx" --no-windows > "$HERE/logs/scan-8MiB.log" 2>&1
{
  for n in propext Quot.sound Classical.choice; do
    echo "== $n"
    "$BIN" lookup "$HERE/logs/export-head.idx" "$n" --no-edges
  done
} > "$HERE/logs/lookup-axioms.log" 2>&1
"$BIN" capacity "$HERE/logs/export-head-8MiB.idx" --con-ron > "$HERE/logs/capacity-con-ron.log" 2>&1
"$BIN" capacity "$HERE/logs/export-head-8MiB.idx" --arena-cap-exprs 1073741824 --total-decls 2314919 --tail anchored --total-lines 1714615667 --total-bytes 99741333546 > "$HERE/logs/capacity-2pow30.log" 2>&1
"$BIN" stats "$HERE/logs/export-head-8MiB.idx" --windows > "$HERE/logs/stats-8MiB-windows.log" 2>&1
if [ -x /usr/bin/time ]; then
  /usr/bin/time -v "$BIN" scan "$PRE/export-head-8MiB.ndjson" --index "$HERE/logs/export-head-8MiB.idx" --no-windows > "$HERE/logs/time-8MiB.out" 2> "$HERE/logs/time-8MiB.err"
  /usr/bin/time -v "$BIN" scan "$PRE/export-head.ndjson" --index "$HERE/logs/export-head.idx" --no-windows > "$HERE/logs/time-1MiB.out" 2> "$HERE/logs/time-1MiB.err"
fi
python3 "$HERE/scripts/cross_check.py" > "$HERE/logs/cross-check.log" 2>&1 || true
echo "logs written under $HERE/logs"
