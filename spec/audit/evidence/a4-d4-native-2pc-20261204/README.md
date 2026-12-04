# a4-d4-native-2pc-20261204

**Evidence locality.** `local-devnet`

## Scope

A local, loopback run of the D4 escrow-scope witness for A4 in #688 (child #721). It answers one
question: does the existing REV-escrow 2PC path — `rho:txn` participants, the node-local gateway
coordinator and the admin `POST /api/v1/txn` route — produce a uniform commit or abort with
per-shard conservation, refuse conflicting requests, recover a durable decision after a restart,
treat an ambiguous reply as an abort vote, refuse a membership change that strands an obligation,
and leave a terminal receipt?

One gateway node is a member of two shards, `/root` and `/root/child`, each with its own genesis.
The coordinator signs each phase with the node's validator key and escrows from that key's own REV
account on each lane. The gateway-level suites build the two shard runtimes in-process and read the
native vault balances; the node-level suites drive the route over real HTTP and a real store.

## Provenance

| | |
|---|---|
| gate | `D4-NATIVE-2PC-ESCROW` |
| source | `61fc486500f14ac42b6c81245bdd3f6502822b13` |
| binary | `361607c31413c80ebd36b58df63ab55ee568955b2fb33b173b2cbe02bec6696b` |
| run | local loopback run; no GitHub Actions URL exists for this arm |
| reference | `spec/audit/runbooks/a4-d4-native-2pc-20261204.md` |
| packaged | `2026-12-04T20:40:26+00:00` |
| verdict | **PASS** |

Every file listed in `manifest.json` is hashed in `SHA256SUMS.json`. **`execution_proven` is
false**: the digests prove the bytes are the bytes, not that the run happened or that its verdict is
sound.

The pinned binary is the `atomic_txn` libtest executable, the node-level receipt arm. The record is
composed of several test binaries; their hashes are in `raw/test-binaries.txt`. This is deliberate:
the crash, timeout and membership arms live in the gateway suites, and the receipt arms live at the
node level.

## Result

`raw/assertions.md` maps every D4 clause to a named test; `raw/result.txt` records the libtest
verdicts. All held:

1. Two gated participants commit with conservation: the coordinator's 100 REV on each shard becomes
   70/60 and the destination 30/40, each shard's total unchanged.
2. An abort refunds the prepared leg and leaves the destination untouched; the node-level follow-up
   transaction commits, proving the refund.
3. Two distinct transactions for the same 70 REV on one shard cannot both commit: the first commits,
   the second votes abort, and the destination moved exactly once.
4. A rejected phase-two deploy leaves the durable decision `Committed`; a gateway reconstructed over
   the same ledger and participant state re-drives it and completes.
5. A reply that never arrives is an abort vote with a reason, and the abort reaches the attempted,
   escrow-locking leg.
6. A membership change that would strand an unconfirmed obligation is identified by
   `stranded_legs`, and the node refuses to start by name.
7. A committed record survives a node restart over the same data directory: it is served unchanged,
   a re-submitted identical request returns it, and the in-flight list is empty.
8. **A recovery race was found and fixed while building the witness.** `recover_in_flight` scanned
   the ledger before taking the per-`txn_id` lock, so a concurrent `run` could commit in the window
   and the stale snapshot's re-drive could overwrite the decision. `GatewayTxn::resume` now re-reads
   the record under the lock; the regression is
   `casper/src/gateway/mod.rs::tests::recovery_resumes_the_record_under_the_lock_not_the_stale_snapshot`.

`raw/atomic_txn.log` finished in 109.57 s and `raw/gateway.log` in 62.60 s; the gateway suites are
sub-second. The logs are the full `--nocapture` output.

## What this does not establish

- D4 is witnessed at **escrow scope**. Generalized read/write legs, read-set/version conflict
  detection, serializability and decision authentication are not implemented or claimed.
- One local topology, one host, one debug build. It is not a multi-validator, multi-host or
  adversarial run.
- Crash-after-decision is simulated by reconstructing the gateway over the same ledger and
  participant state, not by a `kill -9` at an exact instruction.
- Ambiguous replies are silence/timeouts in the fault suite, not duplicate or corrupt messages.
- Membership-change "recovery" is the startup refusal plus the documented re-add/start procedure;
  the node-level restore-after-re-add path is not automated.
- The node-level refund proof is a follow-up transaction, not a balance read; exact balances are
  asserted at the gateway level.
- With `propose-on-deploy` alone, the node-level abort arm's follow-up timed out in the phase window;
  the arm sets `autopropose` instead. That observation is recorded in the runbook and is not fixed.
- D-2R remains open: one node-local coordinator, crash-fault-only, no cross-sovereign claim.
- No RC arm, Mainnet gate row, release authorization or D7 change.

## Reproduce

```sh
cargo test -p rchain-casper --test gateway_txn -- --nocapture
cargo test -p rchain-casper --test gateway_faults -- --nocapture
cargo test -p rchain-casper --test cross_shard_txn -- --nocapture
cargo test -p rchain-node --test atomic_txn -- --nocapture
cargo test -p rchain-node --test gateway -- --nocapture
cargo test -p rchain-casper --lib gateway::tests::recovery_resumes_the_record_under_the_lock_not_the_stale_snapshot -- --nocapture
```

At source `61fc486500f14ac42b6c81245bdd3f6502822b13`; the test binaries are pinned in
`raw/test-binaries.txt`. The node tests start in-process nodes and take the heavyweight node lock;
allow several minutes.
