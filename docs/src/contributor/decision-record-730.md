# Decision record: the Mainnet decision handoff (#730)

**Status: FILED — awaiting release-owner and independent-reviewer sign-off. No launch
authorization, no status change and no waiver is recorded here.** The candidate was measured on
2026-12-05; it did not qualify (nine of twelve local arms passed, three failed), so the launch
remains on hold. This record answers
[rhovision-org/rholo#730](https://github.com/rhovision-org/rholo/issues/730), the operational
handoff from the architecture tracker (#688 D7) to the release gate. A decision is closed the way
[the #688 record](decision-record-688.md) defines it: **landed** (code, tests, register rows and
evidence) or **deferred** (a named owner, a date and a gate condition) — a deferral is a dated
obligation, not a roadmap line.

## Why this record exists

#730 asks for a release decision owner and technical review path, starting with G428-M5, and for a
dated decision on an explicitly pinned candidate. At the time of writing the checked-in releases
read 13 of 27 required arms `safe` and 14 `not-observed`; seven external obligations are open and
only G428-M5 has a dated disposition. The launch remains on hold. This record fixes the path and
the evidence sequence and records the first candidate execution, which did not qualify.

## Roles and review path (proposed — needs confirmation)

| role | proposed owner | basis |
|---|---|---|
| Release decision owner | Jim / release coordination | #428 M1–M6 and #487 name Jim for release coordination; `docs/src/spec/gate-terms.md` requires the selected candidate to be chosen by the release owner |
| Independent technical reviewer | Patrick / independent technical review | G428-M6 owner; `gate-terms.md` requires an independent verdict that is not the release owner, operator, or an author/committer of the selected source/evidence |
| Operator and evidence owner | Aria / evidence work | campaign execution and evidence packs in the `release-campaigns.json` owners |

Independence attestation (relationship, affiliation, prior authorship, conflicts) is left for the
sign-off block at the end. A name alone is not independence.

## Measured state before the freeze (2026-12-05, `origin/dev` @ `36d0a9e357`)

Commands and outputs (captured in `target/rc730/` during this review):

- `python3 tools/release-check.py list` → `RELEASE_CLAIMS_NOT_READY`, exit 3: 27 required arms,
  **13 `safe`, 14 `not-observed`**.
- The 13 safe arms pin two different source/binary pairs: `2315ef37…` / `d15055c5…` for ten, and
  `71c80b17…` / `acba71d7…` for RC-1/bond-leave, RC-2/validator-set and RC-4/returner. No single
  existing pin set satisfies `--assert-ready`.
- `python3 tools/check-launch-gate.py --gate --json` → `NOT_DISPOSITIONED`, exit 3: open C357,
  G428-M5, G428-M6, G520-MIGRATION, S6-PR600-CHECKPOINT-V3, S6-PR600-MERGE-FORK, TA-C3; only G428-M5
  is dispositioned (`deferred`, 2026-11-15), so six rows are missing.
- The 14 unobserved arms are the public/multi-host/off-host/failover/equivocation/RC-7-public
  windows. Their drivers exist except `tools/fleet-run.py upgrade`, which is absent, so RC-7/public
  cannot be scheduled until it lands.

`--assert-ready` additionally requires every external row `met` or `superseded`; a disposition alone
does not turn the launch gate green.

## Candidate freeze and close-out measurement (2026-12-05, `835117ef4a`)

The source work is merged (#731, #732, #733 and #736). The freeze is
`835117ef4a6381e073c3b35e9f91aaa528ee5309`, later than the `36d0a9e357` baseline above because #736
landed source after it. Full provenance, the per-arm table and the strict-gate output are in
`spec/audit/release-candidate-730-20261205.md`.

- Image `rnode:local` id `sha256:dbbc5fade6a1e29ba2a22b419b5f5b67abf6eec9c3ec08a0acb16db2731c24da`,
  revision label equal to the frozen SHA; in-image `/usr/local/bin/rnode` SHA-256
  `0cdb37d96fc4c3ab5505bb6a443d30ef421f5fc8837fcc590c3e1118cd9a3ebe`.
- **Nine of twelve local arms passed at the candidate** and are packed at
  `spec/audit/evidence/rc-*-20261205-835117e/`: RC-1/local and bond-leave, RC-2/local and
  validator-set, RC-3/local, RC-4/local and returner, RC-5/local and transport.
- **Three failed and are diagnostic blockers, not evidence:** RC-2/stall-denominator (the victim
  deploy finalized before/at isolation; the partition predicate does not establish pre-isolation
  non-finality), RC-3/stall-episode (finality stalled but the episode observable did not move inside
  the 51-second window), and RC-6/local (the join passed; `rnode audit` replay from the checkpoint
  failed with no genesis identity, most likely a D-1 genesis-identity regression). The raw runs and
  diagnoses are in `spec/audit/diagnostics/rc-730-candidate-20261205-835117e/`.
- **RC-7/local was not re-measured:** it needs a separately built prior image matching the fleet's
  previous digest, which is not available locally; packing a `not run` record would break the
  authored `closed_by` tracker contract.
- `release-check.py --assert-ready` at the candidate pins exits 3 with 18 blockers: the 14 live arms
  not run plus the four arms still at the old pin (RC-2/stall-denominator, RC-3/stall-episode,
  RC-6/local, RC-7/local). `check-launch-gate.py --gate` still finds seven open external rows and six
  missing dispositions.
- **The candidate is not qualified.** The three failures must be resolved (at minimum the RC-6 audit
  regression) and the arms re-measured at a new frozen source before any qualification.
- The M5 replacement witness passed at the candidate pins and is packed pending owner approval; see
  below. G428-M5 remains `blocked`.

## Candidate selection

- **Frozen source:** `835117ef4a6381e073c3b35e9f91aaa528ee5309`, the dev head after #731, #732,
  #733 and #736. The earlier `36d0a9e357` baseline is superseded because #736 landed source after
  it; later commits may add evidence only, or they move the candidate and force a re-measurement.
- **Artifact:** the `rnode:local` image built from the frozen tree, id `sha256:dbbc5fad…`, revision
  label equal to the frozen SHA; the executed digest is the in-image `/usr/local/bin/rnode`
  SHA-256 `0cdb37d9…`. The public fleet must run those exact bytes.
- **Previous digest:** observed by `tools/release-pin-probe.py` on the fleet before the run. The
  RC-7 arms must record that same old digest and the candidate as the new digest. It is not yet
  observed; the diagnostic value used in the candidate record (`25537e1d…`) is the prior digest
  from the existing RC-7/local record, not a fleet pin.
- **Superseded candidate:** the 14 November `6c3cf75` pin predates the D-1 HTTP admission fix
  (#727), so it is not proposed as the current candidate.
- Every required arm must be re-measured at the frozen source and binary; old records at other pins
  are not carried forward.

## G428-M5 — finalized state integrity and merge accounting

**Finding.** The authenticated 840→841 replay material cannot be recovered. The owner decision of
2026-11-15 ([#428 comment 6892934659](https://github.com/rhovision-org/rholo/issues/428#issuecomment-6892934659))
records UNAVAILABLE: no custodian, no backup, and no node retains blocks 835–845 since the 25 October
genesis restart. The only capture is the read-only API summary in
[#420 comment 6377520882](https://github.com/rhovision-org/rholo/issues/420#issuecomment-6377520882),
which has no attachment and is not a replayable bundle;
`spec/audit/evidence/n420-root-reads/` is a README marked INCOMPLETE with no bytes. M5 therefore
remains a named, continuing blocker — **not a waiver**.

**Proposal.** Replace the unrecoverable historical replay with an explicitly reviewed,
candidate-scoped criterion that tests the original obligation (no finalized accepted effect
disappears without a legitimate transition; merge accounting explains every chain). The full text,
falsifier and non-claims are in
`spec/audit/m5-replacement-criterion-20261205.md`. In outline:

- replay the on-chain Root install terms extracted from blocks 815/820/825/830/835 and the 820
  boundary merge (already committed and SHA-256-pinned), showing the accepted Root value survives the
  merge. The sequential single-block replay is retained as an **ignored falsifier**: the live key
  split did not reproduce without a merge, so a one-block replay is not evidence about its cause;
- merge a four-parent boundary round on the candidate and require every conflict-scope and
  final-scope chain to be classified exactly once, every kept native/datum/kont effect to read back
  from the produced checkpoint, and every rejection to name its deploy id and a structural reason;
- arm negative controls that drop a kept effect or omit a rejected chain and must fail.

**Measured at the candidate.** On 2026-12-05 the witness ran at the frozen pins: the boundary suite
passed 12 of 12, the rcash replay passed 2 with its sequential single-block leg ignored as the
designed falsifier, and `tools/check-m5-replacement.py check` returned PASS (5 conflict-scope
chains: 2 kept, 3 rejected; no final-scope rejection, no unexplained rejection, no unapplied kept
effect; kept effect readable). The evidence is at
`spec/audit/evidence/m5-replacement-20261205-835117e/`, marked **PENDING OWNER APPROVAL**. This
does not change the status below.

**Status.** This is a **proposal, not an approved criterion**. M5 stays `blocked` until the release
owner accepts the replacement and the independent reviewer records its verdict, and the
candidate-pinned evidence passes. M5 is a hand-authored `gate: false` external row; only an
owner-authorized register edit can change its requirement or status, and a past evidence record at
another pin cannot discharge it.

## Open external obligations — proposed dispositions

These are **proposals for the owners**, not committed dispositions. The committed
`spec/audit/launch-gate.dispositions.json` records the actual sign-off date (which must not be in the
future) and is edited only with owner authority. "Target" is a planning date, not a decision.

| gate | current | proposed disposition | target | closing evidence | owner |
|---|---|---|---|---|---|
| G428-M5 | blocked | `deferred` (existing decision) | replacement decision 2026-12-12 | the candidate-pinned witness is packed at `spec/audit/evidence/m5-replacement-20261205-835117e/` and PENDING APPROVAL; the row is amended before any `met` | Jim |
| G428-M6 | external | `deferred` | 2026-12-19 | reproducibility record: source/artifact/binary/genesis/config/stake/host pins, commands, raw outcomes, reviewer conclusion | Patrick |
| TA-C3 | reviewable | owner choice: edit the row status to `superseded` (the census becomes a reviewed informational artifact), or record an `accepted-risk` disposition | 2026-12-12 | the reviewed bounded-adversary census against `docs/src/spec/adversary.md`; the census is never reported PASS/FAIL | Jim |
| C357 | external | `deferred` | 2027-01-09 | lockstep/recovery acceptance from `tools/c357-acceptance.py` at the candidate, plus the category-A verdict | Jim |
| G520-MIGRATION | owes | `deferred` | 2026-12-22 | populated-store copy/restart/rollback/replay at the candidate (`tools/populated-store-migration-drill.py --gate`), including the RC-7 window step | Jim |
| S6-PR600-CHECKPOINT-V3 | reviewable | `deferred` | 2026-12-29 | a v2/v3 cold-join compatibility record at the candidate: no mixed join, v3 input set, absent root is the legitimate v2 statement | Jim |
| S6-PR600-MERGE-FORK | reviewable | `deferred` | 2026-12-29 | a source-pinned replay/lockstep acceptance for the trimmed conflict scope, or a coordinated-new-genesis decision | Jim |

**TA-C3 representation.** The census is not a pass/fail item — it cannot go green by construction
(`INELIGIBLE_IDS` in `tools/build-mainnet-gates.py`). The two mechanisms are different: `superseded`
is an external-row **status** (a register edit), while `accepted-risk` is a **disposition** in
`launch-gate.dispositions.json`. The proposed policy is to edit the row to `superseded` and cite a
dated, reviewed census artifact, because the launch rule treats the census as an artifact, not a
gate. The alternative — an `accepted-risk` disposition — records the decision but cannot close
`--assert-ready`, which still requires every external row `met`/`superseded`.

If a row becomes `met`/`superseded`, any existing disposition for it must be removed; the checker
rejects a disposition for an already-resolved row.

## Evidence sequence

1. **M5 replacement** (PR B): landed in #732; the candidate-pinned witness is measured and packed,
   pending owner approval. M5 remains blocked.
2. **Freeze and build** (PR C): done at `835117ef4a`; the source, image, in-image binary digest and
   build provenance are recorded in `spec/audit/release-candidate-730-20261205.md`.
3. **Twelve executable local arms** at the candidate: nine passed and are packed with pins; three
   failed and are retained as diagnostics; RC-7/local is blocked on the fleet's previous digest.
   The failures mean the candidate is not qualified.
4. **Fourteen live arms** in the declared operator windows — rc-public-fleet A–E, rc-multi-host (N=8
   on eight distinct hosts), rc-offhost, rc-failover, rc-equivocation, rc-fleet-upgrade — each
   following its pre-registered runbook and retaining its record.
5. **Strict gate:** `release-check.py --assert-ready` plus `check-launch-gate.py --assert-ready`
   with the three pins. The report lists the remaining blockers.
6. **Owner decision:** only after every arm closes and every external row is resolved under the
   approved rules does the release owner record a dated go/no-go. This record is not that decision.

## Non-claims

- This record adds no release authorization and no GO/NO-GO decision.
- **The candidate measurement is not a qualification:** three of twelve local arms failed and
  fourteen live arms are unobserved. Nine passing local arms do not make the candidate ready.
- It changes no register status, commits no disposition, and waives nothing. The derived
  `spec/audit/release-campaigns.json` / `.md` tracker was regenerated from the new evidence records;
  that is a derived reading, not an authored status edit.
- It does not confirm the proposed roles or independence until the sign-off block is completed.
- It does not reproduce the historical 840→841 bundle and does not name any incident deploy fate.
- The M5 witness evidence is marked PENDING OWNER APPROVAL; it is not an approval of the criterion
  and does not close G428-M5.
- Green CI, a local drill, a component test or a valid checksum is not release readiness.

## Sign-off

- Release decision owner (Jim): ____________________  date: __________
- Independent technical reviewer (Patrick): ____________________  date: __________
- Operator acknowledgement (Aria): ____________________  date: __________
