#!/usr/bin/env bash
# ocapn-membrane-drill.sh — A5 slice 2 / D5-partial evidence run (issue #713, parent #688).
#
# Runs the membrane's witnesses one process at a time and keeps the transcript, the source pin and
# the binary pins under `target/a5-ocapn-membrane/` for `tools/evidence-pack.py`. It is a local
# drill, not a CI gate.
#
# The foreign controls (the Python OCapN conformance suite and Agoric's Noise core) live in their
# own evidence directories and need their checkouts; this drill does not fetch them. The evidence
# record cites the committed runs and says so.
#
# Usage: tools/ocapn-membrane-drill.sh

set -uo pipefail

cd "$(dirname "$0")/.."

OUT="target/a5-ocapn-membrane"
rm -rf "$OUT"
mkdir -p "$OUT"

{
  echo "tools/ocapn-membrane-drill.sh"
  echo "date: $(date -u +%Y-%m-%dT%H:%M:%SZ)"
  echo "host: $(uname -a)"
} > "$OUT/command.txt"

source_sha="$(git rev-parse HEAD)"
printf '%s\n' "$source_sha" > "$OUT/source-sha.txt"

echo "building target/debug/rnode" > "$OUT/run.log"
if ! cargo build -p rchain-node --bin rnode >> "$OUT/run.log" 2>&1; then
  echo "FAIL: rnode did not build" | tee -a "$OUT/run.log"
  echo "FAIL" > "$OUT/result.txt"
  exit 1
fi
sha256sum target/debug/rnode > "$OUT/binary-sha256.txt"
cat "$OUT/binary-sha256.txt"

ok=1
run() {
  local name="$1"
  shift
  printf '%s\n' "$*" >> "$OUT/command.txt"
  echo "=== $name" | tee -a "$OUT/run.log"
  if "$@" > "$OUT/$name.log" 2>&1; then
    echo "PASS $name" | tee -a "$OUT/run.log"
  else
    echo "FAIL $name" | tee -a "$OUT/run.log"
    ok=0
  fi
}

# The pure budget, revocation-route and builder tests need no node; they run in the library test
# binaries so the evidence carries them rather than citing a development run.
run membrane_unit \
  cargo test -p rchain-node --lib api::ocapn -- --test-threads=1 --nocapture
run http_revoke \
  cargo test -p rchain-node --lib web::http -- --test-threads=1 --nocapture
run shard_invoke \
  cargo test -p rchain-casper --lib shard_invoke -- --test-threads=1 --nocapture

# One process at a time: every arm boots one or more nodes and holds the heavyweight harness lock.
run ocapn_membrane \
  cargo test -p rchain-node --test ocapn_membrane -- --test-threads=1 --nocapture
run ocapn_listener \
  cargo test -p rchain-node --test ocapn_listener -- --test-threads=1 --nocapture
run ocapn_two_nodes \
  cargo test -p rchain-node --test ocapn_two_nodes -- --test-threads=1 --nocapture
run deploy_block \
  cargo test -p rchain-node --test deploy_block -- --test-threads=1 --nocapture

{
  for binary in target/debug/deps/ocapn_membrane-* \
                target/debug/deps/ocapn_listener-* \
                target/debug/deps/ocapn_two_nodes-* \
                target/debug/deps/deploy_block-*; do
    case "$binary" in
      *.d) continue ;;
      *-*) [ -f "$binary" ] && sha256sum "$binary" ;;
    esac
  done
} > "$OUT/test-binaries.txt" 2>/dev/null

if [ "$ok" = 1 ]; then
  echo "PASS" > "$OUT/result.txt"
  echo "A5 OCapN membrane drill: PASS"
else
  echo "FAIL" > "$OUT/result.txt"
  echo "A5 OCapN membrane drill: FAIL (see $OUT)" >&2
  exit 1
fi
