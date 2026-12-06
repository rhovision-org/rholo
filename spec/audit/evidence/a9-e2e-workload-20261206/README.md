# a9-e2e-workload-20261206

**Evidence locality.** `single-host`

## Scope

The first measured slice of A9 (parent [#688](https://github.com/rhovision-org/rholo/issues/688),
child [#749](https://github.com/rhovision-org/rholo/issues/749)): the gate wording is "reproducible
native federation, sharded atomic workload, foreign interop; measured scope". This run answers that
question on one host with three sequential scenes:

1. **Sharded atomic** — a two-shard gateway, three two-leg escrow commits through the admin
   `POST /api/v1/txn`, each terminal with both legs `ready`;
2. **Native federation** — two isolated single-shard networks, five signed remote invokes in each
   direction, finalized settlement and reply isolation;
3. **Foreign interop** — one node with the outbox worker and the separate-process
   `ocapn-outbox-peer` fixture, three committed intents delivered exactly once.

The drill first runs the three constituent witnesses in the configuration each was proven in, then
the composite workload, and checks the report's sample counts. The report records submit-to-reply,
submit-to-settlement and enqueue-to-delivery times, inclusion blocks, and finalized height/lag. No
timing value is an assertion.

## Provenance

| | |
|---|---|
| gate | `A9-E2E-WORKLOAD` |
| source | `7b3540e4b4d81a02b3d2aa8b1cb4bd74895fd5d6` |
| binary | `f037b658101e937be99f384795aa4baed3bd0715a5c7081e8d0c0480b6a2abf2` (workload test binary); fixture peer `4c04cd941f6e6664cccc687aa4bdc1a547e8700cea9d31d658d8f83b125704d7` |
| run | local drill; no CI run URL (see `raw/command.txt`) |
| reference | [#749](https://github.com/rhovision-org/rholo/issues/749) |
| packaged | `2026-12-06T00:24:22+00:00` |
| verdict | **PASS** |

Every file listed in `manifest.json` is hashed in `SHA256SUMS.json`. **`execution_proven` is
false**: the digests prove the bytes are the bytes, not that the run happened or that its verdict is
sound.

## Result

`tools/a9-e2e-workload-drill.sh` reported `PASS`. The four suite logs are in `raw/`:

- `native_federation.log` — the A1 witness, two isolated networks and both directions.
- `atomic_txn.log` — the A4 witness, a committed two-shard receipt across a restart and an abort
  with refund.
- `outbox_e2e.log` — the five in-process A6 arms (delivered once, lost reply, refusal, unreachable,
  worker disabled).
- `e2e_workload.log` — the composite workload, `test result: ok. 1 passed`.

The workload report (`raw/workload-report.json`, schema `a9-e2e-workload-v1`) carries **10** federation
samples, **3** committed two-leg transactions and **3** outbox deliveries. Its readings:

| Phase | Observation |
|---|---|
| federation, source→target | reply median 5.3 s (3.3–6.5 s), settle median 77 ms (52–209 ms) |
| federation, target→source | reply median 5.7 s (5.7–6.4 s), settle median 91 ms (61–137 ms) |
| two-leg commit | 41.2 s / 21.9 s / 21.2 s; every sample committed on its first client attempt |
| outbox delivery | settle median 5.7 s (3.5–5.8 s); delivered once each, nothing pending or refused |

**Shape finding.** The workload is a composite, not one simultaneous topology. The coordinator reads
a leg's reply from finalized state: with `propose-on-deploy` alone, finality stalled once a deploy's
block was the last state transition and the reply stayed invisible past the coordinator's 30 s phase
timeout (observed twice while building the witness). Autopropose with the dev deployer key keeps a
state transition in every block, but the synchronous commit still runs near that timeout — the 41.2 s
sample is the coordinator's own retry. The workload retries a **terminal** abort with a fresh
transaction id and records every attempt; none was needed in this run (`attempts` is 1 for all three).

## What this does not establish

- One host, loopback only, in-process node programs plus one fixture peer. This is not an off-host
  positive and carries no public-network or multi-host claim.
- Three sequential scenes, not one simultaneous topology; no cross-capability concurrency claim.
- Latency and settlement observations, not a throughput, TPS, production benchmark or capacity plan.
- No multi-validator or multi-shard scaling measurement.
- The foreign peer is the in-tree fixture; a real foreign implementation remains
  [#734](https://github.com/rhovision-org/rholo/issues/734). Exactly-once is only relative to a peer
  that persists and dedupes operation keys.
- The public Playground–Testnet demo remains
  [#686](https://github.com/rhovision-org/rholo/issues/686).
- A9 remains P2, post-Mainnet and non-gating. No consensus, genesis, block-format, reducer, fee-rule,
  system-process, durable-identifier or Lean-law change; no RC arm; no D7 change.

## Reproduce

```sh
tools/a9-e2e-workload-drill.sh
python3 tools/evidence-pack.py verify \
  --record spec/audit/evidence/a9-e2e-workload-20261206 --require-pins
```

Pins: source `7b3540e4b4d81a02b3d2aa8b1cb4bd74895fd5d6`; workload test binary
`f037b658101e937be99f384795aa4baed3bd0715a5c7081e8d0c0480b6a2abf2`; fixture peer
`4c04cd941f6e6664cccc687aa4bdc1a547e8700cea9d31d658d8f83b125704d7`. Both digests are in
`raw/binary-sha256.txt`.
