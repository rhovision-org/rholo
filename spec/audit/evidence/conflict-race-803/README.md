# Evidence: issue #803 — conflicting deploys in one finalising fringe

**Issue:** <https://github.com/rhovision-org/rholo/issues/803>  
**Base:** `dev` at `45cad900b5d6873cbbcbf67c1e13b03a1a6a908d`  
**Decision:** [`docs/src/contributor/decision-record-803.md`](../../../../docs/src/contributor/decision-record-803.md)

## Reported failure (from issue #803)

Two concurrent deploys consuming the same linear datum (`@"race"`) reached two validators at once.
The finality gate placed both hosting blocks in one fringe, the merge would drop one conflicting
deploy chain, and `finalised_floor(&m_scope.conflict_scope, …)` refused because the rejected host was
in the layer being finalised. Every validator refused every later proposal over the same stored
blocks; restarting with the same data did not help. `/health` reported `fringe_merge_refused`.
Separately, `/api/v1/deploy-settlement/{sig}` reported the dropped deploy as `finalizedSuccess`
because it checked only the host block's finality.

## Changes verified locally

- `casper/src/multi_parent_casper.rs`: the fringe floor now protects only `MergeScope::already_final_hosts`
  (the already-final protected scope); a user-deploy rejection in the layer being finalised is
  recorded in the merge's rejection ledger and propagated as the next block's `rejectedDeploys`.
  `merge_trace`'s `ledger_ok` and the Python trace/release-claim evaluators use the protected-final
  scope.
- `casper/src/merging.rs`: `AlreadyFinalHosts` is an opaque host set produced only from `MergeScope`;
  `finalised_floor` delegates the disjointness decision to `rchain_shared::typed::merge`.
- `node/src/web/http.rs`: `deploy_settlement_observation` uses the typed settlement stage in
  `shared/src/typed/settlement.rs` and reads `WebApi::deploy_rejection`; a finalized rejection yields
  `finalizedRejected` with `settlementConfirmed: false`.
- `casper/src/dag.rs` and `node/src/runtime/node_runtime.rs`: durable `rejected-deploy-index` store,
  builder `with_rejected_deploy_index`, `lookup_rejected_deploy`, and stale-row repair on rewind.
- Lean/CoC: Law 133 (`spec/Rchain/Casper/MergeProgress.lean`, `spec/Rchain/Laws/Chunk10.lean`),
  `spec/Rchain/Typed/Merge.lean`, amended Law 126 (`spec/Rchain/DeploySettlement.lean`), and the
  emitted 51-row `typed` corpus.

## Commands and results

| command | result |
|---|---|
| `cargo test -p rchain-casper --lib a_conflicting_pair_in_the_finalising_layer_resolves_and_records_the_loser` | pass — the race resolves to one kept and one recorded rejected; the old scope-as-floor fails |
| `cargo test -p rchain-casper --lib the_floor_does_not_refuse_a_rejection_in_the_finalising_layer` | pass |
| `cargo test -p rchain-casper --test merge_progress_property` | pass — 3 tests, including randomized block histories requiring a next block |
| `cargo test -p rchain-casper --lib the_rejected_deploy_index_records_the_rejecting_block_and_fails_closed` | pass |
| `cargo test -p rchain-node --lib issue_803_a_finalized_rejected_deploy_is_not_confirmed` | pass |
| `cargo test -p rchain-node --lib the_settlement_stage_is_total_and_only_finalized_success_confirms` | pass |
| `cargo test -p rchain-casper --test trace_replay` | 6 passed |
| `cargo test -p rchain-node --test lean_typed_corpus` | pass — 51 corpus rows, including merge and settlement scenarios |
| Kani (`cargo kani -p rchain-shared --no-default-features --harness <name>`) | pass for `a_rejected_deploy_is_never_confirmed`, `only_finalized_kept_success_confirms`, `the_stage_table_is_total`, `a_conflicting_pair_keeps_one_and_records_the_other`, `a_valid_view_has_a_next_block` |

## Four-validator drill

`tools/conflicting-deploy-race-drill.py` implements the issue's disposable four-validator recipe and
checks finalized agreement plus the rejected-deploy settlement reading. It was not executed in this
environment because no container runtime (`docker`, `podman`, `nerdctl`, `ctr`) is available here;
this is an evidence gap, not an observed pass. The deterministic merge regression and settlement
route tests above cover the same decision paths in-process.
