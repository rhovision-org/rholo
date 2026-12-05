# Release candidate record — #730, frozen 2026-12-05 at `835117ef4a`

**Status: PROPOSED CANDIDATE — release-owner confirmation pending. Not an approval, not a
qualification, not a go/no-go, and not a waiver.** This record pins the source and the executed
artifact, lists what was measured at that pin, and states the blockers. The launch gate remains
closed; #730 remains open for the owner decisions.

## Frozen candidate

| field | value |
|---|---|
| source SHA | `835117ef4a6381e073c3b35e9f91aaa528ee5309` (`origin/dev`, after #731, #732, #733 and #736) |
| worktree / branch | `/home/patrick/RNodeRust-rc730-cand`, `release/730-candidate-835117ef` |
| build command | `tools/devnet.sh build` (`docker/rnode/Dockerfile`, `GIT_HEAD_COMMIT` = the frozen SHA) |
| image | `rnode:local`, id `sha256:dbbc5fade6a1e29ba2a22b419b5f5b67abf6eec9c3ec08a0acb16db2731c24da` |
| image revision label | `835117ef4a6381e073c3b35e9f91aaa528ee5309` (checked equal to `HEAD`) |
| in-image `/usr/local/bin/rnode` SHA-256 | `0cdb37d96fc4c3ab5505bb6a443d30ef421f5fc8837fcc590c3e1118cd9a3ebe` |
| `/version` | `rnode 0.1.0 (835117ef4a6381e073c3b35e9f91aaa528ee5309)` |
| retained artifact | `target/rc730/rnode-835117e` (digest re-checked; gitignored) |

The worktree was clean and `HEAD` was the frozen SHA when the image was built and throughout the
arm runs; every claim record carries `source_sha` = the frozen SHA, `binary_sha256` = the in-image
digest above, and `source_dirty: false`. Evidence was committed only after all measurements. The
freeze supersedes `36d0a9e357` and the 14 November `6c3cf75` pin (which predates the D-1 HTTP
admission fix, #727).

The **previous binary digest for the strict gate is not yet observed on the fleet.** The diagnostic
value used below, `25537e1d30e238becdb86bdc3619d58925f8875d2cec91baabdf5146f735cef1`, is the prior
digest recorded by the existing RC-7/local record; it is not a fleet pin and does not make RC-7
pass.

## Local arms at the candidate

Twelve local arms were run sequentially, one devnet at a time. Nine passed; three failed. RC-7/local
was not re-measured: it needs a separately built prior image whose binary digest is the fleet's
previous digest, which is not available locally, and packing a `not run` record would break the
authored `closed_by` tracker contract.

| claim/arm | result | record |
|---|---|---|
| RC-1/local | PASS | `spec/audit/evidence/rc-1-local-20261205-835117e/` |
| RC-1/bond-leave | PASS | `spec/audit/evidence/rc-1-bond-leave-20261205-835117e/` |
| RC-2/local | PASS | `spec/audit/evidence/rc-2-local-20261205-835117e/` |
| RC-2/validator-set | PASS | `spec/audit/evidence/rc-2-validator-set-20261205-835117e/` |
| RC-3/local | PASS | `spec/audit/evidence/rc-3-local-20261205-835117e/` |
| RC-4/local | PASS | `spec/audit/evidence/rc-4-local-20261205-835117e/` |
| RC-4/returner | PASS | `spec/audit/evidence/rc-4-returner-20261205-835117e/` |
| RC-5/local | PASS | `spec/audit/evidence/rc-5-local-20261205-835117e/` |
| RC-5/transport | PASS | `spec/audit/evidence/rc-5-transport-20261205-835117e/` |
| RC-2/stall-denominator | FAIL | `spec/audit/diagnostics/rc-730-candidate-20261205-835117e/rc2-stall-denominator/` |
| RC-3/stall-episode | FAIL | `spec/audit/diagnostics/rc-730-candidate-20261205-835117e/rc3-stall-episode/` |
| RC-6/local | FAIL | `spec/audit/diagnostics/rc-730-candidate-20261205-835117e/rc6-local/` |
| RC-7/local | not measured | existing record at `2315ef37`/`d15055c5` |

The three failures are recorded with their diagnoses in
`spec/audit/diagnostics/rc-730-candidate-20261205-835117e/README.md`. In summary:

- **RC-2/stall-denominator** — the victim deploy finalized before/at the isolation point; the
  partition-stale predicate rejects a settled sample without establishing pre-isolation
  non-finality. Harness race; no unsafe settlement shown.
- **RC-3/stall-episode** — finality did stall (finalized 11 while height advanced to 20), but the
  `finalityStallEpisodes`/`finalityStalled` observable did not move in the 51-second window; it
  moved only after the restore. Cause unresolved; not evidence of safety or unsafety.
- **RC-6/local** — the join passed, but `rnode audit` replay from the checkpoint failed because the
  runtime had no genesis identity (`chain_domain` unset in the fresh audit data dir, which has no
  stored block 0). Most likely a candidate regression from the D-1 genesis-identity binding
  (`538b5b7194`, `367a6fcc95`) interacting with the A10 recovery fix (`1935a98ac8`); the last
  passing record predates those commits.

Because three arms did not pass, **the candidate is not qualifiable as measured.** The failures are
candidate blockers, not a qualification.

## M5 replacement witness (pending owner approval)

- Evidence: `spec/audit/evidence/m5-replacement-20261205-835117e/`.
- `cargo test -p rchain-casper --test n420_boundary_merge`: 12 passed.
- `cargo test -p rchain-casper --test n420_rcash_replay`: 2 passed, the sequential single-block leg
  ignored as the designed falsifier.
- `tools/check-m5-replacement.py check` at the candidate pins: PASS, no problems; ledger 5
  conflict-scope chains (2 kept, 3 rejected), 0 final-scope rejections, 0 rejections without a
  conflict, 0 unapplied kept effects, kept effect readable.
- `G428-M5` remains `blocked`; the criterion remains PROPOSED; the record is marked PENDING OWNER
  APPROVAL. No disposition was changed or removed.

## Strict gate at the candidate pins

Commands (exit 3 each):

```
python3 tools/release-check.py --assert-ready --source-sha 835117ef4a6381e073c3b35e9f91aaa528ee5309 \
  --binary-sha256 0cdb37d96fc4c3ab5505bb6a443d30ef421f5fc8837fcc590c3e1118cd9a3ebe \
  --previous-binary-sha256 25537e1d30e238becdb86bdc3619d58925f8875d2cec91baabdf5146f735cef1
python3 tools/check-launch-gate.py --gate --json
python3 tools/check-launch-gate.py --assert-ready --source-sha 835117ef4a6381e073c3b35e9f91aaa528ee5309 \
  --binary-sha256 0cdb37d96fc4c3ab5505bb6a443d30ef421f5fc8837fcc590c3e1118cd9a3ebe \
  --previous-binary-sha256 25537e1d30e238becdb86bdc3619d58925f8875d2cec91baabdf5146f735cef1
```

- Claims: `RELEASE_CLAIMS_NOT_READY` — 18 blockers: the 14 live/public/multi-host/off-host/
  failover/equivocation/RC-7-public arms `not run`, plus the four arms whose newest record is still
  at the old pin (RC-2/stall-denominator, RC-3/stall-episode, RC-6/local, RC-7/local).
- External rows: 7 open (C357, G428-M5, G428-M6, G520-MIGRATION, S6-PR600-CHECKPOINT-V3,
  S6-PR600-MERGE-FORK, TA-C3); 6 have no disposition (all but G428-M5).
- `check-launch-gate.py --assert-ready`: `LAUNCH_GATE_NOT_READY`, `claims_ready: false`, the seven
  external rows as blockers.

## Measurement conditions

The host was shared with other builds and test runs during the measurement (load average ~7.5 on
24 CPUs); arms were run sequentially and each devnet was torn down before the next. The leftover
`devnet-bootstrap` container (revision `5b9685eca3`, 2 December) was stopped before the runs; its
named volume was kept. The two stall-arm failures are timing-observable and may be sensitive to this
contention; that is recorded as a caveat, not used to explain the failures away.

## What this record does not establish

- Not a release authorization, a qualification, or a go/no-go; three local arms failed and fourteen
  live arms are unobserved.
- Not an approval of the M5 replacement criterion and not a closure of G428-M5.
- Not an observation of the fleet's previous binary digest, topology, genesis or window.
- The nine passing arms are local-devnet measurements, not their public counterparts.
- No register status was edited, no disposition was committed, and nothing was waived.
