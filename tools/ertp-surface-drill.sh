#!/usr/bin/env bash
# ertp-surface-drill.sh — the ERTP nat+set surface evidence run (issue #735).
#
# Runs the ERTP witnesses one process at a time and keeps the transcript, the source pin and the
# binary/test pins under `target/ertp-surface/` for `tools/evidence-pack.py`. It is a local drill,
# not a CI gate.
#
# Usage: tools/ertp-surface-drill.sh

set -uo pipefail

cd "$(dirname "$0")/.."

OUT="target/ertp-surface"
rm -rf "$OUT"
mkdir -p "$OUT"

{
  echo "tools/ertp-surface-drill.sh"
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

# The ledger and dispatcher witnesses: brand/holding encoding, the nat and set algebra, the
# dynamic set-write charge, burn/isLive, and the unsupported-kind refusal.
run ledger_unit \
  cargo test -p rchain-rholang --lib ertp -- --test-threads=1 --nocapture

# The object API: kit forms, accessors, receive, set algebra, deposit/withdraw/burn, REV unchanged.
run ertp_contract \
  cargo test -p rchain-casper --test ertp -- --test-threads=1 --nocapture

# The nat path over the CapTP bridge is a regression: nat amounts and the no-arg makeIssuerKit must
# still cross unchanged.
run ocapn_nat_regression \
  cargo test -p rchain-node --test ocapn_listener -- --test-threads=1 --nocapture

{
  for binary in target/debug/deps/ertp-* \
                target/debug/deps/rchain_rholang-* \
                target/debug/deps/ocapn_listener-*; do
    case "$binary" in
      *.d) continue ;;
      *-*) [ -f "$binary" ] && sha256sum "$binary" ;;
    esac
  done
} > "$OUT/test-binaries.txt" 2>/dev/null

if [ "$ok" = 1 ]; then
  echo "PASS" > "$OUT/result.txt"
  echo "ERTP surface drill: PASS"
else
  echo "FAIL" > "$OUT/result.txt"
  echo "ERTP surface drill: FAIL (see $OUT)" >&2
  exit 1
fi
