# Native atomic transactions (2PC)

**Status.** A4 in [#688](https://github.com/rhovision-org/rholo/issues/688), tracked in
[#721](https://github.com/rhovision-org/rholo/issues/721). Post-Mainnet, optional: no release arm and
no Mainnet gate. This page covers **two** transaction kinds on one coordinator: the original REV
escrow leg (`rho:txn`) and the generalized **invoke leg**, which calls an ordinary Rholang
participant's `prepare`/`commit`/`abort` arms with a caller-signed intent.

The coordinator is `casper/src/gateway/` with a node-local durable ledger; the operator surface is
the **admin-only** `POST /api/v1/txn` route. Laws 26–29 and 98–100 model the escrow path; the
generalized gate protocol and its authorization/reservation invariants are described below and
tested in `casper/tests/generalized_txn.rs` and `casper/tests/gateway_generalized.rs`.

## The two leg kinds

### Escrow

A leg is `(shardId, amount, to)` and moves REV *within that leg's shard* through `rho:txn`; the payer
is the coordinator key's own REV account. PREPARE debits and records `Prepared`; COMMIT credits;
ABORT refunds. All are idempotent under `txn_id`, terminal verbs refuse each other, an
abort-before-prepare writes a bounded tombstone, and phase two is gated on
`deployerId == coordinator`. Conservation is per shard (Law 98). No cross-shard teleport, mint or
burn.

### Invoke

A leg is `(shardId, targetUri, resource, expectedVersion, delta, callerPubKey, callerSignature)`. It
calls a participant contract at `targetUri`:

```
gate!(arm, *deployerId, *deployId, a, b, c, d, e, f, g)
```

- `prepare(txnHex, resource, expectedVersion, delta, preimage, callerPk, callerSig)` hashes the
  preimage, verifies the **caller's** signature over the digest, derives the coordinator's public
  key from `deployerId`, refuses a stale version or a conflicting reservation, and stores the
  reservation with the coordinator key.
- `commit(txnHex, intentDigest, coordinatorSignature, Nil…)` requires the stored digest, derives the
  commit deployer's key and requires it to equal the stored coordinator key, verifies the
  **coordinator's** signature over the digest, applies the reserved delta exactly once, advances the
  version, and records a terminal receipt. A repeated commit is the receipt.
- `abort(txnHex, Nil…)` clears only the matching reservation and records an aborted receipt.
- `read(resource, Nil…)` returns `(version, value)` without changing state.

The reference participant is
[`examples/transactional-gate/TransactionalGate.rho`](https://github.com/rhovision-org/rholo/blob/dev/examples/transactional-gate/TransactionalGate.rho)
with its [README](https://github.com/rhovision-org/rholo/blob/dev/examples/transactional-gate/README.md).
It is an ordinary deployed contract: no native process, no block format, no fringe change.

### The intent digest

The caller signs a canonical, length-prefixed preimage:

```
"rholo-general-txn-intent-v1" || txnId || shardId || targetUri || resource
    || expectedVersion(i64 LE) || delta(i64 LE) || callerPubKey
```

`intentDigest = blake2b256(preimage)`. The caller signs the 32-byte digest; the coordinator signs the
same digest at commit. `rho:crypto:secp256k1Verify` takes a 32-byte prehash and a DER signature, so
both signatures cover exactly this digest. The shard id is in the preimage: two legs with the same
target/resource/delta on different shards do not share a signature.

## Conflict detection and isolation

The participant owns concurrency control; the coordinator only aggregates votes.

- One reservation per gate. A second transaction's prepare is refused while a reservation is held.
- An `expectedVersion` that is not the current version is a stale-read refusal.
- COMMIT applies the reserved delta once and advances the version; ABORT releases the reservation.
- The version and reservation live in the contract's linear tuple-space state, which serializes
  calls. The platform has no CAS or version primitive for ordinary state; this is
  **participant-defined optimistic concurrency**, and the participant's contract is the isolation
  boundary.

The isolation level is: **one resource, one writer, read-version validation**. There is no read-set
across gates, no multi-resource atomicity inside one gate, and no global serializability claim. A
transaction that needs several resources uses one gate per resource and accepts that each gate
enforces its own rule.

## Decision authority and trust

Two independent signatures:

- **Caller authority.** The caller signs the intent digest. A coordinator cannot substitute a
  different target, resource, version, delta or caller key without invalidating the signature. The
  admin route verifies the signature before the node stores or signs anything; the participant
  verifies it again because the route is not the authority.
- **Coordinator authority.** The coordinator (the node's gateway key) signs the same digest at
  commit. The participant stored that key at prepare and refuses any other committer. A wrong or
  foreign decision signature leaves the reservation and the state untouched.

The coordinator is **one node, crash-fault-only**. A permanently lost coordinator still blocks a
prepared leg; the trust model does not become Byzantine or replicated. D-2R remains the gate for
cross-sovereign use: presumed-abort or a consensus decision log, or a dated decision to keep the
gateway a same-node primitive. The admin route is an operator surface (loopback admin listener,
`api-server.enable-txn-api = true`); a caller who can reach it submits their own signed intent, and
the operator can always refuse to coordinate.

## Recovery and membership change

The coordinator writes its decision before any phase-two deploy, re-drives terminal-incomplete
records, and re-reads the record under the per-`txn_id` lock before resuming. The invoke commit is
idempotent at the participant (the receipt), so a re-drive after a lost reply applies once. A
membership removal that would strand an unconfirmed obligation is refused at startup
(`stranded_legs`); the operator re-adds the member, starts, lets recovery finish, then retires. The
obligation never moves into consensus state.

A prepare whose reply timed out is still an **attempted** leg: the coordinator aborts every attempted
leg, and the participant's abort clears the reservation it may have taken.

## Operating it

- **Enable:** a multiple-membership node with a signing key and
  `api-server.enable-txn-api = true`. The routes are on the admin listener; a single-shard node or
  one without a key serves 404. See [operating the node](../node/operating.md#shard-memberships).
- **Escrow JSON** is unchanged: `{shardId, amount, to}`.
- **Invoke JSON:** `{shardId, kind:"invoke", target, resource, expectedVersion, delta, caller,
  callerSignature}`. `caller` is a SEC1 public key in hex (33 or 65 bytes); `callerSignature` is the
  DER signature over the intent digest, hex. The gateway signs the phase deploys with its validator
  key; the participant verifies both signatures.
- **Bounds:** at most 32 legs, one leg per shard in this slice (votes are keyed by shard); target ≤
  2 KiB, resource ≤ 256 bytes, DER signature ≤ 72 bytes. The route rejects an oversized leg before
  the node stores or signs it.
- **Observe:** `GET /api/v1/txn/{id}` returns the durable record, including the leg kind and the
  caller signature; re-submitting a terminal transaction returns the same receipt.

## Evidence

The D4 escrow-scope witness is `spec/audit/evidence/a4-d4-native-2pc-20261204/` (gate
`D4-NATIVE-2PC-ESCROW`). The generalized implementation is witnessed by
`casper/tests/generalized_txn.rs` (contract: commit, abort, stale version, conflicting reservation,
bad caller signature, foreign/wrong coordinator signature), `casper/tests/gateway_generalized.rs`
(gateway: two-shard commit, conflict, restart re-drive, timed-out prepare compensation) and
`node/tests/generalized_txn.rs` (admin route with a caller-signed invoke leg). The runbook and packed
record are under gate `D4G-GENERALIZED-2PC`.

Building the escrow witness also found and fixed a recovery race: the coordinator scanned the ledger
without the per-`txn_id` lock, so a stale snapshot could overwrite a concurrent decision. `resume`
re-reads under the lock; the regression is
`casper/src/gateway/mod.rs::tests::recovery_resumes_the_record_under_the_lock_not_the_stale_snapshot`.

## Fork classification

| Change | Class | Why |
| --- | --- | --- |
| Invoke leg, ledger v3, admin DTO, term builders | None | Node-local record and HTTP surface; legs are ordinary deploys |
| `TransactionalGate.rho` and its state | None | User-deployed contract; ordinary deploys and tuple-space state |
| Caller/coordinator signatures in the contract | None | Existing `rho:crypto:*`; no new system process |
| `rho:txn`, native state, `FinalizedFringe`, block/deploy encoding | Not touched | Fork-class; avoided |
| Consensus decision log / cross-sovereign authority | Not proposed | #51 category A; D-2R remains |

## What this does not claim

- One resource per gate; no read-set across gates, no multi-resource atomicity inside one gate, and
  no serializability beyond the participant's version/reservation rule.
- No cross-sovereign 2PC, Byzantine/replicated coordinator or consensus decision log. D-2R stays
  open; one node, crash-fault-only.
- No presumed-abort or non-blocking 3PC; a prepared participant may block while the decision is
  unreachable.
- No cross-shard REV teleport, mint/burn, shared state, relay or global merge.
- No in-reducer transaction-aware proxy; the participant is an ordinary contract.
- No foreign atomicity or foreign participant adapter (A6).
- No production scale claim.
