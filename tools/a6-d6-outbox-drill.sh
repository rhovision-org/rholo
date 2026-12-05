#!/usr/bin/env bash
# a6-d6-outbox-drill.sh — A6/D6 pre-Mainnet outbox evidence run (issue #740, parent #688).
#
# Runs the outbox witnesses one process at a time and keeps the transcript, the source pin and the
# binary pins under `target/a6-d6-native-outbox/` for `tools/evidence-pack.py`. It is a local drill,
# not a CI gate.
#
# The SIGKILL arm is `#[ignore]` in the test binary (a spawned node's genesis and finality cadence is
# a drill budget, not a per-push one), so this drill is the only place it runs as part of a suite.
#
# The external foreign controls (the Python OCapN conformance suite, Agoric's Noise core) are cited
# by the D5 evidence packs; this drill drives the in-tree fixture peer and says so.
#
# Usage: tools/a6-d6-outbox-drill.sh

set -uo pipefail

cd "$(dirname "$0")/.."

OUT="target/a6-d6-native-outbox"
rm -rf "$OUT"
mkdir -p "$OUT"

{
  echo "tools/a6-d6-outbox-drill.sh"
  echo "date: $(date -u +%Y-%m-%dT%H:%M:%SZ)"
  echo "host: $(uname -a)"
} > "$OUT/command.txt"

source_sha="$(git rev-parse HEAD)"
printf '%s\n' "$source_sha" > "$OUT/source-sha.txt"

echo "building target/debug/rnode and target/debug/ocapn-outbox-peer" > "$OUT/run.log"
if ! cargo build -p rchain-node --bin rnode >> "$OUT/run.log" 2>&1; then
  echo "FAIL: rnode did not build" | tee -a "$OUT/run.log"
  echo "FAIL" > "$OUT/result.txt"
  exit 1
fi
if ! cargo build -p rchain-node --bin ocapn-outbox-peer >> "$OUT/run.log" 2>&1; then
  echo "FAIL: the fixture peer did not build" | tee -a "$OUT/run.log"
  echo "FAIL" > "$OUT/result.txt"
  exit 1
fi
sha256sum target/debug/rnode > "$OUT/binary-sha256.txt"
sha256sum target/debug/ocapn-outbox-peer >> "$OUT/binary-sha256.txt"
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

# The codecs, the admission rule, the ledger and the worker state machine need no node.
run rholang_unit \
  cargo test -p rchain-rholang --lib outbox -- --test-threads=1 --nocapture
run casper_unit \
  cargo test -p rchain-casper --lib outbox -- --test-threads=1 --nocapture
run ocapn_fixture \
  cargo test -p rchain-ocapn --lib outbox_fixture -- --test-threads=1 --nocapture
run ocapn_round_trip \
  cargo test -p rchain-ocapn --test outbox_peer_round_trip -- --test-threads=1 --nocapture
run casper_intent \
  cargo test -p rchain-casper --test outbox_intent -- --test-threads=1 --nocapture
run par_value \
  cargo test -p rchain-node --test outbox_par_value -- --test-threads=1 --nocapture

# One process at a time: every remaining arm boots a node and/or the fixture peer.
run outbox_e2e \
  cargo test -p rchain-node --test outbox -- --test-threads=1 --nocapture

# `--exact` compares the whole name, and a filter that matches nothing runs zero tests and exits 0.
# A prefix of the arm's name therefore recorded this arm `PASS` without running it (issue #745), so
# the name is spelled out and the log's test count is checked as well as the exit status.
SIGKILL_ARM=a_sigkilled_node_resumes_the_committed_intent_without_resending_a_delivered_effect
run outbox_sigkill \
  cargo test -p rchain-node --test outbox "$SIGKILL_ARM" \
    -- --ignored --exact --test-threads=1 --nocapture
if ! grep -q "test result: ok. 1 passed" "$OUT/outbox_sigkill.log"; then
  echo "FAIL outbox_sigkill (the arm did not run: no '1 passed' in the log)" | tee -a "$OUT/run.log"
  ok=0
fi

{
  for binary in target/debug/deps/outbox-* \
                target/debug/deps/outbox_intent-* \
                target/debug/deps/outbox_par_value-* \
                target/debug/deps/outbox_peer_round_trip-*; do
    case "$binary" in
      *.d) continue ;;
      *-*) [ -f "$binary" ] && sha256sum "$binary" ;;
    esac
  done
} > "$OUT/test-binaries.txt" 2>/dev/null

cat > "$OUT/assertions.md" <<'EOF'
| Assertion | Where |
|---|---|
| A deploy records an immutable intent atomically with a native effect; both are readable at the finalized post-state, and the writer's index key is the worker's. | `casper_intent.log`: `the_outbox_intent_and_its_native_effect_land_in_the_same_post_state` |
| An un-crossable payload, a bad locator and a conflicting re-use of the operation key are refused with no state written; a duplicate is idempotent; the 65th intent in a block is refused; the write is priced. | `rholang_unit.log`: `the_crossable_rule_names_each_refusal`, `outbox_enqueue_refuses_a_conflicting_payload_without_writing`, `outbox_refuses_the_sixty_fifth_intent_in_one_block`, `outbox_enqueue_replies_the_key_and_height_and_charges_the_write` |
| The consensus validator and the CapTP bridge accept exactly the same values. | `par_value.log`: `the_consensus_outbox_validator_agrees_with_the_captp_bridge` |
| The worker writes `Pending` before I/O, reuses the operation key, keeps a refusal terminal, holds an unfinalized block, and resumes without duplicate records. | `casper_unit.log`: the `outbox::worker::tests` arms |
| The delivery ledger survives a reopen; the cap refuses a new record and allows an update; a non-canonical record is refused. | `casper_unit.log`: the `outbox::ledger::tests` arms |
| A finalized intent is delivered exactly once to the fixture peer. | `outbox_e2e.log`: `an_enqueue_commits_and_the_worker_delivers_it_exactly_once` |
| A lost reply is retried under the same key and the peer applies once (its log shows `duplicate`). | `outbox_e2e.log`: `a_lost_reply_is_retried_and_the_peer_applies_once` |
| A foreign refusal is terminal and the intent's block stays finalized. | `outbox_e2e.log`: `a_foreign_refusal_leaves_native_finality_untouched` |
| An unreachable peer leaves the intent pending while the block stays final. | `outbox_e2e.log`: `an_unreachable_peer_holds_the_intent_while_the_block_stays_final` |
| With the worker disabled, the intent is still committed and the status route is absent. | `outbox_e2e.log`: `the_worker_disabled_leaves_the_intent_committed_and_no_route` |
| A SIGKILLed node resumes the committed intent; the restarted, persistent peer answers the retry as a duplicate and applies once. | `outbox_sigkill.log`: `a_sigkilled_node_resumes_the_committed_intent_without_resending_a_delivered_effect` |
| A fetched object can be delivered to after the fetch (the session no longer auto-releases an answer's imports). | `ocapn_round_trip.log`: `the_worker_shape_fetches_the_fixture_and_delivers_to_it` |
EOF

if [ "$ok" = 1 ]; then
  echo "PASS" > "$OUT/result.txt"
  echo "A6/D6 outbox drill: PASS"
else
  echo "FAIL" > "$OUT/result.txt"
  echo "A6/D6 outbox drill: FAIL (see $OUT)" >&2
  exit 1
fi
