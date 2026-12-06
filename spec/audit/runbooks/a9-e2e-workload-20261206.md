# A9 — the end-to-end capability workload

**Issue:** [#749](https://github.com/rhovision-org/rholo/issues/749) (parent
[#688](https://github.com/rhovision-org/rholo/issues/688), row A9)
**Gate:** `A9-E2E-WORKLOAD`
**Evidence:** `spec/audit/evidence/a9-e2e-workload-20261206/`
**Source:** `7b3540e4b4d81a02b3d2aa8b1cb4bd74895fd5d6`; workload test binary
`f037b658101e937be99f384795aa4baed3bd0715a5c7081e8d0c0480b6a2abf2`, fixture peer
`4c04cd941f6e6664cccc687aa4bdc1a547e8700cea9d31d658d8f83b125704d7`

## Run

```sh
tools/a9-e2e-workload-drill.sh
python3 tools/evidence-pack.py verify \
  --record spec/audit/evidence/a9-e2e-workload-20261206 --require-pins
```

The drill built the fixture peer and the workload test binary, pinned their digests, ran the three
constituent witnesses, then the composite workload, checked the report's sample counts, and wrote the
transcript under `target/a9-e2e-workload/`. The verdict is **PASS**, locality `single-host`,
`execution_proven` false. It is a local drill, not a CI run, and it is not a release authorization.

## Topology

Three sequential scenes on one host, each in the configuration its capability was proven in:

1. **Sharded atomic** — one two-shard gateway (`/root` and `/root/child`), `gateway_conf` with
   autopropose and the dev deployer key; three two-leg escrow transactions through the admin
   `POST /api/v1/txn`.
2. **Native federation** — two in-process single-shard networks with their own network ids, distinct
   genesis, autopropose, and a funded disposable participant; five signed remote invokes each way.
3. **Foreign interop** — one in-process single-shard node with the outbox worker and a
   `tcp-testing-only` OCapN listener on loopback, plus the separate-process `ocapn-outbox-peer` on
   loopback; three committed intents.

The composite shape is deliberate; see [the design page](../../docs/src/contributor/e2e-workload.md#why-it-is-a-composite).

## What was run

| Clause | Witness |
|---|---|
| Native federation is reproducible in both directions | `raw/native_federation.log` (A1 witness); `raw/e2e_workload.log` federation samples |
| A sharded atomic workload commits with a terminal receipt | `raw/atomic_txn.log` (A4 witness); `raw/e2e_workload.log` two-leg samples |
| Foreign interop delivers a committed intent exactly once | `raw/outbox_e2e.log` (A6 arms); `raw/e2e_workload.log` outbox samples |
| The workload is measured | `raw/workload-report.json` (schema `a9-e2e-workload-v1`); the drill's 10/3/3 count guard |

The exact commands are in `raw/command.txt`; the clause-to-log map is `raw/assertions.md`.

## Measurement

| Observation | Reading |
|---|---|
| federation reply, source→target / target→source | median 5.3 s / 5.7 s (3.3–6.5 s) |
| federation reply→settlement | median 77 ms / 91 ms |
| two-leg commit | 41.2 s / 21.9 s / 21.2 s; all committed on the first client attempt |
| outbox enqueue→delivered | median 5.7 s (3.5–5.8 s) |

The long two-leg sample is the coordinator's own retry: its per-phase timeout is 30 s and the
commit's reply must be finalized before the coordinator sees it. A **terminal** abort is retried by
the workload with a fresh transaction id and every attempt would appear as `attempts > 1`; this run
needed none.

## Findings while building the witness

1. **`--exact` plus a name prefix runs zero tests.** The A6 drill's SIGKILL arm had recorded PASS
   without running (issue #745). This drill spells the workload's full name and checks
   `test result: ok. 1 passed`, the report's existence, and its sample counts.
2. **Finality needs a state transition.** On a `propose-on-deploy`-only gateway, finality stopped once
   a deploy's block was the last transition; the coordinator's leg reply stayed invisible and the
   transaction aborted at the 30 s timeout. Autopropose with the dev deployer key keeps a transition
   in every block.
3. **The coordinator's reply is finalized-state data.** Even with autopropose the commit runs near the
   same 30 s timeout (21–41 s in the pinned run), because the reply is read from finalized state. The workload
   retries a terminal abort with a **fresh** id (the same id returns the aborted record) and records
   every attempt.
4. **The in-flight list is eventually consistent with the terminal receipt.** A committed record can
   still be listed for a tick while the recovery pass finishes; the workload polls the list to empty
   with a bounded deadline rather than asserting on the first read.
5. **One simultaneous topology was measured and rejected.** Putting the two-shard gateway, the
   federation nodes and the outbox peer in one run adds no gate evidence and moves the synchronous
   commit next to its hard timeout; the three-scene composite is the honest shape.

## Evidence

`raw/` carries the four suite logs (`native_federation`, `atomic_txn`, `outbox_e2e`, `e2e_workload`),
`command.txt`, `run.log`, `build.log`, the source SHA, both binary digests, `assertions.md`, and the
workload report. `verify --require-pins` checks the digest chain, the pins and the authored
non-claims; it does not prove execution.

## Non-claims

One host, loopback only, in-process nodes plus one fixture peer; three sequential scenes, not one
simultaneous topology. Latency and settlement observations, not a throughput, TPS, production
benchmark or capacity claim; no multi-validator or multi-shard scaling measurement. The foreign peer
is the in-tree fixture; a real foreign implementation remains
[#734](https://github.com/rhovision-org/rholo/issues/734). Exactly-once is only relative to a peer
that persists and dedupes operation keys. The public Playground–Testnet demonstration remains
[#686](https://github.com/rhovision-org/rholo/issues/686). A9 remains P2, post-Mainnet and
non-gating. No consensus, genesis, block-format, reducer, fee-rule, system-process,
durable-identifier or Lean-law change; no RC arm; no D7 change.
