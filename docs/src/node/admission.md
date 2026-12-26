# Ingress admission: the pool, the permit budget and the concurrency bounds

Three mechanisms sit around the deploy and explore routes, and they answer different questions. The
**deploy pool** is the throttle (Law 86): it bounds how much pending work the node holds, and a full
pool refuses with **429 + `Retry-After`**. The **headroom permit budget** bounds how much executes at
once; memory pressure never refuses admission. The **HTTP in-flight bounds** are opt-in operator
concurrency caps and also answer 429.

The history of the removed memory gate — a boolean 503 for every deploy and explore below the
throttle floor, which turned an undersized host into a network-wide liveness failure — is in
[Incident history](incident-history.md#ingress-admission-and-the-memory-gate).

## The pool is the throttle (on)

`casper/src/dag.rs` bounds the pending pool by count, term bytes, per-deployer share and per-deployer
rate. Those are **real bounds** and the only conditions that refuse an otherwise valid deploy:

- **HTTP** `429` + `Retry-After: 1` (or the computed value, once the drain estimate lands) with a
  JSON body naming the bound — pool count, term bytes, deployer share or rate. A malformed request,
  a bad signature, a wrong shard or an expired anchor remains `400`.
- **gRPC** `RESOURCE_EXHAUSTED` with a `retry-after` metadata key on the external deploy service.
- **A duplicated deploy** is refused by the pool's duplicate reservation before the parse; it is not
  a new admission.

`acceptsDeploys` on `/api/status` is the pool's count/byte capacity. `degraded` is the fallback state
machine's **advisory** word; it does not gate admission. A node that cannot execute now holds the
work and, when the relay is enabled, offers it to peers. A deploy with a free slot is accepted under
`normal`, `throttled`, `critical` and `unavailable`.

The term bound (128 KiB) is applied after the body decode, so the decode caps — 16 MiB gRPC / 2 MiB
HTTP — remain above it; that asymmetry is a known residual in
[the resource-safety case](../spec/resource-safety-case.md), not the admission verdict. The
per-deployer admission and the HTTP/gRPC peer ingress also charge the term's bytes against a fixed
term-byte budget (`casper::pool::MAX_DEPLOY_BYTES_PER_SEC`, 64 KiB × 100/s with a one-second burst),
so raising the per-deploy bound does not raise the parse work one identity or peer can demand: a
128 KiB term is admitted at half the request rate.

## The headroom permit budget (on)

`casper/src/budget.rs` turns the watchdog's headroom into a small permit count:
`headroom = 0 → 0`, otherwise `max(1, min(cap, headroom / 64 MiB))`, capped by
`min(8, available_parallelism)`. Execution takes the floor and exploration the surplus (at most two),
so a node with one permit still makes chain progress. `node/src/resources/budget.rs` holds the
in-flight counters; a request that cannot take a permit is refused **429 + `Retry-After`**, never 503.
The limit follows the five-second snapshot, so a recovering node raises it without a restart, and
in-flight work is never revoked.

Critical/Unavailable still stops block production (the host is in OOM territory); it does not stop
admission or relay. The operator status reports `executionPermits` and `explorePermits`.

## The HTTP concurrency bounds (opt-in)

Both settings are **unset/disabled by default**:

| Variable | Scope | Accepted setting |
| --- | --- | --- |
| `RNODE_HTTP_MAX_INFLIGHT_DEPLOY` | POST `/api/deploy`, `/api/v1/deploy` | integer 1–1024 |
| `RNODE_HTTP_MAX_INFLIGHT_EXPLORE` | All four legacy/v1 `explore-deploy` and `explore-deploy-by-block-hash` routes | integer 1–1024 |

An explicitly malformed, zero or oversized setting fails public HTTP listener startup. Both budgets
are separate. Saturation returns HTTP **429**, JSON `"HTTP in-flight capacity exhausted"` and
`Retry-After: 1`, before body decoding, without queuing. A permit remains held through the downstream
handler future and is released on completion or cancellation.

The served `GET /api/v1/openapi.json` contract covers **all six** POST deploy/explore legacy and v1
aliases, including the `429` response, its JSON error string and the `Retry-After` header. The
`openapi_http_admission_refusal_matches_all_six_live_aliases` regression checks each declared alias
against the actual refused router.

**Example only on a disposable test node (not production sizing):**

~~~sh
RNODE_HTTP_MAX_INFLIGHT_EXPLORE=2 RNODE_HTTP_MAX_INFLIGHT_DEPLOY=4 rnode run ...
~~~

## The pending-work relay (opt-in)

`RNODE_DEPLOY_RELAY=1` offers each admitted deploy to the connected peers' external deploy service
(`RNODE_DEPLOY_RELAY_PORT` overrides the destination port; by default the port is derived per peer
as its advertised protocol port + 1, e.g. 40400 → 40401 and 41400 → 41401;
`RNODE_DEPLOY_RELAY_FANOUT` caps the peers). The receiver runs the **same** ingress validation as a
direct submission and pools the deploy; the sender keeps its own row. A bounded seen set stops a
deploy circulating. The relay is off by default: a network whose peers do not expose the API port
would spend a dial per deploy for nothing. It is the answer to a constrained node being the only
proposer of the work it holds (Law 86e).

## Read-only visibility

`GET /api/v1/admission` publishes only the configured HTTP concurrency budgets, not the pool and not
a node-health verdict:

~~~json
{"deploy":{"configured":true,"limit":4,"inFlight":1,"available":3},
 "explore":{"configured":true,"limit":2,"inFlight":2,"available":0}}
~~~

When a budget is disabled, it is `{"configured":false}`. The sampled headroom, floors, recovery
boundary, permit limits and sample age are on the operator status (`/api/v1/status/operator`), which
is the surface that carries numbers. A snapshot is not a memory budget, network readiness, finalised
height, or validator safety guarantee.

## Finality is not admission

**Decision (2026-11-02): option 2 — bounded speculative admission, with finality exposed
separately.** `acceptsDeploys` is unchanged: it answers only whether the local deploy pool has room
under its count and term-byte bounds (Law 86a). It is **not** a claim that the network can include,
execute or finalize a deploy. No finality input is added to the deploy route; the pool's existing
bounds are the whole admission policy. "Speculative" means the node may include and execute work that
is not yet final, bounded by the pool and permit budgets rather than by finality.

A deploy crosses four distinct states, and a client must read the one it needs:

| state | reading | meaning |
|---|---|---|
| accepted | `POST /api/v1/deploy` → 200 with the deploy id | the request validated and a pool slot was free; nothing is included |
| pooled | `GET /api/v1/deploy-settlement/{id}` → `stage: "pooled"`; `GET /api/v1/deploy-status/{id}` → `NotProcessed` with `Pooled` | held by this node, unexecuted |
| included / executed | deploy status → `ProcessedWithSuccess` / `ProcessedWithError`; settlement `stage` `includedUnfinalized` or `finalityUnknown` | a block carries the deploy and the reducer ran; the block is not final |
| settled | settlement `stage: "finalizedSuccess"` and `settlementConfirmed: true` | the deploy's **inclusion block** is finalized and the finalising merge kept it; this is the only settlement statement |
| rejected | settlement `stage: "finalizedRejected"` and `settlementConfirmed: false` | a finalized merge rejected this deploy in favour of a conflicting one (issue #803); never settled |

`ProcessedWithSuccess` is **not** settlement. An application that treats it as final has the
block-1781 defect.

`GET /api/v1/finality-observation` reports a **node-local** sample: `latestBlockNumber`,
`finalizedBlockNumber`, `finalizedBlockHash`, `observedFinalityLag`, `observedAtUnixMs`, and
`availability: "unknown"`. The last is deliberate: one node cannot prove live bonded quorum, so the
route never guesses. A missing or inconsistent source returns 503 with null fields - unknown, never
healthy. `observedFinalityLag` is `maxObservedHeight − finalizedBlockNumber`, the same quantity as
`/health.finalizedLag`; record both heights beside it.

On `/health`, `finalizedHeight`, `finalizedLag`, `lastFinalityAgeMs` and `lastBlockAgeMs` are the
local signal; `finalityStalled` is the alarm. `ready` deliberately does **not** include finality, and
a node can be `ready` while the network cannot finalize. `selfValidationRefusal` names a local
proposal failure and is not an admission signal. `primaryFringeMergeRefused` reports a primary-shard
proposal refused by the finalised floor and adds the `fringe_merge_refused` readiness reason; it
clears after an accepted local block's announcement callback returns.

gRPC is the same contract without a new route: the deploy response carries the deploy id; deploy
status/`FindDeploy` gives `NotProcessed`/`ProcessedWithSuccess`/`ProcessedWithError`; `IsFinalized` is
read against the **inclusion block**; `LastFinalizedBlock` is a node-local frontier. The gRPC
`Status` RPC is not a quorum signal.

**Recovery.** When a strict supermajority of bonded stake is live again, finality resumes and a
previously `includedUnfinalized` deploy becomes `finalizedSuccess` without resubmission. Until then it
remains `includedUnfinalized` or `finalityUnknown`; it is never reported as settled. A deploy already
included is not silently lost by a finality stall: its block either finalizes after recovery or the
node reports the execution error. No retry policy beyond the pool's bounds is defined.

**Partitions and staleness.** A partitioned or stale node may answer `finalityUnknown` or
`includedUnfinalized`; it must never answer `finalizedSuccess` from a stale fence. No admission
decision reads any finality signal.

**What this is not.** Not a quorum oracle, not a finality guarantee, not a redefinition of
`acceptsDeploys`, and not a change to the deploy route's retry or refusal behaviour. A client that
needs independent confirmation compares finalized hashes and verifies finality attestations across
validators.

## Choosing the limits

1. Run the negative cases: a full pool, a refused share/rate, a malformed body, every legacy/v1
   alias before JSON decode, 429 + `Retry-After`, independent budgets, permit release, and operator
   status access under pressure (`cargo test -p rchain-node --lib`; `cargo test -p rchain-casper
   --lib batch::` and the two `runtime_manager::tests::a_*_batch_*` equivalence tests).
2. Compare the same binary and workload in a constrained cgroup and on a healthy host, in an
   isolated disposable environment: tail latency, 429 rates, memory high watermarks, RPC and
   finality progress, and post-cancellation permit recovery. Do not stress a public testnet.
3. Choose concurrency limits from measured per-node/cgroup capacity. Do not reuse the replay
   estimate as a steady-state number, assume two validators on one 1 GB host are independent, or
   read low `MemAvailable` as proof of kernel OOM.
4. Rollback is removal, not a switch: unset the two HTTP variables, set `RNODE_DEPLOY_RELAY=0`, and
   leave `RNODE_CROSS_DEPLOY_BATCHING` unset. Nothing about genesis, chain state, protocol messages,
   hash validity or fork choice changes.

## The live verdict is a claim reading (2026-11-22)

The #487/#584 live question is no longer a named reviewer's G6 verdict. It is the release-claim
reading: **RC-1/public** (truthful settlement: `finalizedSuccess` and `settlementConfirmed`, the same
finalized head on every validator, the marker retained through later finalized heads) and
**RC-4/public** (recovery without loss: one real host stop, survivors finalizing past it, the victim
rejoining the same finalized head, no own-key/self-replay halt). `tools/release-check.py` derives the
reading from the run's own trace and `--assert-ready` is the gate. A previous test's pins, a previous
window's samples or a reviewer's attestation cannot satisfy a `not-observed` arm; the run must be on
the current candidate. The campaign method — the input-only manifest, the fleet driver and the
single-validator stop it performs — is
[the public fleet campaign](public-fleet.md).
