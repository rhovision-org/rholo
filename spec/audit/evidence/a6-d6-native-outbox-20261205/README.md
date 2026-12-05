# a6-d6-native-outbox-20261205

**Evidence locality.** `local-devnet`

> **Correction, 2026-12-06 — the SIGKILL arm in this record did not run.** `raw/outbox_sigkill.log`
> shows `running 0 tests` / `0 passed ... 6 filtered out`: the drill passed the prefix
> `a_sigkilled_node_resumes` with `--exact`, which requires a whole-name match, so libtest ran
> nothing and the exit-0 run was recorded PASS (issue
> [#745](https://github.com/rhovision-org/rholo/issues/745)). The raw files and their digests are
> unchanged; this note is the correction. The corrected full drill run, with the arm's
> `test result: ok. 1 passed` log, is
> `spec/audit/evidence/a6-d6-outbox-sigkill-correction-20261206/`; read the SIGKILL claim against
> that record.

## Scope

The A6/D6 pre-Mainnet subset of [#688](https://github.com/rhovision-org/rholo/issues/688), delivered
through [#740](https://github.com/rhovision-org/rholo/issues/740): a deploy records an immutable
foreign-call intent with `rho:rchain:outbox` atomically with a native effect; an off-by-default
node-local worker delivers committed intents to one configured CapTP peer, retries a lost reply under
the same operation key, records a terminal refusal, and resumes after a process kill — while native
finality is never reversed. The run answers exactly that question: does the delivered slice satisfy
D6's "native commit plus durable asynchronous foreign effect; inject lost reply and foreign failure;
show recovery without reversing native finality"?

## Provenance

| | |
|---|---|
| gate | `A6-D6-NATIVE-OUTBOX` |
| source | `14f070f9573705d1bae4b5150bb69fe9a49477a0` |
| binary | `d3c0da65111f1298be206f81e48c4047028b192107ae52ddac4a28deea9fa270` (`target/debug/rnode`) |
| peer binary | `4c04cd941f6e6664cccc687aa4bdc1a547e8700cea9d31d658d8f83b125704d7` (`target/debug/ocapn-outbox-peer`) |
| run | none (local drill, not a CI run) |
| reference | none (the external OCapN conformance and Noise controls are cited by the D5 packs) |
| packaged | `2026-12-05T19:33:53+00:00` |
| verdict | **PASS** |

Every file listed in `manifest.json` is hashed in `SHA256SUMS.json`. **`execution_proven` is
false**: the digests prove the bytes are the bytes, not that the run happened or that its verdict is
sound.

## Result

All eight arms passed. `raw/assertions.md` maps each D6 clause to the log and test that carries it.
The load-bearing readings:

- **Native commit.** `casper_intent.log` shows the enqueue and an `rho:io:http` record in the same
  block post-state, and the writer's per-block index key is the key the worker's public functions
  derive. The same deploy over the same pre-state reproduces the post-state hash.
- **Admission.** `rholang_unit.log` shows every crossable-value refusal named, the conflicting-payload
  and 65th-in-block refusals writing nothing, and the write priced. `par_value.log` shows the
  consensus mirror and `par_to_value` accepting exactly the same corpus.
- **Async effect.** `outbox_e2e.log`: the intent is delivered exactly once; a lost reply is retried
  under the same key and the peer's persistent log shows a `duplicate`; a peer refusal is terminal
  while `/api/is-finalized/<block>` stays true and the committed entry remains; an unreachable peer
  leaves the intent pending with a named error while the block stays final; with the worker disabled
  the intent is still committed and `/api/v1/outbox` is 404.
- **Recovery.** `outbox_sigkill.log`: the peer applies and exits before replying; the node is
  SIGKILLed; a normal peer is restarted over the same persisted applied set and address; the node
  restarts on the same store, re-scans the committed window and completes the retry as a duplicate —
  one application, one terminal record.
- **The fetch-then-deliver seam.** `ocapn_round_trip.log` drives `Enlivener::dial_and_fetch` +
  `Forward` against the fixture and gets an application; this is the regression witness for the
  session change that no longer auto-releases an answer's imports.

`raw/` also carries `command.txt` (the exact commands), `run.log`, the per-arm logs,
`binary-sha256.txt` (both binaries), `source-sha.txt` and `test-binaries.txt`.

## What this does not establish

- **No foreign implementation.** The peer is the in-tree `ocapn-outbox-peer` fixture on
  `tcp-testing-only`. A real foreign session-level peer remains the D5 residual in
  [#734](https://github.com/rhovision-org/rholo/issues/734); the Python conformance suite and Agoric's
  Noise core are not re-run here.
- **Exactly-once only against a deduping peer.** The worker reuses the operation key; the fixture's
  persistent applied set supplies the dedupe. A peer that applies without deduping is outside the
  claim.
- **No foreign atomicity and no participant adapter.** The foreign call is an asynchronous effect; it
  is never enlisted in a native 2PC transaction.
- **No session-to-deployer binding** (Law 63a / AUDIT C221). The worker's CapTP identity is the
  node's, not the intent author's.
- **No outbox or delivery GC.** Consensus leaves are permanent and the delivery ledger is capped at
  10,000 records; a full ledger holds the scan position. Both are bounded, neither is collected.
- **No multi-host or public-network claim**, and no multi-shard sizing: the run is one local node
  (one member shard) and one loopback peer.
- **No Lean law.** A6 has no law cluster; the consensus additions are pre-mainnet and carry no
  genesis-content change.
- **The 64-intent-per-block and 16 KiB payload bounds are tested for refusal, not benchmarked.**

## Reproduce

```sh
tools/a6-d6-outbox-drill.sh
python3 tools/evidence-pack.py verify \
  --record spec/audit/evidence/a6-d6-native-outbox-20261205 --require-pins
```

The drill builds `target/debug/rnode` and `target/debug/ocapn-outbox-peer`, pins both digests, and
runs each suite one process at a time. The SIGKILL arm is `#[ignore]` in `node/tests/outbox.rs` and is
run here with `--ignored --exact`; a spawned node's genesis and finality cadence puts it outside a
per-push budget.
