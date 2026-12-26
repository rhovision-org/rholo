# Decision record: finalising-layer conflict resolution and truthful settlement (#803)

**Status: implemented; awaiting review and a coordinated release.** This record answers
[rhovision-org/rholo#803](https://github.com/rhovision-org/rholo/issues/803) and refines the
finalised-floor rule recorded in [`decision-record-763.md`](decision-record-763.md) and Law 113.

## Decision

A **finalising fringe merge** keeps the deterministic winner of a conflict in the layer it is
finalising and records every losing deploy chain in its rejection ledger (`rejected_deploys`, carried
into the next block's `rejectedDeploys`). A deploy is final only when the finalising merge keeps it;
finality of a block is not by itself a promise that every deploy chain in it is final.

`finalised_floor` therefore protects only hosts that were **already final before this merge**
(`MergeScope::already_final_hosts`, from the trimmed `final_scope`). It no longer refuses a
user-deploy rejection in the layer the merge is deciding. The old same-layer refusal is the mutant
that wedges on the issue's conflicting-deploy race.

Settlement reads the rejection record as well as execution and inclusion-block finality. A
finalized-but-rejected deploy reports the new non-confirming stage `finalizedRejected` with
`settlementConfirmed = false`; it never reports `finalizedSuccess`. The total decision is the typed
kernel in `shared/src/typed/settlement.rs`, matching amended Law 126
(`spec/Rchain/DeploySettlement.lean`).

For every valid stored view, conflict resolution over the finalising layer is total and deterministic,
every rejection carries a non-empty reason, and a next block exists (`Rchain.MergeProgress.law133a`/
`law133b`; `Rchain.Typed.Merge`). Only machine-local faults — store unavailable, missing local state,
local search budget, arithmetic invariant — may fail a merge over valid stored blocks; there is no
consensus-refusal outcome for a valid stored view. This is the local enabledness/totality half of
Jim's requirement: fair scheduling, delivery and staleness remain named hypotheses (`Rchain.Progress`),
not conclusions of this decision.

## What changed

- **Consensus merge:** `casper/src/multi_parent_casper.rs` applies the floor to the already-final
  protected scope; `casper/src/merging.rs` makes that set an opaque `AlreadyFinalHosts` produced only
  by `MergeScope::already_final_hosts`, and keeps the rejection ledger flowing to the next block.
  `merge_trace`'s `ledger_ok` and the Python trace/release-claim evaluators use the protected-final
  scope, so a rejection in the finalising layer is recorded rather than treated as a lost finalised
  write.
- **Settlement:** `BlockDagKeyValueStorage` gains a durable rejected-deploy index
  (`with_rejected_deploy_index`, `lookup_rejected_deploy`), wired in `node/src/runtime/node_runtime.rs`;
  `BlockApi`/`WebApi` expose `deploy_rejection`; `node/src/web/http.rs` computes
  `deploy_settlement_observation` via the shared typed stage and reads the rejection record.
- **Lean/CoC:** Law 133 (`spec/Rchain/Casper/MergeProgress.lean`, `spec/Rchain/Laws/Chunk10.lean`)
  proves total resolution with a reason-carrying ledger, the race fixture resolving, `next_block_exists`,
  and the local-fault boundary; `spec/Rchain/Typed/Merge.lean` is the Law-132 phase-indexed machine
  with no consensus-refusal phase; amended Law 126 adds `Rejection`, `finalizedRejected` and the
  no-false-confirmation theorem. The emitted `typed` corpus grows to 51 rows.
- **Randomized history test:** `casper/tests/merge_progress_property.rs` generates random finalising
  layers and block histories and requires a total, deterministic next decision with no silent drop.

## Recovery and compatibility

The refused merge in issue #803 wrote nothing and provided no forward path because the conflicting
inputs are stored blocks. With the new policy the same stored data re-merges deterministically to one
winner and a recorded loser; a restarted validator carrying the new binary recovers without a new
genesis or state migration. No wire-format field is added. This is a **consensus-rule change**: old
and new binaries can select different kept sets on a finalising layer, so validators upgrade in
lockstep (the same class as `decision-record-763.md`). No block-version activation row is added: a
single compiled height cannot both activate at the next height of an already-wedged chain and remain
above the history of every other chain; the release note must state the lockstep requirement.

## Settlement compatibility

The settlement API's existing stages are unchanged for non-rejected deploys. Clients that enumerate
stages must accept the new `finalizedRejected` stage; `settlementConfirmed` remains true only for
`finalizedSuccess`. A failed rejection-index read fails closed (no confirmation). A deploy with no
rejection record and a finalized successful inclusion remains `finalizedSuccess`.

## Non-claims

The Lean model abstracts conflict resolution to a finite layer and a deterministic winner order; it
does not claim a refinement proof of the whole RSpace merge or that a particular real-world deploy
wins. The randomized test exercises the dependency-light typed kernel, while the production merge
path is pinned by the deterministic race fixture. Fair scheduling and delivery are not claimed.
