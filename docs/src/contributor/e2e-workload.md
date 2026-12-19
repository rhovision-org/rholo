# The end-to-end capability workload (A9)

This page describes the first measured slice of A9 (parent
[#688](https://github.com/rhovision-org/rholo/issues/688), child
[#749](https://github.com/rhovision-org/rholo/issues/749)): one reproducible single-host workload that
runs the three delivered pre-Mainnet capabilities and records what they cost. It answers A9's gate
wording — "reproducible native federation, sharded atomic workload, foreign interop; measured scope" —
for a local, single-host topology.

It is **not** a benchmark, a throughput number or a capacity plan. The run is a correctness witness
with latency observations attached; no timing value is an assertion.

## What runs

The test is `node/tests/e2e_workload.rs`, one `#[ignore]`d arm:

```
a_reproducible_single_host_workload_composes_federation_2pc_and_outbox
```

It is a composite of three sequential scenes, each in the configuration its capability was proven in:

| Scene | Topology | What the arm asserts |
|---|---|---|
| sharded atomic | One two-shard gateway (`/root`, `/root/child`), `gateway_conf`, autopropose with the dev deployer | Three two-leg escrow commits through the admin `POST /api/v1/txn`; each receipt is terminal, both legs vote `ready`, a re-fetch is identical, and a terminal record leaves the in-flight list |
| native federation | Two isolated single-shard networks with own network ids and distinct genesis | Five signed remote invokes in each direction; finalized settlement, the participant as the destination deployer, the reply in the settled block, and reply isolation on the source |
| foreign interop | One single-shard node with the outbox worker and the separate-process `ocapn-outbox-peer` fixture | Three committed intents delivered exactly once; `/api/v1/outbox` reports nothing pending or refused and the peer's durable applied set counts each operation once |

The run is driven by `tools/a9-e2e-workload-drill.sh`, which first runs the three constituent
witnesses (`native_federation`, `atomic_txn`, `outbox`), then the workload, checks the report's sample
counts, and packs the evidence.

## The report

`A9_WORKLOAD_REPORT` names the output path. The schema is `a9-e2e-workload-v1`; it carries the
topology of each scene, the workload parameters, and per-phase samples with a summary of
`reply_ms`/`settle_ms`/`admission_ms` (federation), `commit_ms`/`total_ms` (two-leg), and
`settle_ms` (outbox). Each commit sample also records `attempts` and the aborted records, if any.

The checked-in evidence for this slice is
`spec/audit/evidence/a9-e2e-workload-20261206/`; the runbook is
`spec/audit/runbooks/a9-e2e-workload-20261206.md`.

## Why it is a composite

The coordinator reads a leg's reply from **finalized** state, and finality in this build advances on
state transitions. Two observations while building the witness drove the shape:

- With `propose-on-deploy` alone, finality stalled once a deploy's block was the last state
  transition, so the leg's reply stayed invisible past the coordinator's 30 s phase timeout. That
  aborted the transaction.
- With autopropose (and the dev deployer, so every block carries a transition) the commit succeeds,
  but it takes ~18–57 s — close to that same 30 s timeout, with the coordinator's own retry visible in
  the long samples.

The workload therefore runs the two-shard scene with autopropose and the dev deployer, and retries a
**terminal** abort with a fresh transaction id (the same id returns the aborted record); every attempt
is recorded in the report. Running all three capabilities on one simultaneous topology was measured
and rejected: it buys no additional gate evidence and puts the synchronous commit next to a hard
timeout. The report labels the composition, and the non-claims say "three sequential scenes, not one
simultaneous topology".

## Running it

```sh
tools/a9-e2e-workload-drill.sh
```

or the arm alone:

```sh
cargo test -p rchain-node --test e2e_workload \
  a_reproducible_single_host_workload_composes_federation_2pc_and_outbox \
  -- --ignored --exact --test-threads=1 --nocapture
```

The test binary and the fixture peer are pinned by the drill; the evidence record is verified with
`tools/evidence-pack.py verify --require-pins`.

## What it does not claim

- One host, loopback only, in-process node programs plus one fixture peer; not an off-host positive.
- Three sequential scenes, not one simultaneous topology; no cross-capability concurrency claim.
- Latency and settlement observations, not a throughput, TPS or capacity claim; no multi-validator or
  multi-shard scaling measurement.
- The foreign peer is the in-tree fixture; the CapTP foreign-peer acceptance is recorded in
  [decision record 734](decision-record-734.md), and this workload does not claim a real outbox
  participant. Exactly-once is only relative to a peer that persists and dedupes operation keys.
- The public Playground–Testnet demonstration remains
  [#686](https://github.com/rhovision-org/rholo/issues/686). A9 remains P2, post-Mainnet and
  non-gating; no RC arm and no D7 change.
