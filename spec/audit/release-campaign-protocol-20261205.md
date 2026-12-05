# Release-campaign protocol — 2026-12-05

**Proposed protocol. It changes no register status, closes no gate and authorises no release.** It
makes the release-claim campaign a measurement system: an arm either establishes its claim or
records why it could not, and a green run is not accepted as stability. The vocabulary is
[`gate-terms.md`](../../docs/src/spec/gate-terms.md); the evidence rule is
[`gate-measurement.md`](../../docs/src/spec/gate-measurement.md). The motivating findings are in
[`release-campaign-red-team-20261205.md`](release-campaign-red-team-20261205.md).

## 1. Outcomes at the harness boundary

Five outcomes, recorded in every claim record. Only `PASS` closes an arm.

| outcome | meaning | record verdict | tracker reading |
|---|---|---|---|
| `PASS` | the witness ran and the claim's condition holds | `pass` | `safe` |
| `FAIL` | the witness ran and contradicts the claim, with a trace or a named untraced predicate | `fail` | `unsafe-point` / `model-incomplete` |
| `PRECONDITION` | a required input or prior state was absent before the witness started | `not run` + `failure_class: precondition` | `precondition` |
| `ENVIRONMENT` | the host or Docker prevented the witness: port bind, daemon unreachable, load ceiling, teardown residue, transient transport with no product assertion | `not run` + `failure_class: environment` + `environment_evidence` | `precondition` |
| `HARNESS_ERROR` | the harness failed, produced no usable witness, or cannot tell product from environment | `not run` + `failure_class: harness` | `evidence-insufficient` |

Rules:

- **`ENVIRONMENT` requires a closed witness**: one of `Bind for`, `address already in use`, Docker
  daemon unreachable, the load ceiling, a port-registry conflict, container/network/volume residue,
  or a transient HTTP/transport error with no product assertion. Without one, the outcome is
  `HARNESS_ERROR`.
- **A `FAIL` without a decision trace is not allowed.** The classifier either attaches the trace or
  records `HARNESS_ERROR`.
- `ProcessedWithSuccess` is not settlement; `settlementConfirmed` is true only at `finalizedSuccess`.
  A `PASS` that depends on either must also read a finalized block.
- `ENVIRONMENT` and `HARNESS_ERROR` are PRECONDITION at the gate: they never become `safe` and never
  mean PASS. They are kept distinct so triage can tell an operator problem from a harness defect.
- The tracker must not infer `safe` from `record["verdict"] == "pass"` alone; it reads `outcome` and
  verifies the record.

## 2. Arm contract

Every arm declares, in `spec/audit/release-claims.json` or its runbook:

1. **Claim and observable** — the field/count/verdict the witness reads.
2. **Failing condition** — the contradiction, not the intention.
3. **Preconditions** — image pins, clean tree, genesis/bonds/stakes, epoch/quarantine, keys by
   role, autopropose/propose-on-deploy, devnet readiness, unique ports, load gate. Missing setup
   keys are `PRECONDITION`, never a pass.
4. **Construction** — the deterministic sequence that creates the state (partition-first victim,
   isolated-victim deploy, marker before window).
5. **Window derivation** — see §3.
6. **Attempts** — see §4.
7. **Witness keys** — the fields `check()` requires. A missing witness key returns `PRECONDITION`
   or `HARNESS_ERROR`, never `PASS`.
8. **Non-claims** — what the record does not establish.

## 3. Window derivation

No claim runner may pass a bare numeric window. Every wait calls a shared `derive_window()` and
records:

```json
{
  "name": "restart",
  "source": "measured",
  "measured_interval_s": 2.4,
  "gap": 12,
  "multiplier": 2,
  "floor_s": 270,
  "ceiling_s": 900,
  "margin_s": 60,
  "derived_s": 330,
  "clamped": false,
  "inputs": {"requested_blocks_timeout_s": 240, "casper_loop_s": 30},
  "rationale": "node block-request maintenance plus two finality intervals"
}
```

`I` is the median seconds per finalized height on the healthy validator set; the victim's rate is
never used. `G` is the height gap the victim must close, `E` the epoch length, `P` the gate's
partition, `R` the round-gate proposer escape (15 s), `M = max(30, ceil(0.2 * derived))`.

| window | derivation | floor / ceiling |
|---|---|---|
| healing | `clamp(270, 2*G*I, 600)` (existing) | 270 / 600 |
| partition base poll | `clamp(60, 2*I + M, 300)` | 60 / 300 |
| marker visibility / catch-up | `clamp(120, 3*E*I + M, 900)` | 120 / 900 |
| bond certificate | `clamp(300, 2*E*I + M, 900)` | 300 / 900 |
| bond activation | `clamp(240, 2*E*I + M, 900)` | 240 / 900 |
| payout | `clamp(300, (Q + 2)*E*I + M, 1200)`, `Q` quarantine epochs | 300 / 1200 |
| returner wait | the healing formula plus one epoch | 270 / 900 |
| stall episode | `clamp(120, 2*P*R + 2*I + M, 600)` | 120 / 600 |
| restart | `clamp(270, requested_blocks_timeout + casper_loop + 2*G*I + M, 900)` | 270 / 900 |

The inputs are recorded even when the floor wins; `clamped` names which bound won. A record without
its window block is incomplete and cannot be `safe`.

## 4. Attempts and stability

Pre-register before the first run:

- `ATTEMPTS = 3` for every local arm. A shared campaign is one attempt for each of its arms; run
  three campaigns.
- `campaign_id = <freeze-sha7>-<YYYYMMDD>-<seq>`.
- Every attempt is a separate record at
  `target/campaign/<campaign_id>/<claim>/<arm>/attempt-N/claim.json`, and every attempt is
  committed. No attempt is deleted or overwritten.
- Fields: `campaign_id`, `attempt`, `attempts_planned`, `attempts_safe`, `attempts_failed`,
  `attempts_environment`, `attempts_harness_error`, `flakiness_rate`.
- **`PASS` only if all planned attempts are `PASS`.** A single `FAIL`, `ENVIRONMENT` or
  `HARNESS_ERROR` quarantines the arm for that campaign. The release flakiness rate is zero.
- An `ENVIRONMENT` outcome aborts the campaign. It is recorded, never counted as a pass and never
  silently retried; the campaign restarts at attempt 1 after the environment is fixed. The same
  applies to `HARNESS_ERROR`.
- A clean re-run does not erase a prior non-PASS; quarantine is cleared by a new campaign at the
  same freeze with a recorded root cause and a fix or a pre-registered explanation.
- The tracker selects the newest `campaign_id`, then all its attempts. An older passing record never
  supersedes a newer failed attempt in the same campaign. A new campaign at a different freeze is a
  new measurement, not a supersession; the old record stays as history.
- `--assert-ready` requires the candidate pins, `attempts_planned >= 3`,
  `attempts_safe == attempts_planned`, and zero environment/harness errors.

`N=3` does not prove the absence of flakes; it is the pre-registered bar. A higher `N` is a new
campaign, not an edit.

## 5. Shared campaigns

One run produces per-arm records. The campaign result carries `campaign_id`, `outcome`,
`failed_phase`, `phases`, `windows` and per-arm observation slices. The campaign's top-level `ok`
is not an arm's verdict.

Phase-scoped propagation:

| phase reaches | RC-1/bond-leave | RC-2/validator-set | RC-4/returner |
|---|---|---|---|
| certificate / join / bond | `PRECONDITION` if absent; `FAIL` only if the chain advanced and the bond did not appear | `PRECONDITION` | `PRECONDITION` |
| activation | `FAIL` if no activation after the derived window with the chain advancing; `PRECONDITION` if the chain did not advance | `PRECONDITION` | `PRECONDITION` |
| marker / leave / payout | `FAIL` on its predicate | `PRECONDITION` until the post-leave boundary; `PASS` when both boundaries are read and agree | `PRECONDITION` |
| returner | `PASS` if its phases completed | `PASS` if its phases completed | `FAIL` if it did not rejoin or needed surgery |

| phase reaches | RC-2/stall-denominator | RC-3/stall-episode |
|---|---|---|
| denominate | `FAIL` on its predicate | `PRECONDITION` |
| episode | `PASS` if denominate completed | `FAIL` if no episode or the counter did not move |
| restore | `PASS` on its predicates | `PASS` on its predicates |

An arm whose subject phase completed before a later failure may still pass that run. A campaign
result is immutable; a consumer may not combine observations from two results.

## 6. Environment gate

Before a campaign:

1. **Load ceiling** — refuse if `load1 > max(4, 0.5 * nproc)`. Record `nproc`, `load1/5/15`,
   `MemAvailable` and disk free.
2. **Single-campaign lock** — `target/release-campaign.lock` with `flock -n`; contents `pid`,
   `started_at`, `campaign_id`, `candidate_sha`. A stale pid is recorded and cleared by the
   operator, never stolen.
3. **Port registry** — `spec/audit/release-arm-ports.json`; every arm has a unique 4-node block
   with at least 4000 spacing. Illustrative allocation:

   | arm / campaign | HTTP / admin / gRPC base |
   |---|---|
   | RC-1/local | 11403 / 11405 / 11402 |
   | RC-2/local | 15403 / 15405 / 15402 |
   | RC-3/local | 19403 / 19405 / 19402 |
   | RC-4/local | 23403 / 23405 / 23402 |
   | RC-7/local | 27403 / 27405 / 27402 |
   | bond-leave | 31403 / 31405 / 31402 |
   | stall | 35403 / 35405 / 35402 |
   | RC-6/local | 39403 / 39405 / 39402 |
   | RC-5/local | 56403 / 56405 / 56402 |
   | RC-5/transport | 57403 / 58403 / 59403 / 60403 (one node each) |

   Preflight checks `ss -ltn` and Docker published ports against the registry. The invariant is
   non-overlap and one registry, not these particular numbers.
4. **Name isolation** — a unique `DEVNET_PREFIX` and `DEVNET_NETWORK` per arm or campaign.
5. **Up-state isolation** — `DEVNET_UP_STATE` per arm; the default `target/devnet-up-state` is
   removed before the campaign.
6. **Image isolation** — build with a unique tag (`rnode:candidate-<sha7>`); `RNODE_IMAGE` names
   it; preflight records image ID, label, in-image binary digest and `/version` commit.
7. **Teardown** — after each arm, `down -v`; assert no container, network, volume or listener with
   the prefix; record `teardown_ok`. `--keep` and `RELEASE_ALLOW_DIRTY` are refused in campaign
   mode (a debug keep is a rehearsal and is excluded from evidence).
8. **Residue refusal** — refuse if any `bondleave-*`, `acceptance-*`, `stall-*` or `restartload-*`
   container exists from another campaign.

## 7. Candidate and merge discipline

- The freeze SHA must be an ancestor of `origin/dev`:
  `git merge-base --is-ancestor <freeze> origin/dev`.
- Every Rust, harness, Dockerfile, `build.rs` or `Cargo.lock` change must be merged or explicitly
  stacked before the freeze. A local-only commit is not a freeze; a stacked freeze records
  `stack: [<commits>]` and the non-claim that it is not a clean dev tip.
- The RC-6 audit fix must be in the freeze (`01cc83a8ab` or later).
- Build from a clean tree at the freeze SHA. Record `source_sha`, `version_commit`, image ID,
  image revision label, in-image binary digest, `code_digest` (a deterministic digest of Rust,
  manifest, lockfile and `build.rs` inputs), Dockerfile digest, base image digests, apt package
  versions and the build command.
- Rebuild rules: a Rust, `Cargo.lock`, Dockerfile or `build.rs` change invalidates the image; a
  claim-test or campaign-tool change invalidates the affected arm's prior records. Re-run, do not
  reuse.
- RC-7's old image must be built from the prior release source and digest with a manifest; an
  arbitrary older tag is not a release predecessor.
- No commits during measurement. Evidence commits follow the measurement and are children of the
  freeze; they do not change the recorded source.

## 8. Predicate hygiene

- Every arm defines `WITNESS_KEYS`; deleting any key must produce `not run` or `fail`, never
  `pass`. A deletion mutation is required for each key.
- Type-check heights (non-negative integers), hashes (64 lowercase hex), block numbers and
  validator sets; `settlementConfirmed` and stage must agree row by row.
- Fixtures and rehearsals are excluded from `claim_records()`; `rehearsal: true` is a diagnostic,
  never evidence.
- `claim_records()` verifies `manifest.json`, `SHA256SUMS.json`, the `claim.json` digest, and that
  the manifest's pins equal the record's provenance. An invalid newest record blocks the arm; the
  tracker does not fall back to an older safe record.
- Selection is by `campaign_id`, then attempts (§4). A `supersedes` field names the old record
  digest and reason; a correction is a new record, not an edit.
- Negative controls are part of the witness: a predicate with no recorded mutant is `unproven`.

## 9. Provenance and reproducibility

- Keep the embedded `GIT_HEAD_COMMIT`; it binds a binary to its source. Stop treating
  `source_sha` and `binary_sha256` as independent evidence: record both plus `version_commit` and
  `code_digest`.
- RC-7 requires `old_source_sha`, `new_source_sha`, old/new binary digests and `code_digest`, and
  the prior release's published digest. A provenance-only difference is `model-incomplete`, not
  compatibility evidence.
- **Double build**: build twice from the freeze SHA and compare `binary_sha256`; record both. If
  they differ, record `build_reproducible: false` and do not use the digest as the sole identity.
- Apt pinning and a dated snapshot are P1; until then record `dpkg-query -W` in provenance.
- `Devnet.provenance()` records the image ID as `docker image inspect -f '{{.Id}}'` and the
  container ID separately.

## 10. Reporting and non-claims

A campaign report names: candidate pins, `campaign_id`, attempts and outcomes per arm, windows with
their derivation inputs, environment readings, teardown results, flakiness rate, superseded records,
and non-claims. It is not a release authorisation, a qualification or a go/no-go.

Non-claims:

- A local devnet is not a public testnet; no public, live or operator arm is inferred.
- `N=3` does not prove the absence of races; it is the pre-registered stability bar.
- Derived windows are measurements, not proofs of liveness.
- `code_digest` is a provenance coordinate, not a semantic equivalence proof.
- `ENVIRONMENT` is an external witness, not a way to relabel a product failure.
