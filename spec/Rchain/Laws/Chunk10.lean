import Rchain.Laws.Base

/-!
# The law register, chunk 10 (law 133)

One module of the register catalog. Law 133 is the merge-progress clause set added by issue #803's
decision (`docs/src/contributor/decision-record-803.md`): a finalising merge resolves conflict in the
layer it finalises with a reason-carrying rejection ledger, and every valid stored view has an enabled
next block with only machine-local faults able to fail a merge.
-/

set_option autoImplicit false
set_option maxHeartbeats 4000000

namespace Rchain
namespace Laws

def lawsChunk10 : List Law := [
  { number := 133, clause := "a", layer := "Casper",
    statement := "**A finalising merge resolves conflict in the layer it finalises and records every \
      rejected deploy.** For any finite layer of stored chains, conflict resolution is deterministic \
      and total: every chain is either kept or named in the rejection ledger with a non-empty reason \
      (`no_silent_drop`), kept and rejected chains are disjoint, and a conflicting pair in the layer \
      being finalised resolves to one winner with the loser recorded rather than refused. The old \
      same-layer `finalised_floor` refusal is the mutant: it gets stuck on the issue #803 race.",
    status := .provedTied,
    corpus := some "typed",
    formal := `Rchain.MergeProgress.law133a_statement,
    mutant := `Rchain.MergeProgress.law133a_mutant,
    falsifier := `Rchain.MergeProgress.law133a_falsifier,
    declarations := [
      `Rchain.MergeProgress.Chain, `Rchain.MergeProgress.Rejection,
      `Rchain.MergeProgress.Resolution, `Rchain.MergeProgress.conflicts,
      `Rchain.MergeProgress.beats, `Rchain.MergeProgress.winnerB,
      `Rchain.MergeProgress.conflictReason, `Rchain.MergeProgress.resolve,
      `Rchain.MergeProgress.kept_or_rejected,
      `Rchain.MergeProgress.kept_rejected_disjoint,
      `Rchain.MergeProgress.no_silent_drop,
      `Rchain.MergeProgress.raceA, `Rchain.MergeProgress.raceB,
      `Rchain.MergeProgress.raceView,
      `Rchain.MergeProgress.a_conflicting_pair_in_the_finalising_layer_resolves,
      `Rchain.MergeProgress.a_kept_deploy_is_final_and_a_rejected_deploy_is_not,
      `Rchain.MergeProgress.oldFloorAllows,
      `Rchain.MergeProgress.old_floor_refuses_the_race,
      `Rchain.MergeProgress.oldFloorMerge,
      `Rchain.MergeProgress.old_floor_merge_is_stuck_on_the_race,
      `Rchain.MergeProgress.law133a_mutant,
      `Rchain.MergeProgress.law133a_falsifier,
      `Rchain.MergeProgress.law133a_statement, `Rchain.MergeProgress.law133a,
      `Rchain.Typed.Merge.Phase, `Rchain.Typed.Merge.State,
      `Rchain.Typed.Merge.Event, `Rchain.Typed.Merge.reduce,
      `Rchain.Typed.Merge.machine, `Rchain.Typed.Merge.the_race_resolves,
      `Rchain.Typed.Merge.a_local_fault_halts_with_its_reason,
      `Rchain.Typed.Merge.a_resolved_race_keeps_the_winner_and_names_the_loser,
      `Rchain.Typed.Merge.publish_carries_the_kept_set],
    axioms := [],
    rust := ["casper/src/multi_parent_casper.rs", "casper/src/merging.rs",
      "shared/src/typed/merge.rs"],
    rustProof := [
      "shared/src/typed/merge_kani_tests.rs:a_conflicting_pair_keeps_one_and_records_the_other"],
    rustWitness := [
      "casper/src/merging.rs:a_conflicting_pair_in_the_finalising_layer_resolves_and_records_the_loser",
      "casper/src/merging.rs:the_floor_does_not_refuse_a_rejection_in_the_finalising_layer",
      "casper/src/merging.rs:the_finalised_floor_refuses_a_rejected_finalised_host"],
    witness := [`Rchain.MergeProgress.law133a,
      `Rchain.MergeProgress.kept_or_rejected,
      `Rchain.MergeProgress.kept_rejected_disjoint,
      `Rchain.MergeProgress.no_silent_drop,
      `Rchain.MergeProgress.a_conflicting_pair_in_the_finalising_layer_resolves,
      `Rchain.MergeProgress.law133a_falsifier,
      `Rchain.Typed.Merge.the_race_resolves,
      `Rchain.Typed.Merge.a_resolved_race_keeps_the_winner_and_names_the_loser],
    falsifiable := "Use the old same-layer floor (`oldFloorMerge`) and the issue #803 race resolves \
      to `none` (`old_floor_merge_is_stuck_on_the_race`, `law133a_falsifier`). Drop a conflict loser \
      from `resolve.rejected` and `kept_or_rejected`/`no_silent_drop` fail. Give a rejection an empty \
      reason and `no_silent_drop` fails.",
    note := "**Issue #803's consensus decision** (`docs/src/contributor/decision-record-803.md`). A \
      block being finalised is not a promise that every deploy chain in it is final: a conflicting \
      pair in the layer is resolved by keeping one and recording the other in the rejection ledger \
      that the next block carries as `rejectedDeploys`. Settlement never confirms the rejected \
      deploy (Law 126's `finalizedRejected`). The Rust realization is `casper/src/merging.rs` \
      (`finalised_floor` over the already-final protected scope) and `shared/src/typed/merge.rs`; \
      the typed model is `Rchain.Typed.Merge`." },

  { number := 133, clause := "b", layer := "Casper",
    statement := "**Every valid stored view has an enabled next block, and only local faults can fail \
      a merge.** The consensus step system over valid views is enabled at every view \
      (`next_block_exists`, `valid_view_is_enabled`) and has no stuck valid view \
      (`a_valid_view_is_not_stuck`). A merge over valid stored blocks either resolves or returns a \
      machine-local fault (store unavailable, missing local state, local search budget, arithmetic \
      invariant); it has no consensus-refusal constructor (`only_local_faults_fail`). This is local \
      enabledness/totality, not a fairness claim.",
    status := .provedTied,
    corpus := some "typed",
    formal := `Rchain.MergeProgress.law133b_statement,
    mutant := `Rchain.MergeProgress.law133b_mutant,
    falsifier := `Rchain.MergeProgress.law133b_falsifier,
    declarations := [
      `Rchain.MergeProgress.LocalFaultKind, `Rchain.MergeProgress.LocalFault,
      `Rchain.MergeProgress.MergeResult, `Rchain.MergeProgress.merge,
      `Rchain.MergeProgress.valid_view_resolves,
      `Rchain.MergeProgress.only_local_faults_fail,
      `Rchain.MergeProgress.View, `Rchain.MergeProgress.View.Valid,
      `Rchain.MergeProgress.validRaceView, `Rchain.MergeProgress.nextView,
      `Rchain.MergeProgress.View.Next, `Rchain.MergeProgress.consensusSystem,
      `Rchain.MergeProgress.valid_view_is_enabled,
      `Rchain.MergeProgress.a_valid_view_is_not_stuck,
      `Rchain.MergeProgress.next_block_exists,
      `Rchain.MergeProgress.law133b_mutant,
      `Rchain.MergeProgress.law133b_falsifier,
      `Rchain.MergeProgress.law133b_statement, `Rchain.MergeProgress.law133b,
      `Rchain.MergeProgress.a_rejected_deploy_is_not_settlement],
    axioms := [],
    rust := ["casper/src/multi_parent_casper.rs", "casper/src/merging.rs",
      "shared/src/typed/merge.rs"],
    rustProof := [
      "shared/src/typed/merge_kani_tests.rs:a_valid_view_has_a_next_block"],
    rustWitness := [
      "casper/tests/merge_progress_property.rs:every_generated_block_history_has_a_next_block",
      "casper/tests/merge_progress_property.rs:every_generated_layer_resolves_with_a_next_block"],
    witness := [`Rchain.MergeProgress.law133b,
      `Rchain.MergeProgress.valid_view_is_enabled,
      `Rchain.MergeProgress.a_valid_view_is_not_stuck,
      `Rchain.MergeProgress.next_block_exists,
      `Rchain.MergeProgress.only_local_faults_fail,
      `Rchain.MergeProgress.law133b_falsifier],
    falsifiable := "Make a valid view stuck (`law133b_mutant`) and `a_valid_view_is_not_stuck` / \
      `law133b_falsifier` fail. Return a consensus refusal on the race view instead of `.resolved` \
      and `only_local_faults_fail` fails. Claim the old floor's `none` is a local fault and \
      `valid_view_resolves` fails on the race fixture.",
    note := "**Jim's wider requirement, local half.** Issue #803 records that a merge may refuse over \
      valid stored blocks and that refusal was permanent. This row states the local progress fact: \
      every valid stored view has a next block, and only machine-local faults may fail. Fair \
      scheduling and delivery remain hypotheses (`Rchain.Progress`; #51), not conclusions. The \
      randomized block-history test required by the issue ties the production merge path to this \
      property (`casper/tests/merge_progress_property.rs`)." },
]

end Laws
end Rchain
