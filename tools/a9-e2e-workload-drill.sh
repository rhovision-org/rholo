#!/usr/bin/env bash
# a9-e2e-workload-drill.sh — A9 first-slice evidence run (issue #749, parent #688).
#
# Runs the three constituent witnesses and then the composite workload, one process at a time, and
# keeps the transcript, the source pin, the test-binary and fixture-peer pins, and the measurement
# report under `target/a9-e2e-workload/` for `tools/evidence-pack.py`. It is a local drill, not a CI
# gate.
#
# The workload is `#[ignore]` in the test binary (three sequential node topologies are a drill
# budget, not a per-push one), so this drill is the only place it runs as part of a suite.
#
# Usage: tools/a9-e2e-workload-drill.sh

set -uo pipefail

cd "$(dirname "$0")/.."

OUT="target/a9-e2e-workload"
rm -rf "$OUT"
mkdir -p "$OUT"

{
  echo "tools/a9-e2e-workload-drill.sh"
  echo "date: $(date -u +%Y-%m-%dT%H:%M:%SZ)"
  echo "host: $(uname -a)"
} > "$OUT/command.txt"

source_sha="$(git rev-parse HEAD)"
printf '%s\n' "$source_sha" > "$OUT/source-sha.txt"

echo "building target/debug/ocapn-outbox-peer and the workload test binary" > "$OUT/run.log"
if ! cargo build -p rchain-node --bin ocapn-outbox-peer >> "$OUT/run.log" 2>&1; then
  echo "FAIL: the fixture peer did not build" | tee -a "$OUT/run.log"
  echo "FAIL" > "$OUT/result.txt"
  exit 1
fi
if ! cargo test -p rchain-node --test e2e_workload --no-run > "$OUT/build.log" 2>&1; then
  echo "FAIL: the workload test did not build" | tee -a "$OUT/run.log"
  echo "FAIL" > "$OUT/result.txt"
  exit 1
fi
TEST_BIN="$(grep -oE 'target/debug/deps/e2e_workload-[0-9a-f]+' "$OUT/build.log" | tail -1)"
if [ -z "$TEST_BIN" ]; then
  echo "FAIL: cargo did not name the workload test binary" | tee -a "$OUT/run.log"
  echo "FAIL" > "$OUT/result.txt"
  exit 1
fi
printf '%s %s\n' "$(sha256sum "$TEST_BIN" | cut -d' ' -f1)" "$TEST_BIN" > "$OUT/binary-sha256.txt"
printf '%s %s\n' "$(sha256sum target/debug/ocapn-outbox-peer | cut -d' ' -f1)" \
  "target/debug/ocapn-outbox-peer" >> "$OUT/binary-sha256.txt"
cat "$OUT/binary-sha256.txt"

WORKLOAD_ARM=a_reproducible_single_host_workload_composes_federation_2pc_and_outbox
export A9_WORKLOAD_REPORT="$PWD/$OUT/workload-report.json"
export A9_SOURCE_SHA="$source_sha"
export A9_BINARY_SHA256="$(head -1 "$OUT/binary-sha256.txt" | cut -d' ' -f1)"
export A9_PEER_SHA256="$(tail -1 "$OUT/binary-sha256.txt" | cut -d' ' -f1)"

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

# The three constituent witnesses, each in the configuration it was proven in.
run native_federation \
  cargo test -p rchain-node --test native_federation -- --test-threads=1 --nocapture
run atomic_txn \
  cargo test -p rchain-node --test atomic_txn -- --test-threads=1 --nocapture
run outbox_e2e \
  cargo test -p rchain-node --test outbox -- --test-threads=1 --nocapture

# `--exact` compares the whole name, and a filter that matches nothing runs zero tests and exits 0.
# Spell the name out and check the log's test count as well as the exit status (the A6 lesson,
# issue #745).
run e2e_workload \
  cargo test -p rchain-node --test e2e_workload "$WORKLOAD_ARM" \
    -- --ignored --exact --test-threads=1 --nocapture
if ! grep -q "test result: ok. 1 passed" "$OUT/e2e_workload.log"; then
  echo "FAIL e2e_workload (the arm did not run: no '1 passed' in the log)" | tee -a "$OUT/run.log"
  ok=0
fi
if [ ! -s "$OUT/workload-report.json" ]; then
  echo "FAIL e2e_workload (the workload report is missing)" | tee -a "$OUT/run.log"
  ok=0
elif ! python3 - "$OUT/workload-report.json" <<'PY'
import json
import sys

report = json.load(open(sys.argv[1]))
federation = report["phases"]["federation"]["samples"]
commits = report["phases"]["two_leg_commit"]["samples"]
outbox = report["phases"]["foreign_outbox"]["samples"]
counts = (len(federation), len(commits), len(outbox))
assert counts == (10, 3, 3), counts
assert all(sample["state"] == "committed" for sample in commits)
assert all(sample["attempts"] >= 1 for sample in commits)
PY
then
  echo "FAIL e2e_workload (the report does not carry 10/3/3 committed samples)" \
    | tee -a "$OUT/run.log"
  ok=0
fi

cat > "$OUT/assertions.md" <<'EOF'
| Assertion | Where |
|---|---|
| Native federation is reproducible: two networks with distinct network ids and genesis identities, a signed remote invoke in each direction, the participant as the destination deployer, finalized settlement, and reply isolation on the source. | `native_federation.log`: `participant_invokes_native_capabilities_in_both_directions`; `e2e_workload.log`: `source_to_target` and `target_to_source` samples |
| A sharded atomic workload commits: a two-leg escrow transaction on `/root` and `/root/child` returns a terminal committed receipt, both legs vote `ready`, a re-fetch returns the same record, and a terminal record leaves the in-flight list. | `atomic_txn.log`: `a_committed_transaction_is_a_terminal_receipt_across_a_node_restart`; `e2e_workload.log`: the `two_leg_commit` samples |
| Foreign interop is reproducible: a committed outbox intent is delivered exactly once to the fixture peer, with nothing pending or refused. | `outbox_e2e.log`: the five in-process arms; `e2e_workload.log`: the `foreign_outbox` samples |
| The workload is measured: the report carries submit-to-reply, submit-to-settlement and enqueue-to-delivery times, inclusion blocks and finalized height/lag, with 10 federation samples, 3 commits and 3 deliveries. | `workload-report.json` (schema `a9-e2e-workload-v1`); the drill's count guard above |
| An aborted transaction is retried with a fresh id and every attempt is recorded. | `e2e_workload.log`: `attempts` per `two_leg_commit` sample; the retry path in the test |
EOF

if [ "$ok" = 1 ]; then
  echo "PASS" > "$OUT/result.txt"
  echo "A9 end-to-end workload drill: PASS"
else
  echo "FAIL" > "$OUT/result.txt"
  echo "A9 end-to-end workload drill: FAIL (see $OUT)" >&2
  exit 1
fi
