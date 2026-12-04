# Native atomic transactions (2PC)

**Status.** A4 in [#688](https://github.com/rhovision-org/rholo/issues/688), tracked in
[#721](https://github.com/rhovision-org/rholo/issues/721). This is post-Mainnet, optional work: it
adds no release arm and no Mainnet gate. What ships today is **REV escrow across the member shards
of one gateway**, not generalized cross-shard read/write transactions. The distinction is the point
of this page.

The participant is `rho:txn` (`rholang/src/system_processes.rs`, `rholang/src/native_state.rs`); the
coordinator is `casper/src/gateway/` with a node-local durable ledger; the operator surface is the
**admin-only** `POST /api/v1/txn` route. Laws 26–29 and 98–100 model admission, atomic outcome,
idempotency, durability, conservation, recovery ordering and shard-local scope.

## The eight decisions

1. **Scope.** A transaction is a caller-supplied `txn_id` plus 1..=32 ordered legs. Today a leg is
   `(shardId, amount, to)` and moves REV **within that leg's shard** through `rho:txn`; the payer is
   the coordinator key's own REV account. There is no cross-shard REV teleport, mint or burn, no
   shared state, and no atomicity implied by an ordinary remote deploy or proxy call.
2. **Participant semantics.** PREPARE debits the payer's vault and writes a `Prepared` record;
   COMMIT credits the destination; ABORT refunds the payer. All three are idempotent under the full
   `txn_id`; the terminal verbs refuse each other; an abort-before-prepare writes a bounded tombstone
   so a late prepare does not lock. Phase two is gated at the participant on
   `deployerId == coordinator`. Conservation is per shard (Law 98). The tombstone is #51 category A
   and already landed under D-2.
3. **Decision and durability.** The coordinator derives one decision: committed iff every leg voted
   ready, otherwise aborted. It durably records the decision **before any phase-two deploy**, aborts
   every *attempted* leg (including a prepare whose reply timed out), retries terminal-incomplete
   records, and never re-decides because a reply timed out. `record_hash` content-addresses the
   decision; it is not a consensus proof.
4. **Decision authority and trust.** One node-local coordinator over the gateway's member shards;
   crash-fault-only, single-operator trust. The phase-two deploy signature authenticates the
   *sender*, not a signed decision statement; there is no Byzantine or replicated coordinator. The
   admin route is an operator spend surface on the loopback admin listener behind three opt-ins
   (multi-shard gateway with a signing key, `api-server.enable-txn-api`, an admin listener published
   beyond loopback). The dated residual **D-2R** governs any cross-sovereign use: presumed-abort or a
   consensus decision log, or an explicit decision to keep the gateway a same-node primitive.
5. **Conflict detection and isolation.** Escrow-level only: PREPARE is the hold, and a second
   transaction against an overdrawn vault aborts at prepare; deterministic deploy order serialises
   effects on one shard. There is no read-set validation, version check, write-write conflict
   detection, deadlock handling or serializability claim. Generalized read/write legs must define
   these at the participant and state the supported isolation level.
6. **Recovery and membership change.** The recovery matrix is: before open, after open before any
   prepare, after one prepare, after all prepares, after the decision, after one commit, before the
   receipt. Recovery re-drives the same decision and resumes the record it reads **under the
   per-`txn_id` lock**; a prepared participant may block while the decision is unreachable (classic
   2PC blocking, not a defect removed here). A membership removal that would strand an unconfirmed
   obligation is refused at startup (`stranded_legs`); the operator re-adds the member, starts, lets
   recovery finish, then retires. The obligation never moves into consensus state.
7. **Escrow versus generalized.** `rho:txn` is not arbitrary distributed Rholang. The A2 packaged
   proxy (`casper/src/protocol/channel_proxy.rs`) is an application-level grant library and is not
   wired to the coordinator. In-reducer transaction-aware prepared read/write legs are #51 category A
   and are not proposed. Generalized 2PC requires a participant-defined prepare/commit/abort protocol
   and its own acceptance record.
8. **Receipt.** A terminal `GET /api/v1/txn/{id}` record — state, votes, ordered legs, reason,
   `record_hash` — is the receipt. It is node-local and operator-readable; re-running the same
   `txn_id` returns it untouched and does not re-execute.

## Operating it

- **Enable:** a node must be a member of at least two shards, have a validator signing key, and set
  `api-server.enable-txn-api = true`. The routes are on the **admin** listener (default port 40405),
  not the public API. A single-shard node or one without a key serves no transaction routes.
- **Submit:** `POST /api/v1/txn` with `{txnId, legs:[{shardId, amount, to}]}`. The coordinator signs
  each phase deploy with the node's validator key and escrows from that key's own REV account. The
  amount has no ceiling but the coordinator's own vault; see the warning in
  [operating the node](../node/operating.md#shard-memberships).
- **Observe:** `GET /api/v1/txn/{id}` returns the durable record; `GET /api/v1/txn` lists
  transactions still awaiting a decision. Re-submitting a terminal transaction returns the same
  record.
- **Recover:** restart the node. The gateway re-drives in-flight records; a membership that would
  strand one refuses startup by name. Re-add the shard, start, let recovery finish, then remove it.

## Evidence

The D4 escrow-scope witness is recorded in `spec/audit/evidence/a4-d4-native-2pc-20261204/` and
`spec/audit/runbooks/a4-d4-native-2pc-20261204.md`: commit and abort with per-shard conservation,
distinct conflicting transactions, a decision that survives a restart, a timed-out reply, the
`stranded_legs` refusal, and terminal receipts across a node restart. The tests are
`casper/tests/gateway_txn.rs`, `gateway_faults.rs`, `cross_shard_txn.rs` and `node/tests/atomic_txn.rs`.

Building the witness found and fixed a recovery race: `recover_in_flight` scanned the ledger without
the per-`txn_id` lock, so a client's `run` could commit between the scan and the lock and the stale
snapshot's re-drive could overwrite the decision (its second prepare could time out after the
original committed). `GatewayTxn::resume` now re-reads the record under the lock; the regression is
`casper/src/gateway/mod.rs::tests::recovery_resumes_the_record_under_the_lock_not_the_stale_snapshot`.
The node-level abort arm sets `autopropose`; with deploy-triggered proposals alone a second
transaction immediately after an abort timed out on `/root` in this topology, and that observation is
recorded rather than explained.

## Fork classification

| Change | Class | Why |
| --- | --- | --- |
| Tests, runbooks, docs, evidence | None | No runtime behaviour |
| Node-local ledger/recovery changes | None | One node's durable log |
| Conflict and receipt tests | None | Test-only |
| Abort tombstone | #51 category A (landed under D-2) | Replay state for abort-before-prepare |
| Signed decision statement / v2 `rho:txn` args | #51 category A (not proposed) | Native system process and replay |
| Consensus decision log / on-chain obligation | #51 category A (not proposed) | Consensus state and recovery |
| In-reducer transaction-aware read/write legs | #51 category A (not planned) | Deterministic reduction |
| Application-level gate-contract 2PC | None (future) | Ordinary contracts and deploys |
| Foreign participant adapter | A6, separate gate | Trust model not qualified |

## What this does not claim

- No generalized read/write legs and no serializability claim beyond escrow; conflict detection is
  the escrow hold, nothing more.
- No cross-sovereign 2PC, Byzantine/replicated coordinator, or consensus decision log. D-2R stays
  open; the trust model is one node, crash-fault-only.
- No presumed-abort or non-blocking 3PC; a prepared participant may block while the decision is
  unreachable.
- No cross-shard REV teleport, mint/burn, shared state, relay or global merge.
- No wiring from the A2 packaged proxy to the coordinator; no in-reducer transaction-aware proxy.
- No foreign atomicity or foreign participant adapter (A6).
- No production scale claim.
- The D4 run is one local topology on one host. It is not a multi-validator, multi-host or
  adversarial result.
