# Decision record: no silent stoppage, safe fallback and reset (Law 131)

**Status: proposed; model and register row in review.** This record answers the common requirement
behind [rhovision-org/rholo#785](https://github.com/rhovision-org/rholo/issues/785),
[#788](https://github.com/rhovision-org/rholo/issues/788) and
[#789](https://github.com/rhovision-org/rholo/issues/789).

## Decision

Add **Law 131** to the register as a new row with two clauses:

- **131a — no silent stoppage.** A non-progressing supervisor state always names its reason and a
  fallback; no reachable state with pending admitted work is silent (no produced block, no named
  reason). A wait or refusal is bounded, and at its bound a fallback step is enabled.
- **131b — safe fallback and reset.** The default fallback resets local unfinalized state to the
  last finalized anchor, returns accepted unfinalized deploys to the pool (Law 128), and never
  re-signs at or below the own record (Law 122). An episode takes at most one automatic reset; a
  second refusal escalates to a loud halt that names its reason and from which no automatic step
  leaves (Law 76).

The model is `spec/Rchain/Supervisor.lean` (`Rchain.Supervisor`). It reuses Law 51's `System`
vocabulary, Law 51d's consumed-permit pacing, Law 122's own-sequence decision, Law 128's reset and
Law 76's halt-and-stop identity.

## Why

The three December 2026 failures are one shape:

- #788: `spawn_own_record_reconciler` retired the durable own record after 60 s but did not wake
  the proposer, and `OwnSeqNotReconciled` was neither retried nor named in health.
- #789: the public Testnet refused to propose at height 17 with deploys pooled; the observed log
  was a vault cost-accounting refusal, and a restart on the same persisted blocks repeated it
  (fixed by #792's spending-chain rejection). The process-local fringe flag was not the cause.
- #785: the branch-accounting drill read the first agreed finalized block without checking that it
  contained the reconnected validator's branch.

The register had the pieces (Law 51's `Silent`, `Drift` and `Terminal`; Law 53's restoring and
rewinding rules; Law 122; Law 128) but no row requiring a stalled supervisor to name itself and
fall back. Without one, "refused and nothing happens" was writable in the Rust and readable as
quiet in the logs.

## What changed

- New `spec/Rchain/Supervisor.lean` with `Phase` carrying a named `Stall` (reason + `Fallback`) on
  every non-progress phase; `Silent` and `SilentStuck`; the `Step` relation with bounded ticks and
  fallback/reset/halt steps; and the mutants `MutantStep.ownRecordRetiredNoWake`,
  `refusedNoRecovery` and `silentMergeRefusal`.
- Register rows 131a and 131b in `spec/Rchain/Laws/Chunk09.lean`; `lawCeiling` 130 → 131 and
  `entryCeiling` 192 → 194 in `spec/Rchain/LawsMain.lean`.
- A `supervisor` conformance layer emitted to `spec/conformance/supervisor.tsv` and consumed by
  `node/tests/lean_supervisor_corpus.rs`; the row stays `proved-model` until the Rust fallback
  transitions exist and the consumer passes, then `proved-tied`.

## Recovery and compatibility

The law is a specification and test obligation over the node's own recovery path; it is not a
consensus-rule change. The fallback resets only local unfinalized state and returns accepted
deploys to the pool, so it does not alter any finalized block. A consensus-rule correction found
while reproducing #789 (the unfunded-spend cost-accounting refusal, fixed by #792) is separate and
carries the lockstep-upgrade requirement where it changes acceptance.

## Non-claims

As in Law 51, a transition relation fixes no schedule: the law proves a fallback step is enabled at
the bound and that no silent state is reachable, not that a particular fair scheduler takes it. It
does not assert the cause of #785 or #789 before their evidence and reproductions. The model
abstracts the supervisor's health list and does not mechanise the node's API schema.
