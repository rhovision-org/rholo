# The native/foreign outbox (A6/D6)

**Status:** pre-Mainnet subset delivered 2026-12-05. It adds no release authorization and no
RC-1…RC-7 arm.

[#688](https://github.com/rhovision-org/rholo/issues/688) §9 fixes the shape of a foreign call: it is
an **asynchronous effect, never a native 2PC participant**. A native commit records a durable intent;
an off-chain worker makes the CapTP call; native settlement and foreign completion are reported
separately. This page describes the delivered default path
([#740](https://github.com/rhovision-org/rholo/issues/740)).

## Two halves, two trust boundaries

**Consensus holds only the immutable intent.** `rho:rchain:outbox` writes it into the native store
under `PREFIX_OUTBOX = 0x0C`, in the same deploy as the native effect it belongs to. The intent is in
the block's post-state, so it is finalized if and only if that effect is.

**Delivery state is node-local.** Attempts, results and refusals live in the node's `outbox` LMDB
database, never in a block. No other validator runs the worker, and no foreign outcome can enter a
state hash or reverse a finalized effect.

## Consensus half

Two leaf kinds share the prefix:

| Leaf | Key | Content |
|---|---|---|
| entry | `B2("rchain:outbox:entry:v1" ‖ op_key)` | the operation key, committed height, sturdyref locator, method, and the canonical `Par` payload |
| block index | `B2("rchain:outbox:index:v1" ‖ height ‖ sender ‖ seq)` | a sorted list of the operation keys enqueued in that block |

The index is **per block, not per height**. In a DAG, two sibling blocks at one height that wrote a
height-keyed leaf would be an artificial native-state conflict; blocks in one chain that share a
block's index leaf are ordered dependencies. The key is unique to a block, so multiple enqueues in a
block read-modify-write through the overlay without a pre-state race.

The worker cannot enumerate a prefix (the native history reader is keyed-read only — the same limit
ERTP's totals report), so it needs the index: it reads the index leaves of the finalized blocks and
then each entry leaf.

### The call

Calls are flat, like every dispatch contract: `outbox!("enqueue", args…, ret)`.

```rholang
new outbox(`rho:rchain:outbox`), deployerId(`rho:rchain:deployerId`), ret in {
  outbox!("enqueue", nonce32, *deployerId, sturdyref, "apply", payload, *ret) |
  for (@reply <- ret) { Nil }   // (true, ("enqueued", opKey, height)) or (false, reason)
}
```

The operation key is `B2("rchain:outbox:op:v1" ‖ deployer ‖ nonce)`. Per-deployer scoping means one
deployer cannot occupy another's nonce; re-submitting the same nonce with the same intent is
idempotent (`"already-enqueued"`), and re-submitting it with a different intent is refused. The caller
supplies the 32-byte nonce; a client should derive it from a logical sequence it persists, because the
nonce is the retry identity.

`status` reads the committed intent back: `(true, (opKey, height, locator, method))`, or
`(false, "no such outbox entry")`.

### What is refused at enqueue

The payload must be **crossable**: the same domain as `ocapn/src/par_value.rs` — ground values,
lists/tuples without remainders, string-keyed maps; no unforgeable names, bundles, sets, sends,
receives, `new`, matches, connectives or operators. `rholang` cannot depend on `ocapn` (it is built
for `wasm32-unknown-unknown`, and `ocapn` is host-only), so the rule is mirrored and
`node/tests/outbox_par_value.rs` pins the mirror to `par_to_value` over a corpus. A payload that
cannot cross is refused **in consensus**, writing nothing, rather than failing later in a worker with
no state to report it against.

Bounds are named refusals: 2 KiB locator, 128-byte method, 16 KiB canonical payload, 64 intents per
block. The write is priced by the exact read+write length before anything is written; a duplicate or
a refusal charges only its reads and mutates nothing.

## Node half

The worker is **off by default**. It runs once per member shard over that shard's data directory and
is configured under `api-server`:

```hocon
outbox-worker-enabled = true
outbox-worker-peer = "ocapn://…/s/…"       # the one peer this node will dial
outbox-worker-poll-interval = 30 seconds
outbox-worker-delivery-timeout = 10 seconds
```

Enabling it requires at least one bound OCapN transport (the dialer is built from the transports the
listener binds), and a valid sturdyref. A loopback peer also needs `ocapn-deny-local-dial = false`.

### Why one configured peer

An intent's locator is **caller-chosen consensus data**. A worker that dialed whatever a deploy names
would be an SSRF primitive with durable state: any deployer could aim the node at an address, and the
intent would persist. The worker therefore dials exactly `outbox-worker-peer`; an intent naming any
other peer is refused (terminal) with a reason the operator can see.

### The loop

1. **Scan** the trailing `OUTBOX_SCAN_WINDOW` (256) finalized heights. For each block at those
   heights that is in the finalized tip's `seen` closure, read its index leaf at the **tip's**
   post-state root; native state accumulates, so an ancestor's leaf is readable there. A window rather
   than a monotone cursor is deliberate: finality is monotone at the *block* level, and a block below
   the tip can finalize later when branches merge. Re-scanning is safe because the ledger is keyed by
   operation key.
2. **Record** a `Pending` delivery record for every intent the ledger does not know, durably and
   **before any I/O**.
3. **Deliver** up to 32 pending records per tick, sequentially. Before each attempt, re-check that the
   committed block is still finalized and write the attempt to the ledger; then dial, deliver, and
   record `Delivered`, `Refused` (terminal) or `Pending` (retry). Backoff is deterministic and capped:
   `min(300 s, 1 s << min(attempts, 8))`.

The ledger is bounded at 10,000 records and refuses a *new* record at the cap while always allowing an
update, so a record it holds can always reach a terminal state.

### Operator surface

`GET /api/v1/outbox` on the **admin** listener reports, per shard, the scan height, pending/delivered/
refused counts, and the head of the pending queue with each row's operation key, height, attempts and
last error. It is a **read**: there is deliberately no force-retry route. A retry trigger would be an
egress primitive with no authorization story, and a pending record already retries under its backoff.
The route answers 404 when the worker is disabled.

## What is and is not claimed

- **Exactly-once is relative to a peer that persists and dedupes operation keys.** The worker reuses
  the key on every retry; the peer is what makes a duplicate harmless. Without that, no exactly-once
  claim is possible and none is made.
- **Native finality is independent of the foreign outcome.** A refusal, a timeout or an unreachable
  peer leaves the committed intent and its block untouched; only the node-local delivery record moves.
- **Recovery.** A restart re-scans the committed window, finds the `Pending` record and retries under
  the same key. `node/tests/outbox.rs` includes a SIGKILL arm: the peer applies, the node is killed
  before it records the result, the peer is restarted over its persisted applied set, and the retried
  intent is answered as a duplicate — one application.
- **Not delivered:** a foreign *transactional participant* adapter and foreign atomicity; a
  session-to-deployer binding (Law 63a / AUDIT C221); outbox or delivery-record garbage collection;
  an off-host or public-network claim. The CapTP foreign-peer acceptance is recorded in
  [decision record 734](decision-record-734.md); the outbox's peer remains the in-tree fixture and
  no foreign transactional participant is claimed. Mainnet readiness stays in #730 / D7.

## Evidence

`spec/audit/evidence/a6-d6-native-outbox-20261205/` (gate `A6-D6-NATIVE-OUTBOX`, locality
`local-devnet`, `execution_proven` false, pins) and
`spec/audit/runbooks/a6-d6-native-outbox-20261205.md`; drill `tools/a6-d6-outbox-drill.sh`. The new
prefix, leaf formats, urn and dispatch ids are consensus-visible but pre-mainnet: no chain has run
`PREFIX_OUTBOX`, and there is no genesis-content change. No Lean law is added; A6 has no law cluster.
