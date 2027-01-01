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
  { number := 134, clause := "a", layer := "Sync",
    statement := "**A byte-bounded state-export page is lossless and the walk makes progress.** For a \
      walk listing of node groups and a byte budget, the cut is the longest prefix within the budget \
      and always includes the first group: page ++ remainder is the whole listing, a page of more \
      than one group is within budget, the remainder is strictly shorter than the input, iterating \
      the cut emits every group exactly once in walk order, the walk terminates in at most one page \
      per group, and the continuation starts strictly after the last included group. The mutant is \
      the Rust `traverse_history` post-processing as written (pop the last entry, re-add the last \
      history node only if `node_keys` is non-empty): a page ending in leaves loses its last leaf \
      (f1r3node #1335).",
    status := .provedModel,
    formal := `Rchain.Sync.PageExport.law134a_statement,
    mutant := `Rchain.Sync.PageExport.staleTraversalLosesTheLastLeaf,
    falsifier := `Rchain.Sync.PageExport.law134a_falsifier,
    declarations := [
      `Rchain.Sync.PageExport.NodeGroup, `Rchain.Sync.PageExport.groupBytes,
      `Rchain.Sync.PageExport.listingBytes, `Rchain.Sync.PageExport.countWithin,
      `Rchain.Sync.PageExport.countWithin_le_length, `Rchain.Sync.PageExport.countWithin_fits,
      `Rchain.Sync.PageExport.cut, `Rchain.Sync.PageExport.cut_keeps_stream,
      `Rchain.Sync.PageExport.cut_bounded, `Rchain.Sync.PageExport.cut_strictly_advances,
      `Rchain.Sync.PageExport.pagesFuel, `Rchain.Sync.PageExport.pages,
      `Rchain.Sync.PageExport.pagesFuel_join, `Rchain.Sync.PageExport.pages_emit_each_node_once,
      `Rchain.Sync.PageExport.walk_terminates,
      `Rchain.Sync.PageExport.cursor_is_last_included,
      `Rchain.Sync.PageExport.law134a_statement, `Rchain.Sync.PageExport.law134a,
      `Rchain.Sync.PageExport.Entry, `Rchain.Sync.PageExport.staleTraverse,
      `Rchain.Sync.PageExport.staleTraversalLosesTheLastLeaf,
      `Rchain.Sync.PageExport.law134a_falsifier],
    axioms := [],
    rust := ["rspace/src/state/mod.rs", "rspace/src/history/export.rs",
      "rspace/src/state/exporters.rs", "rspace/src/state/instances.rs",
      "casper/src/engine/node_running.rs"],
    rustWitness := [
      "rspace/src/state/mod.rs:a_bounded_page_cut_keeps_the_stream_and_the_cursor",
      "rspace/src/state/mod.rs:a_page_ending_in_leaves_is_lossless",
      "rspace/src/history/export.rs:a_bounded_export_is_a_partition_of_the_unbounded_walk",
      "casper/src/engine/node_running.rs:the_responder_honours_the_page_byte_budget",
      "casper/src/engine/node_running.rs:a_legacy_store_items_request_still_gets_a_legacy_page"],
    witness := [`Rchain.Sync.PageExport.law134a,
      `Rchain.Sync.PageExport.cut_keeps_stream,
      `Rchain.Sync.PageExport.cut_strictly_advances,
      `Rchain.Sync.PageExport.cut_bounded,
      `Rchain.Sync.PageExport.pages_emit_each_node_once,
      `Rchain.Sync.PageExport.walk_terminates,
      `Rchain.Sync.PageExport.law134a_falsifier],
    falsifiable := "The old construction loses the last leaf of a leaf-only page \
      (`staleTraversalLosesTheLastLeaf`, `law134a_falsifier`); an empty page, or a cut not covering \
      the listing, falsifies `cut_keeps_stream`/`cut_strictly_advances`; a multi-group page over \
      budget falsifies `cut_bounded`; a cut that loops or skips groups falsifies \
      `pages_emit_each_node_once`/`walk_terminates`.",
    note := "**Adopts what f1r3node-rust does better.** Its `master` cuts an export page at a node \
      boundary under `maxBytes` (issue #1334 option (b)) and reports `pageTake`; rholo cut only by \
      count. The model keeps the walk listing abstract (Law 70 `WalkListing` \
      is the walk itself); the Rust `traverse_history` (`rspace/src/state/mod.rs`) is made lossless \
      and the responder's byte cap (`casper/src/engine/node_running.rs`) uses the same node-group \
      cut and reports the last included node's path. The shared port bug f1r3node tracks as #1335 \
      is the mutant; its full fix is f1r3node's unmerged draft PR #1474. The model does not claim \
      that a particular store's walk terminates (Law 69/70's hypothesis) or that the continuation \
      path encoding round-trips (the checked `create_last_prefix` constructor)." },

  { number := 134, clause := "b", layer := "Sync",
    statement := "**A cut page validates as a prefix of the true walk.** A byte-bounded page is a \
      prefix of the uncut walk, so the importer must validate it with the page's own node count \
      (`page_take`; 0 means the request's `take`, as f1r3node's importer resolves it). Validating \
      with the request `take` instead rejects every cut page. Concatenating the pages of the walk \
      is the uncut walk, so Law 70's soundness theorem applies to the concatenation.",
    status := .provedModel,
    formal := `Rchain.Sync.PageExport.law134b_statement,
    mutant := `Rchain.Sync.PageExport.validateWithRequestTakeRejectsCutPage,
    falsifier := `Rchain.Sync.PageExport.law134b_falsifier,
    declarations := [
      `Rchain.Sync.PageExport.effectiveTake, `Rchain.Sync.PageExport.validatePage,
      `Rchain.Sync.PageExport.validateWithRequestTake,
      `Rchain.Sync.PageExport.validateWithRequestTakeRejectsCutPage,
      `Rchain.Sync.PageExport.law134b_statement, `Rchain.Sync.PageExport.law134b,
      `Rchain.Sync.PageExport.law134b_falsifier],
    axioms := [],
    rust := ["rspace/src/state/mod.rs", "casper/src/engine/lfs_tuple_space_requester.rs"],
    rustWitness := [
      "rspace/src/state/mod.rs:a_cut_page_validates_with_its_own_count",
      "casper/src/engine/node_running.rs:a_legacy_store_items_request_still_gets_a_legacy_page"],
    witness := [`Rchain.Sync.PageExport.law134b,
      `Rchain.Sync.PageExport.law134b_falsifier],
    falsifiable := "The mutant (`validateWithRequestTake`) is a concrete cut page of three groups \
      validated with request take 3: the page has two groups and the checker expects three, so the \
      cut page is rejected (`law134b_falsifier`). The page's own count accepts it.",
    note := "**The validation half of the bounded page.** The Rust `validate_state_items` takes the \
      page's count (resolved from the response's `page_take`) and refuses a `page_take` above the \
      requested take, mirroring f1r3node `RSpaceImporterInstance::page_take`. The model keeps the \
      walk abstract; `resumed_pages_are_the_uncut_walk` is the join of `pages_emit_each_node_once` \
      with Law 70's `import_reads_the_rooted_trie`." },

  { number := 135, clause := "a", layer := "Sync",
    statement := "**Deferral is a lossless partition of the page.** Removing over-budget data items \
      from a page keeps a subset of the page's data, records every removed item's key in the \
      deferred list (never a silent drop), keeps kept and deferred keys disjoint for a key-distinct \
      page, and a non-empty kept list fits the page budget with the history bytes. History items \
      are never deferred.",
    status := .provedModel,
    formal := `Rchain.Sync.Deferred.law135a_statement,
    mutant := `Rchain.Sync.Deferred.deferDropsKey,
    falsifier := `Rchain.Sync.Deferred.law135a_falsifier,
    declarations := [
      `Rchain.Sync.Deferred.Key, `Rchain.Sync.Deferred.Bytes,
      `Rchain.Sync.Deferred.Item, `Rchain.Sync.Deferred.itemBytes,
      `Rchain.Sync.Deferred.itemsBytes, `Rchain.Sync.Deferred.defer,
      `Rchain.Sync.Deferred.defer_subset_kept, `Rchain.Sync.Deferred.defer_covered,
      `Rchain.Sync.Deferred.defer_deferred_is_key, `Rchain.Sync.Deferred.KeyedDistinct,
      `Rchain.Sync.Deferred.defer_disjoint, `Rchain.Sync.Deferred.defer_page_bounded,
      `Rchain.Sync.Deferred.defer_is_a_partition,
      `Rchain.Sync.Deferred.law135a_statement, `Rchain.Sync.Deferred.law135a,
      `Rchain.Sync.Deferred.deferDrops, `Rchain.Sync.Deferred.deferDropsKey,
      `Rchain.Sync.Deferred.law135a_falsifier],
    axioms := [],
    rust := ["rspace/src/state/exporters.rs", "rspace/src/state/mod.rs"],
    rustWitness := [
      "rspace/src/state/mod.rs:a_deferred_page_validates_a_data_subset"],
    witness := [`Rchain.Sync.Deferred.law135a,
      `Rchain.Sync.Deferred.defer_subset_kept,
      `Rchain.Sync.Deferred.defer_covered,
      `Rchain.Sync.Deferred.defer_disjoint,
      `Rchain.Sync.Deferred.defer_page_bounded,
      `Rchain.Sync.Deferred.law135a_falsifier],
    falsifiable := "The mutant rule drops an over-budget item without recording its key \
      (`deferDropsKey`, `law135a_falsifier`), which breaks `defer_covered`; a kept item missing from \
      the page breaks `defer_subset_kept`; a non-empty kept list over budget breaks \
      `defer_page_bounded`.",
    note := "**Deferral as f1r3node-rust `master` adds it (#1503, #1506).** The Rust removes the \
      largest data items first (`defer_large_values`); the model proves the invariants of any such \
      partition and the Rust's choice is one of them. `defer_is_a_partition` is the contract the \
      importer's deferred check relies on: inline data is a subset of the walk's leaves and every \
      missing leaf is named as deferred." },

  { number := 135, clause := "b", layer := "Sync",
    statement := "**An oversized state value is reassembled from validated parts and imported only \
      when whole.** A part is accepted only when its key is the head deferred key, its offset \
      equals the bytes already buffered, its size is consistent and positive, it ends inside the \
      claimed size and is non-empty; anything else is ignored without changing the state. A value \
      is imported only when the buffer reaches the claimed size and the validation predicate \
      accepts the bytes. Splitting a non-empty value into consecutive parts and feeding them from \
      the initial single-key state completes with exactly that value.",
    status := .provedModel,
    formal := `Rchain.Sync.Deferred.law135b_statement,
    mutant := `Rchain.Sync.Deferred.acceptGap,
    falsifier := `Rchain.Sync.Deferred.law135b_falsifier,
    declarations := [
      `Rchain.Sync.Deferred.MAX_VALUE_BYTES, `Rchain.Sync.Deferred.Part,
      `Rchain.Sync.Deferred.FetchState, `Rchain.Sync.Deferred.emptyState,
      `Rchain.Sync.Deferred.Outcome, `Rchain.Sync.Deferred.fits,
      `Rchain.Sync.Deferred.receive,
      `Rchain.Sync.Deferred.ignored_part_does_not_advance,
      `Rchain.Sync.Deferred.complete_implies_full_and_valid,
      `Rchain.Sync.Deferred.splitAux, `Rchain.Sync.Deferred.split,
      `Rchain.Sync.Deferred.stateAt, `Rchain.Sync.Deferred.feed,
      `Rchain.Sync.Deferred.splitAux_flatten, `Rchain.Sync.Deferred.stateAt_getD,
      `Rchain.Sync.Deferred.receive_completes_one,
      `Rchain.Sync.Deferred.receive_advances_one,
      `Rchain.Sync.Deferred.splitAux_feeds, `Rchain.Sync.Deferred.split_reassembles,
      `Rchain.Sync.Deferred.law135b_statement, `Rchain.Sync.Deferred.law135b,
      `Rchain.Sync.Deferred.fitsWithoutOffset, `Rchain.Sync.Deferred.acceptGap,
      `Rchain.Sync.Deferred.law135b_falsifier],
    axioms := [],
    rust := ["casper/src/engine/deferred_values.rs",
      "casper/src/engine/lfs_tuple_space_requester.rs",
      "casper/src/engine/node_running.rs",
      "models/src/casper/protocol/casper_message.rs"],
    rustWitness := [
      "casper/src/engine/deferred_values.rs:split_parts_reassemble_the_value",
      "casper/src/engine/deferred_values.rs:a_gap_or_stale_part_is_ignored",
      "casper/src/engine/deferred_values.rs:an_unvalidated_value_is_not_imported",
      "casper/src/engine/lfs_tuple_space_requester.rs:an_oversized_value_round_trips_through_deferred_parts",
      "casper/src/engine/lfs_tuple_space_requester.rs:a_page_with_deferred_data_is_held_until_the_parts_arrive",
      "casper/src/engine/node_running.rs:the_responder_serves_a_deferred_value_part",
      "models/src/casper/protocol/casper_message.rs:store_items_fields_default_for_an_old_message"],
    witness := [`Rchain.Sync.Deferred.law135b,
      `Rchain.Sync.Deferred.complete_implies_full_and_valid,
      `Rchain.Sync.Deferred.ignored_part_does_not_advance,
      `Rchain.Sync.Deferred.split_reassembles,
      `Rchain.Sync.Deferred.law135b_falsifier],
    falsifiable := "The mutant accepts a part whose offset skips the buffered bytes \
      (`acceptGap`, `law135b_falsifier`); the law's `fits` refuses it (`ignored_part_does_not_advance` \
      leaves the state unchanged). A completion with a short buffer or unvalidated bytes falsifies \
      `complete_implies_full_and_valid`; a split value that does not feed back to itself falsifies \
      `split_reassembles`.",
    note := "**Mirrors f1r3node-rust `ValueFetch` (`casper/src/rust/engine/deferred_values.rs` at \
      master).** `valid` is the hash-and-kind check (`validate_data_item`); the model takes it as a \
      parameter rather than re-proving the Blake2b256 content addressing (Law 10). A deferred value \
      that never arrives is a named bounded failure under the walk's existing idle window (Law \
      131a), not a silent stall; the bounded deadline is the requester's concern, not re-modelled \
      here." },

  { number := 136, layer := "RSpace",
    statement := "**A cold leaf absent from the store is a named read error, never an empty \
      channel.** Under strict reads, a key the history trie resolves to a leaf the cold store does \
      not hold answers a named missing-leaf error; an empty read happens exactly when the trie has \
      no pointer for the key; a leaf of the wrong kind is refused by name. Under the permissive \
      rule the missing leaf reads as empty — the shape rholo's reader had — and the mutant \
      witness exhibits it.",
    status := .provedModel,
    formal := `Rchain.Sync.LeafRead.law136_statement,
    mutant := `Rchain.Sync.LeafRead.permissiveMissingLeafIsEmpty,
    falsifier := `Rchain.Sync.LeafRead.law136_falsifier,
    declarations := [
      `Rchain.Sync.LeafRead.Key, `Rchain.Sync.LeafRead.LeafRef,
      `Rchain.Sync.LeafRead.Bytes, `Rchain.Sync.LeafRead.LeafKind,
      `Rchain.Sync.LeafRead.Policy, `Rchain.Sync.LeafRead.ReadOutcome,
      `Rchain.Sync.LeafRead.Store, `Rchain.Sync.LeafRead.read,
      `Rchain.Sync.LeafRead.law136_statement, `Rchain.Sync.LeafRead.law136,
      `Rchain.Sync.LeafRead.strict_missing_leaf_is_error,
      `Rchain.Sync.LeafRead.empty_iff_no_pointer,
      `Rchain.Sync.LeafRead.wrong_kind_is_error,
      `Rchain.Sync.LeafRead.strict_never_reads_an_absent_leaf_as_empty,
      `Rchain.Sync.LeafRead.permissiveMissingLeafIsEmpty,
      `Rchain.Sync.LeafRead.law136_falsifier],
    axioms := [],
    rust := ["rspace/src/history/instances/rspace_history_reader_impl.rs",
      "rspace/src/history/history_repository.rs", "rspace/src/errors.rs"],
    rustWitness := [
      "rspace/src/history/instances/rspace_history_reader_impl.rs:a_missing_cold_leaf_is_a_named_error",
      "rspace/src/history/instances/rspace_history_reader_impl.rs:an_absent_key_reads_empty_and_a_missing_leaf_does_not",
      "rspace/src/history/instances/rspace_history_reader_impl.rs:a_wrong_kind_leaf_is_refused"],
    witness := [`Rchain.Sync.LeafRead.law136,
      `Rchain.Sync.LeafRead.strict_missing_leaf_is_error,
      `Rchain.Sync.LeafRead.empty_iff_no_pointer,
      `Rchain.Sync.LeafRead.wrong_kind_is_error,
      `Rchain.Sync.LeafRead.strict_never_reads_an_absent_leaf_as_empty,
      `Rchain.Sync.LeafRead.law136_falsifier],
    falsifiable := "The mutant (`permissiveMissingLeafIsEmpty`, `law136_falsifier`) reaches an empty \
      read for a key the trie resolves to a leaf the cold store lacks; the strict rule on the same \
      store answers `missingLeaf` (`strict_missing_leaf_is_error`, \
      `strict_never_reads_an_absent_leaf_as_empty`).",
    note := "**Adopts what f1r3node-rust does better (#1225).** Its `enable-strict-missing-leaf` \
      flag and the ca-canary checked read (`#1487` decision 3) make a missing cold leaf loud; \
      rholo's `fetch_data` answered both 'no pointer' and 'leaf absent' with `Ok(None)`. The Rust \
      now carries `LeafReadPolicy::Strict` as the only production constructor, and rholo keeps its \
      advantage on the wrong-kind leaf (`UnexpectedLeaf`), which f1r3node panics on. The model \
      keeps the trie/cold store abstract — it is not a re-proof of Blake2b256 content addressing \
      (Law 10)." },

  { number := 137, clause := "a", layer := "RSpace",
    statement := "**A weak-map entry is kept exactly when its key is held, and holding is the \
      ephemeron closure.** A key is held when it occurs in a stored term of the strong state \
      (datum, pattern, continuation body, or a `Par`/name-bearing native leaf), or in the value of \
      an entry whose key is already held. A sweep keeps every entry whose key is held and drops \
      every entry whose key is held by nothing — including an entry whose own value mentions the \
      key (`weak_key_alone_is_not_held`). The status-quo strong map (never clearing) and a \
      drop-everything sweep are the two mutants, each refuted on the same instance.",
    status := .provedModel,
    formal := `Rchain.Weak.law137a_statement,
    mutant := `Rchain.Weak.strongMapKeepsAnUnheldEntry,
    falsifier := `Rchain.Weak.law137a_falsifier,
    declarations := [
      `Rchain.Weak.Name, `Rchain.Weak.Names, `Rchain.Weak.Strong, `Rchain.Weak.Table,
      `Rchain.Weak.Reach, `Rchain.Weak.sweep,
      `Rchain.Weak.law137a_statement, `Rchain.Weak.law137a,
      `Rchain.Weak.held_survives, `Rchain.Weak.unheld_dropped,
      `Rchain.Weak.value_of_held_key_is_held,
      `Rchain.Weak.weak_key_alone_is_not_held,
      `Rchain.Weak.strongMapKeepsAnUnheldEntry, `Rchain.Weak.law137a_falsifier,
      `Rchain.Weak.dropAllLosesAHeldKey, `Rchain.Weak.law137a_falsifier_dropAll],
    axioms := [],
    rust := ["rholang/src/weak_map.rs", "rholang/src/weak_sweep.rs",
      "rspace/src/native_store.rs"],
    rustWitness := [
      "rholang/src/weak_map.rs:set_get_has_delete_round_trip",
      "rholang/src/weak_sweep.rs:sweep_unheld_dropped",
      "rholang/src/weak_sweep.rs:a_held_key_survives_a_collect",
      "rholang/src/weak_sweep.rs:sweep_held_survives_for_each_holder_kind",
      "rholang/src/weak_sweep.rs:a_value_mentioning_its_own_key_does_not_hold_it"],
    witness := [`Rchain.Weak.law137a,
      `Rchain.Weak.held_survives, `Rchain.Weak.unheld_dropped,
      `Rchain.Weak.value_of_held_key_is_held,
      `Rchain.Weak.weak_key_alone_is_not_held,
      `Rchain.Weak.law137a_falsifier, `Rchain.Weak.law137a_falsifier_dropAll],
    falsifiable := "The never-clearing mutant (`strongMapKeepsAnUnheldEntry`) keeps an entry whose \
      key occurs nowhere in the strong state; the lawful sweep on the same state drops it \
      (`unheld_dropped`, `weak_key_alone_is_not_held`). The drop-everything mutant \
      (`dropAllLosesAHeldKey`) loses a held key's entry; the lawful sweep keeps it \
      (`held_survives`).",
    note := "**Issue #812 (WeakMap), the Pareto slice.** js2rho compiles `new WeakMap()` as a \
      strong Rholang map (`docs/subset.md`) and its Smalltalk weak collections keep what they hold \
      (decision 37), because Rholang has no way to tell when a name is no longer mentioned — \
      `rspace/src/native_store.rs` states there is no garbage collection. The model abstracts a \
      stored term to the names it mentions: occurrence is the only thing the sweep reads of a \
      term, and the Rust `names_of` scan over datums, patterns, continuation bodies and \
      `Par`/name-bearing native leaves is the model↔Rust bridge (prose, not corpus). `Reach` is an \
      inductive least fixed point; the Rust computes the same set by a bounded iteration \
      (`rholang/src/weak_sweep.rs`). No tuple-space garbage collection, no finalizers, no WeakRef \
      — named non-claims." },

  { number := 137, clause := "b", layer := "RSpace",
    statement := "**The sweep is a pure, idempotent function of the committed state that changes \
      only the weak table.** Reachability is unchanged by a sweep (`reach_sweep_eq`), so a sweep \
      never makes another held key's entry unheld; sweeping a swept table is the identity \
      (`sweep_idempotent`); the strong state goes in and comes out unchanged \
      (`sweep_touches_only_weak`); and a held key reads the same value before and after the sweep \
      (`holder_read_unchanged`). The shallow-reach mutant — a sweep that ignores the ephemeron \
      closure — drops an entry whose key is held through a held entry's value.",
    status := .provedModel,
    formal := `Rchain.Weak.law137b_statement,
    mutant := `Rchain.Weak.shallowSweepDropsAHeldKey,
    falsifier := `Rchain.Weak.law137b_falsifier,
    declarations := [
      `Rchain.Weak.sweepState, `Rchain.Weak.get,
      `Rchain.Weak.law137b_statement, `Rchain.Weak.law137b,
      `Rchain.Weak.reach_sweep_eq, `Rchain.Weak.reach_sweep_down,
      `Rchain.Weak.reach_sweep_up, `Rchain.Weak.sweep_idempotent,
      `Rchain.Weak.sweep_touches_only_weak, `Rchain.Weak.holder_read_unchanged,
      `Rchain.Weak.strongNames, `Rchain.Weak.shallowSweep,
      `Rchain.Weak.shallowSweepDropsAHeldKey, `Rchain.Weak.law137b_falsifier],
    axioms := [],
    rust := ["rholang/src/weak_sweep.rs", "rholang/src/runtime.rs",
      "rspace/src/history/history_repository.rs"],
    rustWitness := [
      "rholang/src/weak_sweep.rs:sweep_is_idempotent_and_leaves_the_strong_state_untouched",
      "rholang/src/weak_sweep.rs:holder_read_unchanged_by_sweep",
      "rholang/src/weak_sweep.rs:ephemeron_closure_holds_a_value_key_only_while_its_key_is_held",
      "rholang/src/weak_sweep.rs:two_runtimes_from_one_state_sweep_to_one_state_hash",
      "rholang/src/weak_sweep.rs:an_unaffordable_collect_applies_no_deletes"],
    witness := [`Rchain.Weak.law137b,
      `Rchain.Weak.reach_sweep_eq, `Rchain.Weak.sweep_idempotent,
      `Rchain.Weak.sweep_touches_only_weak, `Rchain.Weak.holder_read_unchanged,
      `Rchain.Weak.law137b_falsifier],
    falsifiable := "The shallow-reach mutant (`shallowSweepDropsAHeldKey`) drops the entry of a key \
      held through a held entry's value — reachability is not preserved; the lawful sweep keeps it \
      (`reach_sweep_eq`, `held_survives`).",
    note := "**The determinism bound.** The sweep reads only `(strong state, table)` — a pure \
      function of the committed state, so every validator computes the same answer; the play and \
      replay runtimes both call `weak_sweep::sweep_after_collect` at the end of `evaluate_with_env` \
      (`rholang/src/runtime.rs`), and the witness drives two runtimes through the same deploys to \
      one state hash. The Rust computes the closure by bounded iteration rather than by the \
      inductive fixed point; the tie is prose plus the named witnesses (proved-model)." },

  { number := 137, clause := "c", layer := "RSpace",
    statement := "**After a sweep no stored term names an unheld key.** A key that is not held \
      occurs in no datum, pattern, continuation body or `Par`/name-bearing native leaf \
      (`unheld_key_unnameable`), so no state-resident program can supply it to a keyed read: the \
      interface exposes only keyed `get`/`has`/`set`/`delete` plus `collect`, and no listing. The \
      residual observer is an off-chain holder of the key bytes or a later deploy that carries the \
      key — stated, not proved away. The value-only-reach mutant, which ignores the strong state, \
      calls a key a stored term mentions unheld.",
    status := .provedModel,
    formal := `Rchain.Weak.law137c_statement,
    mutant := `Rchain.Weak.valueOnlyReachMarksAHeldKeyUnheld,
    falsifier := `Rchain.Weak.law137c_falsifier,
    declarations := [
      `Rchain.Weak.law137c_statement, `Rchain.Weak.law137c,
      `Rchain.Weak.unheld_key_unnameable, `Rchain.Weak.not_reach_empty_strong,
      `Rchain.Weak.WeakReach, `Rchain.Weak.not_weakReach,
      `Rchain.Weak.valueOnlyReachMarksAHeldKeyUnheld, `Rchain.Weak.law137c_falsifier],
    axioms := [],
    rust := ["rholang/src/weak_map.rs", "rholang/src/system_processes.rs",
      "rholang/src/native_state.rs"],
    rustWitness := [
      "rholang/src/weak_map.rs:the_table_has_no_listing_operation",
      "rholang/src/system_processes.rs:rho_weak_ops_charge_their_bytes",
      "rholang/src/system_processes.rs:collect_records_only_the_sweep_request"],
    witness := [`Rchain.Weak.law137c, `Rchain.Weak.unheld_key_unnameable,
      `Rchain.Weak.not_reach_empty_strong, `Rchain.Weak.law137c_falsifier],
    falsifiable := "The value-only-reach mutant (`valueOnlyReachMarksAHeldKeyUnheld`) treats a key a \
      stored term mentions as unheld, while the lawful reach holds it by `Reach.ofStrong` — the \
      converse of `unheld_key_unnameable`. The residual off-chain observer is the named \
      non-claim.",
    note := "**The bound on observation (issue #812's second question).** Clearing is a channel \
      only if a program can observe it; with keyed operations alone and no listing, any key a \
      state-resident program can pass is held, so its entry survived. An outside holder of the key \
      bytes (or a later deploy that carries the key) can still observe absence, and that residual \
      is stated in the record, not proved away." },

]

end Laws
end Rchain