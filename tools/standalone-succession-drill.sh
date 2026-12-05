#!/usr/bin/env bash
# standalone-succession-drill.sh — A10 / D8 evidence run (issue #712).
#
# Runs the witnesses in `node/tests/standalone_succession.rs` and `node/tests/standalone_kill.rs`
# and keeps the transcript, the source pin and the binary pins under
# `target/a10-d8-succession/` for `tools/evidence-pack.py`.
#
# The refusal cases are `#[ignore]` because each boots a master and an observer; they are run
# **one process at a time** here. This is a local drill, not a CI gate: the default CI suite runs
# the durability and promotion tests (the refusal cases are opt-in heavy witnesses).
#
# Usage: tools/standalone-succession-drill.sh

set -uo pipefail

cd "$(dirname "$0")/.."

OUT="target/a10-d8-succession"
rm -rf "$OUT"
mkdir -p "$OUT"

{
  echo "tools/standalone-succession-drill.sh"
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

run succession_default \
  cargo test -p rchain-node --test standalone_succession -- --test-threads=1
run refusal_wrong_pin \
  cargo test -p rchain-node --test standalone_succession a_successor_refuses_a_wrong_genesis_pin -- --ignored --exact
run refusal_corrupt_certificate \
  cargo test -p rchain-node --test standalone_succession a_successor_refuses_a_corrupt_checkpoint_certificate -- --ignored --exact
run refusal_foreign_bonds \
  cargo test -p rchain-node --test standalone_succession a_successor_refuses_a_foreign_bond_set -- --ignored --exact
run unbonded_key \
  cargo test -p rchain-node --test standalone_succession a_key_outside_the_genesis_bonds_cannot_extend_the_chain -- --ignored --exact
run sigkill_durability \
  cargo test -p rchain-node --test standalone_kill -- --test-threads=1

{
  for binary in target/debug/deps/standalone_succession-* target/debug/deps/standalone_kill-*; do
    case "$binary" in
      *.d) continue ;;
      *-*) [ -f "$binary" ] && sha256sum "$binary" ;;
    esac
  done
} > "$OUT/test-binaries.txt" 2>/dev/null

if [ "$ok" = 1 ]; then
  echo "PASS" > "$OUT/result.txt"
  echo "A10/D8 succession drill: PASS"
else
  echo "FAIL" > "$OUT/result.txt"
  echo "A10/D8 succession drill: FAIL (see $OUT)" >&2
  exit 1
fi
