# A6/D6 — native/foreign async outbox

**Issue:** [#740](https://github.com/rhovision-org/rholo/issues/740) (parent
[#688](https://github.com/rhovision-org/rholo/issues/688), row A6, demo gate D6)
**Gate:** `A6-D6-NATIVE-OUTBOX`
**Evidence:** `spec/audit/evidence/a6-d6-native-outbox-20261205/`
**Source:** `14f070f9573705d1bae4b5150bb69fe9a49477a0`; `rnode`
`d3c0da65111f1298be206f81e48c4047028b192107ae52ddac4a28deea9fa270`, fixture peer
`4c04cd941f6e6664cccc687aa4bdc1a547e8700cea9d31d658d8f83b125704d7`

## Run

```sh
tools/a6-d6-outbox-drill.sh
python3 tools/evidence-pack.py verify \
  --record spec/audit/evidence/a6-d6-native-outbox-20261205 --require-pins
```

The drill built both binaries, pinned their digests, and ran eight suites one process at a time. The
verdict is **PASS**, locality `local-devnet`, `execution_proven` false. It is a local drill, not a CI
run, and it is not a release authorization.

## Topology

One standalone `rnode` (one member shard, `--dev-mode --autopropose --propose-on-deploy`) with a
`tcp-testing-only` OCapN listener on loopback, and one separate-process `ocapn-outbox-peer` on
loopback. The node's worker is enabled with that peer's sturdyref as `outbox-worker-peer`, a 100 ms
poll and a 700 ms delivery timeout. The SigKILL arm adds a second phase: the peer exits after
applying, the node is SIGKILLed, a normal peer is restarted over the same state directory and
address, and the node restarts on the same store with `--expected-genesis-hash`.

## What was run

| Clause | Witness |
|---|---|
| Native commit: intent + native effect in one post-state; index key agreement; determinism | `casper/tests/outbox_intent.rs` |
| Admission and bounds: crossable rule, conflict, 64/block, bad locator, gas | `rholang/src/outbox.rs`, `native_state.rs`, `system_processes.rs` unit tests |
| Consensus/bridge agreement | `node/tests/outbox_par_value.rs` |
| Ledger durability, reopen, cap, canonical decode | `casper/src/outbox/ledger.rs` unit tests |
| Worker state machine: Pending-before-I/O, retry identity, terminal refusal, unfinalized hold, backoff | `casper/src/outbox/worker.rs` unit tests |
| Delivered once; lost reply retried; refusal with finality untouched; unreachable peer; worker disabled | `node/tests/outbox.rs` (in-process arms) |
| SIGKILL restart, no duplicate foreign effect | `node/tests/outbox.rs` (`#[ignore]`, run by the drill) |
| Fetch-then-deliver over a real socket | `ocapn/tests/outbox_peer_round_trip.rs` |

The exact commands are in `raw/command.txt`; the clause-to-log map is `raw/assertions.md`.

## Findings while building the witness

1. **A fetched object could not be delivered to.** `Session::handle_deliver` auto-released every
   import in a delivery's arguments, including the object in a promise's `fulfill` answer. The peer
   therefore deleted the export the resolver was about to use, and the follow-up delivery failed with
   `no such export or answer`. Fixed: an answer's imports are not auto-released; the resolver decides
   whether to retain them, and the (bounded) export table is the only cost. The regression witness is
   `ocapn/tests/outbox_peer_round_trip.rs`; the existing OCapN suites, including handoffs and
   promises, still pass.
2. **Dispatch-contract calls are flat.** `outbox!("enqueue", nonce, *deployerId, …)` — the handler
   receives `[op, rest]`. Writing the arguments as a list produced `rest.len() == 1` and a confusing
   "expects …" error. The API schema row and the design page show the flat form.
3. **A promise value is not a value until retained.** The `Forward` the node's sink builds is the
   first in-tree user of a fetched object as a *later* delivery target; the admin dial route only
   returned the raw value. The GC fix above is what makes the pattern sound.
4. **Enabling the worker needs a bound transport.** The dialer is built from the transports the
   listener binds, so the startup check refuses `outbox-worker-enabled` with no `ocapn-listen*`.
   This is a named refusal rather than a worker that silently never dials.
5. **A restart needs a checkpoint certificate.** A node whose DAG has blocks but no stored
   certificate refuses to start ("the accepted state cannot be attributed"), so the SIGKILL arm
   waits for `checkpoint.anchorHeight >= 1` before the kill. That is the A10/D8 succession rule, not
   an outbox rule, and the arm is drill-only for that reason.
6. **The fixture delays replies, not applications.** In `DropReplyOnce`/`DieAfterApplyOnce` the
   application is persisted before the reply is withheld or the process dies. That is what makes the
   crash window *after the effect, before the record* reproducible rather than timing-dependent.

## Evidence

`raw/` carries the eight suite logs, `command.txt`, `run.log`, both binary digests, the source SHA,
the test-binary digests and `assertions.md`. `verify --require-pins` checks the digest chain, the
pins and the authored non-claims; it does not prove execution.

## Non-claims

The peer is the in-tree fixture on `tcp-testing-only`; no real foreign implementation is claimed
(that is [#734](https://github.com/rhovision-org/rholo/issues/734)). Exactly-once is only relative to
a peer that persists and dedupes operation keys. No foreign transactional participant adapter, no
foreign atomicity, no session-to-deployer binding (Law 63a / AUDIT C221), no outbox or delivery GC,
no multi-host or public-network claim, no multi-shard sizing. The consensus additions
(`PREFIX_OUTBOX`, leaf formats, urn and dispatch ids) are visible in state but pre-mainnet, with no
genesis-content change; no Lean law is added. This gate adds no RC arm and does not change D7.
