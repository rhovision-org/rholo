# A4 — generalized 2PC over gated read/write legs

**Issue.** A4 in [#688](https://github.com/rhovision-org/rholo/issues/688), child
[#721](https://github.com/rhovision-org/rholo/issues/721). Post-Mainnet, optional; no RC arm and no
D7 change.

**Run.** Local, loopback, one host. `cargo test` on the suites below; no GitHub Actions URL exists
for this arm.

## Topology

Two shard runtimes (`/root`, `/root/child`) in the casper suite, each with the reference
`TransactionalGate.rho` installed. The gateway is a `GatewayTxn` over both shards, signing each phase
with its validator key. The caller is a second key; it signs the canonical intent digest. A node-level
suite installs the gate on the primary through the external deploy service and drives the admin
`POST /api/v1/txn` route with a `kind:"invoke"` leg.

| | |
| --- | --- |
| participant | `examples/transactional-gate/TransactionalGate.rho` |
| coordinator | `casper/src/gateway/` (node-local durable ledger) |
| leg | `(shardId, targetUri, resource, expectedVersion, delta, caller, callerSignature)` |
| caller signature | secp256k1 DER over `blake2b256(canonical intent preimage)` |
| coordinator signature | secp256k1 DER over the same digest at commit |

The canonical preimage includes the txn id, shard id, target, resource, expected version, delta and
caller key. The participant hashes the preimage with `rho:crypto:blake2b256Hash`, verifies the
caller's signature at prepare and the coordinator's at commit with
`rho:crypto:secp256k1Verify` (32-byte prehash, DER), and stores the coordinator key from the
prepare deploy's `deployerId`.

## What the suites assert

| Invariant | Test |
| --- | --- |
| caller-authorized intent commits once and applies once | `generalized_txn.rs::a_caller_signed_intent_prepares_commits_and_applies_once` |
| stale read refused; abort releases | `generalized_txn.rs::a_stale_version_is_refused_and_an_abort_releases_the_reservation` |
| conflicting reservation refused | `generalized_txn.rs::a_conflicting_reservation_is_refused` |
| bad caller signature / foreign coordinator / wrong digest apply nothing | `generalized_txn.rs::an_unauthorized_caller_or_coordinator_changes_nothing` |
| gateway commits on both shards | `gateway_generalized.rs::the_gateway_commits_a_two_shard_generalized_transaction` |
| one winner under conflict | `gateway_generalized.rs::a_conflicting_generalized_transaction_cannot_both_commit` |
| commit retried once after a restart | `gateway_generalized.rs::a_commit_that_failed_after_the_decision_is_redriven_once_on_restart` |
| timed-out prepare compensated | `gateway_generalized.rs::a_timed_out_generalized_prepare_is_compensated` |
| admin route end to end | `node/tests/generalized_txn.rs::the_admin_route_coordinates_a_generalized_transaction` |
| model | `spec/Rchain/Generalized2PC.lean` |

## Findings while building the witness

1. **The reference contract is a deployed participant, not a system process.** It is registered as
   `(0, gate)` because `rho:registry:lookup` returns an `insertArbitrary` value unwrapped while the
   transaction term binds `@(_, gate)`; a bare registration would make the call a silent no-op.
2. **Byte arrays do not concatenate in Rholang.** The caller and coordinator signatures cover a
   32-byte digest computed in Rust; the contract hashes the supplied preimage and verifies the
   digest, and never builds the canonical bytes itself.
3. **`secp256k1Verify` takes a 32-byte prehash and DER.** The digest is exactly 32 bytes; the
   coordinator signs with `Secp256k1::sign_bytes`. A wrong signer or digest returns `false` and the
   gate leaves the reservation and value untouched.
4. **Conflicting reservations are participant-defined.** The platform has no CAS or version tag for
   ordinary contract state; the gate's linear state, one reservation and expected version are the
   conflict detector. This is an application-level optimistic-concurrency rule, not a consensus
   feature.
5. **The external gRPC listener reads replies from the primary shard only.** The node-level suite
   therefore drives one invoke leg on `/root`; the two-shard path is covered by the casper gateway
   suite, whose test `BlockApi` records the deploy→shard mapping for reply routing.
6. **Test seeding.** `TestShardApi` now derives each evaluation seed from the deploy signature; a
   fixed seed made a persistent contract's `new`-derived channels collide across phases. The existing
   escrow suites still pass.
7. **The escrow recovery race** found in the previous slice remains fixed:
   `GatewayTxn::resume` re-reads the record under the per-`txn_id` lock before driving it.

## Evidence

`spec/audit/evidence/a4-generalized-2pc-20261204/` — gate `D4G-GENERALIZED-2PC`, locality
`local-devnet`, source `1dee9a000b`, verdict PASS, `verify --require-pins`. The primary binary pin is
the node `generalized_txn` test executable; every suite's hash is in `raw/test-binaries.txt`.

## Non-claims

- One resource per gate; no read-set across gates, no multi-resource atomicity inside one gate, no
  serializability beyond the participant's version/reservation rule.
- One node-local coordinator, crash-fault-only. A prepared leg can block while the decision is
  unreachable; D-2R remains the cross-sovereign gate.
- No cross-shard REV teleport, mint/burn, shared state, relay or global merge.
- No in-reducer transaction-aware proxy; the participant is an ordinary contract.
- No foreign participant adapter (A6), no production scale claim.
- The node-level route test covers one leg on the primary because the external gRPC reply surface is
  primary-only; it is not a multi-shard route measurement.
