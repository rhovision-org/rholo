# a4-generalized-2pc-20261204

**Evidence locality.** `local-devnet`

## Scope

A local, loopback run of the generalized 2PC implementation for A4 in #688 (child #721). It answers
one question: can the transaction coordinator drive an **invoke leg** against an ordinary deployed
Rholang participant — a caller-signed intent, a coordinator-signed decision, a participant-side
reservation and expected-version rule — and produce a uniform commit or abort, refuse a conflicting
or stale prepare, survive a restart after the decision, and compensate a timed-out prepare?

Two shard runtimes (`/root`, `/root/child`) carry the reference
`examples/transactional-gate/TransactionalGate.rho`. The gateway signs each phase with its validator
key; the caller is a second key and signs the canonical intent digest. A node-level suite installs
the gate on the primary through the external deploy service and drives the admin
`POST /api/v1/txn` route with a `kind:"invoke"` leg.

## Provenance

| | |
|---|---|
| gate | `D4G-GENERALIZED-2PC` |
| source | `5e83580e0fce5a21a3622a6ee118f5d9e34d7ff4` |
| binary | `82f508ff2720cf897214d897ae2d8464fc298b81e7e71d436ddb7de6c2196f52` |
| run | local loopback run; no GitHub Actions URL exists for this arm |
| reference | `spec/audit/runbooks/a4-generalized-2pc-20261204.md` |
| packaged | `2026-12-04T23:12:00+00:00` (repacked from the same run) |
| verdict | **PASS** |

Every file listed in `manifest.json` is hashed in `SHA256SUMS.json`. **`execution_proven` is
false**: the digests prove the bytes are the bytes, not that the run happened or that its verdict is
sound. The pinned binary is the node `generalized_txn` test executable; the casper suites' hashes are
in `raw/test-binaries.txt`.

## Result

`raw/assertions.md` maps each invariant to a test; `raw/result.txt` records the libtest verdicts. All
held:

1. A caller-authorized intent prepares, commits once and applies the reserved delta once; a repeated
   commit is the receipt.
2. An abort releases the reservation, a new transaction at the same version can commit, and a later
   prepare with the old version is refused as stale.
3. A conflicting reservation is refused while another transaction holds the gate; the first commits
   and the value moves once.
4. A wrong caller signature, a foreign coordinator and a wrong decision digest each change nothing.
5. The gateway commits an invoke leg on both shards; under a conflict exactly one transaction commits
   and both gates show that one effect.
6. A commit that failed after the durable decision is re-driven once on restart over the same ledger
   and participant state.
7. A timed-out prepare is compensated; the gate reads the original version/value and a new
   transaction then commits.
8. The admin route accepts the caller-signed invoke leg, returns `committed`, and returns the same
   receipt on re-submission.
9. `spec/Rchain/Generalized2PC.lean` proves the model's prepare/commit/abort authorization and
   reservation invariants.

`raw/node_generalized_txn.log` finished in 121.33 s; the two casper suites are sub-second and 11.35 s.

## What this does not establish

- One resource per gate; no read-set across gates, no multi-resource atomicity inside one gate, no
  serializability beyond the participant's version/reservation rule.
- One node-local coordinator, crash-fault-only. A prepared leg can block while the decision is
  unreachable; D-2R remains the cross-sovereign gate.
- No cross-shard REV teleport, mint/burn, shared state, relay or global merge.
- No in-reducer transaction-aware proxy; the participant is an ordinary contract.
- No foreign participant adapter (A6), no production scale claim.
- The node-level route test covers one leg on the primary: the external gRPC reply surface is
  primary-only, so it is not a multi-shard route measurement. The two-shard coordinator path is
  covered by the casper gateway suite.
- The Lean module is a model, not a new numbered law row; the signature scheme itself is a
  hypothesis in the model, not proved there.

## Reproduce

```sh
cargo test -p rchain-casper --test generalized_txn -- --nocapture
cargo test -p rchain-casper --test gateway_generalized -- --nocapture
cargo test -p rchain-node --test generalized_txn -- --nocapture
```

At source `5e83580e0fce5a21a3622a6ee118f5d9e34d7ff4`; the test binaries are pinned in
`raw/test-binaries.txt`. The node test starts an in-process node and takes the heavyweight node lock;
allow several minutes.
