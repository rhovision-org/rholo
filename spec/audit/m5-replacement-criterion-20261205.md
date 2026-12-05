# M5 replacement criterion — candidate-scoped state integrity and merge accounting

**Status: PROPOSED — not approved. G428-M5 remains `blocked`.** This document proposes a reviewed
replacement for the unrecoverable half of M5. It changes no register status, closes no gate, and is
not a waiver. Only the release owner (Jim / release coordination) and the independent reviewer may
approve it, and only a later owner-authorized register edit may amend the M5 row.

## Why a replacement is needed

The historical M5 criterion is:

> Recompute the #420 four-parent 840→841 merge from source-pinned event logs; record
> `final_scope_rejected_chains`, `rejections_without_a_conflict`, `unapplied_kept_writes`, and each
> accepted/rejected deploy effect. Add isolated sequential and parallel hot-cell regression.

The inputs are gone. The owner decision of 2026-11-15
([#428 comment 6892934659](https://github.com/rhovision-org/rholo/issues/428#issuecomment-6892934659))
records the bundle UNAVAILABLE: no custodian, no backup, and no node retains blocks 835–845 since the
25 October genesis restart. The only capture is the read-only API summary in
[#420 comment 6377520882](https://github.com/rhovision-org/rholo/issues/420#issuecomment-6377520882),
which has no attachment; `spec/audit/evidence/n420-root-reads/` is INCOMPLETE and contains no bytes.
A gate cannot require data nobody has, and a fabricated fixture over non-incident data would be a
false pass.

The obligation M5 exists for survives the lost inputs: **no finalized accepted effect may disappear
without a legitimate transition, and the merge accounting must explain every chain.** The replacement
tests that obligation on the selected candidate with inputs that can be re-created and pinned.

## The criterion (proposed)

**Claim.** On the selected candidate build, a four-parent boundary merge preserves every accepted
effect and accounts for every rejected chain, and the live Root install's accepted value survives
the 820 boundary merge — not an unexplained merge loss.

**Pass condition.**

1. The Root install terms extracted from on-chain blocks 815/820/825/830/835 re-hash to their
   recorded SHA-256, and the recorded 820 boundary-merge replay preserves the accepted
   `admin-guard` Root value and still produces state for the kernel on the merged pre-state
   (`casper/tests/n420_rcash_replay.rs`). The sequential single-block replay is retained as an
   **ignored falsifier**: the live key split did not reproduce without a merge, so a one-block
   replay is not evidence about the split's cause.
2. A four-parent boundary round (one deploy-carrying block and three empty `CloseBlock` siblings,
   all on one pre-state, merged by the production entry point) classifies every conflict-scope
   chain exactly once: `kept + rejected == conflict_chains`, with a per-chain verdict for every
   chain.
3. Every rejected chain names its deploy ids and a structural reason — fork, conflict with a kept
   chain, dependency on a rejected chain, or a final-scope decision. No rejection is unexplained.
4. `rejections_without_a_conflict`, `unapplied_kept_writes`, `unapplied_kept_datums` and
   `unapplied_kept_konts` are empty; `final_scope_rejected_chains` and
   `final_scope_rejected_deploys` agree where the rejection map names a deploy.
5. Every kept native slot, datum and continuation effect is read back from the **produced
   checkpoint**, not only counted in the report.
6. The isolated sequential and parallel hot-cell regressions pass on the same candidate binary.

**Fail condition.** Any accepted effect disappears without a legitimate transition; any chain is
unclassified or classified twice; any rejection has no structural reason; any report field is
contradicted by the produced state; or a negative control unexpectedly passes.

**Observable.** `MergeReport::per_chain_fates` (M5-03: host block, deploy ids, verdict, reason)
plus the report's I1/I2 fields and a state readback from `MergeOutcome::state`.

**Negative controls.**

- Drop one chain from the ledger: the totality check must fail (the checker's `self-test` mutation).
- Duplicate a chain: the "exactly once" check must fail.
- Give a kept chain a rejection reason, or a rejected chain the `unexplained` reason: fail.
- Put one id back into `rejections_without_a_conflict`: fail.
- Change a counter so it no longer matches the ledger: fail.
- Supplying a candidate pin that differs from the witness's pin: fail.
- A block with `rejectedDeploys: []` is not evidence of an empty final-scope rejection set; the
  final scope is derived from the caller's rejection map and the ledger must name every decision.

**Scope.** Current-build, in-process, Docker-free. The contract replay uses committed on-chain
terms; the merge fixture is built from the runtime's own `compute_state` and the production merge
entry point. It is not a live run and not a candidate-binary installation.

**Non-claims.** It does not replay the historical 840→841 merge and does not claim to; it does not
name the incident's cause or any deploy fate; it does not close M5 until the owner approves it and a
candidate-pinned evidence record passes; it is not a consensus or wire-format change.

## Witness

- `casper/tests/n420_boundary_merge.rs::per_chain_fates_are_total_and_single_counted` — the boundary
  round, the totality and reason checks, and the produced-state readback. With `M5_WITNESS_OUT` set
  it writes the ledger JSON; `M5_SOURCE_SHA` / `M5_BINARY_SHA256` are copied into it.
- `casper/tests/n420_rcash_replay.rs` — the on-chain term fixtures and the boundary merge replay
  (the contract half).
- `casper/tests/n420_boundary_merge.rs::accepted_effects_preserved_across_a_sequential_hot_cell_merge`
  and `…across_parallel_register_rmws_merge` — the isolated sequential and parallel hot-cell
  regressions.
- `tools/check-m5-replacement.py` — the pure `check(witness)` predicate, with `self-test` running the
  control and the mutations above. Exit 0 PASS, 1 FAIL, 3 PRECONDITION (no witness or no pins).

## Evidence record (after approval)

Pack the run as `spec/audit/evidence/m5-replacement-<date>-<sha7>/` with `gate_id: G428-M5`,
`execution_proven: false`, the candidate source and binary pins, the raw test logs, the ledger JSON
and the non-claims. The record's verdict is PASS only when the checker returns PASS **with** the
candidate pins; a record without pins is not evidence.

**Measured at the candidate (2026-12-05, before approval).** The witness was run at source
`835117ef4a…` and in-image binary `0cdb37d9…`: the boundary suite passed 12/12, the rcash replay
passed 2 with its ignored falsifier, and the checker returned PASS. The packed record is
`spec/audit/evidence/m5-replacement-20261205-835117e/`, marked **PENDING OWNER APPROVAL**. It is
retained so that approval does not require another measurement; it is not an approval and does not
change the `blocked` status.

## Approval

- Release owner: ____________________  date: __________
- Independent reviewer: ____________________  date: __________

Until both signatures exist, the M5 row keeps its `blocked` status and the existing `deferred`
disposition. If the criterion is approved and its candidate-pinned evidence passes, a separate
owner-authorized edit may amend the row's pass/fail/observable text, set `met` and fill the
`evidence` block; the disposition is then removed, because the checker rejects a disposition for a
resolved row.
