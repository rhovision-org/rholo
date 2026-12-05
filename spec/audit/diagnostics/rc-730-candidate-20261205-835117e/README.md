# #730 candidate diagnostics — 2026-12-05, `835117ef4a`

**Status: DIAGNOSTIC — NOT GATE EVIDENCE.** These are the three local arms that did not pass at the
frozen candidate source `835117ef4a6381e073c3b35e9f91aaa528ee5309` (image
`sha256:dbbc5fade6a1e29ba2a22b419b5f5b67abf6eec9c3ec08a0acb16db2731c24da`, in-image binary
`0cdb37d96fc4c3ab5505bb6a443d30ef421f5fc8837fcc590c3e1118cd9a3ebe`). They are deliberately **not**
under `spec/audit/evidence/`: a newer non-`safe` record there would break the authored
`closed_by` contract that `tools/check-release-campaigns.py` enforces, and would require an
owner-authorized register edit. The nine arms that did pass are packed as evidence records under
`spec/audit/evidence/rc-*-20261205-835117e/`.

The raw runs were made on a shared host while other builds ran; the same candidate was measured
sequentially, one devnet at a time.

## RC-2/stall-denominator — FAIL

Recorded reason: `RuntimeError: the denominator harness did not complete: a partitioned node
claimed settlement`.

- The victim deploy was included in block 34; when `tests/admission-finality-stall.py` disconnected
  validator 3 and sampled `/api/v1/deploy-settlement` for four seconds, every sample read
  `finalized: true`, `settlementConfirmed: true`, `stage: finalizedSuccess`.
- All four health rows at the failure snapshot reported `finalizedHeight: 34`; the majority had
  finalized the same block. The victim's `lastFinalityAgeMs` places its last finality update before
  the sampling window.
- Diagnosis: the harness waits for the deploy to be **processed** (included), then disconnects, but
  does not establish that the deploy was still **unfinalized** at the cut.
  `tests/admission_finality_stall_controls.py::partition_stale_verdict` rejects any settled sample.
  With fast finality the block can finalize before/at the disconnect, so the arm fails for a
  legitimate pre-isolation settlement. This is a harness race, not evidence of an unsafe settlement;
  it is still not a valid candidate measurement.
- Files: `claim.json`, `result.json`, `failure.json`, `observations.jsonl`.

## RC-3/stall-episode — FAIL

Recorded reason: `no live validator entered a stall episode during the episode window (neither
finalityStalled nor finalityStallEpisodes moved)`.

- The stall itself occurred: the series records `finalized: 11` frozen while `height` advanced to
  20, `progress_advanced: true`, `settlement_claimed: false`, `window_s: 51`.
- During the window the live validators read `episodes: 2, stalled: false`; the episodes moved to 3
  only in the restore snapshot (validators restarted). The same harness at the older pin
  `5b9685e`/`2315ef3` read `episodes: 3, stalled: true` inside the window.
- Diagnosis: unresolved. `ShardHealth::note_finality_stall` counts an episode only after a run of
  `2 * partition` consecutive refusals, and `AlreadyPublished` resets the run; the 51-second window
  did not reach that state before it closed. Whether this is the candidate's cadence or the harness
  window is not established. Not evidence of safety or unsafety.
- Files: `claim.json`, `result.json`, `observations.jsonl`.

## RC-6/local — FAIL

Recorded reasons: `rnode audit exited 2`; `rnode audit verdict is 'DISAGREE'`; `the audit's derived
root differs from the claim`; `evidence-insufficient: the failure carries no decision trace`.

- The join passed: the joiner's checkpoint digest matched (`475b757d…`), 101 blocks, join result
  `pass`.
- The audit then replayed from that checkpoint in a fresh data dir inside the joiner and failed:
  `recovery replay failed for 2a991873…: Internal("the shard has no genesis identity, so a deploy
  signature cannot be verified")`; `derivedRoot` is null, verdict `DISAGREE`.
- Diagnosis: the audit's fresh data dir starts from the checkpoint, so it has no stored block 0.
  `RuntimeManager::chain_domain()` is unset and validation refuses. The D-1 genesis-identity binding
  (`538b5b7194`, `367a6fcc95`) and the A10 recovery fix (`1935a98ac8`, which recovers the domain from
  stored block 0) do not cover the checkpoint-anchored audit path. The last passing record
  (`spec/audit/evidence/rc6-local-20261123-2d0edab`) predates those commits and read `AGREE` with a
  derived root. This is the most likely candidate regression of the three and needs a code fix
  (recover the genesis identity from the checkpoint's genesis reference, or persist it with the
  checkpoint) before RC-6/local can pass at this or a later candidate.
- Files: `claim.json`, `audit.log`, `audit.json`, `join.log`.

## Reproduce

From the frozen candidate worktree (clean tree, `rnode:local` revision label equal to the frozen
SHA):

```
python3 tools/release-check.py run --claim RC-2 --arm stall-denominator --out target/rc730/run/RC-2/stall-denominator
python3 tools/release-check.py run --claim RC-3 --arm stall-episode --out target/rc730/run/RC-3/stall-episode
python3 tools/release-check.py run --claim RC-6 --arm local --out target/rc730/run/RC-6/local
```

## What this does not establish

Not gate evidence; not a pass or a fail of the release gate; not a claim that the candidate is
unsafe. It records what the three arms did at the frozen candidate, with the diagnoses above, so
the failures are retained rather than only quoted. No register status was changed and no disposition
was recorded.
