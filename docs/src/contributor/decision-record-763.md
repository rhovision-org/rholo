# Decision record: ordered event-log interference is a dependency (#763)

**Status: implemented; awaiting review and a coordinated release.** This record answers
[rhovision-org/rholo#763](https://github.com/rhovision-org/rholo/issues/763).

## Decision

In a merge, event-log interference is a **conflict only between hosts where neither has seen the
other**. If one host has seen the other, interference between the two chains is a **dependency in
the direction of the order**: rejecting the ancestor still rejects the descendant, and an accepted
ancestor does not force the descendant out. Shared deploy ids remain conflicts regardless of
ancestry; duplicate-deploy arbitration is a separate rule.

The raw `are_conflicting` predicate is unchanged. It is the event-level potential-COMM predicate
over two `EventLogIndex`es and has no ancestry input. The qualification belongs in
`MergeScope::merge`, where the DAG ancestry map already exists. The formal statement is Law 17f
(`spec/Rchain/Merging.lean`, `spec/Rchain/Laws/Chunk02.lean`).

## Why

A later block that installs a persistent receive consumes a datum produced in an earlier block.
The persistent consume remains in `consumes_created_and_not_destroyed`, so `are_conflicting`'s
potential-COMM check flags the pair even though the earlier block is an ancestor and
`depends(later, earlier)` is already true. In a fringe merge the earlier block is in the final
scope, so the later chain became incompatible with a finally accepted chain, was rejected, and
`finalised_floor` refused the merge. The floor was correct: dropping a finalised write would have
been worse. The relation was wrong. The same false conflict can drop a chain silently in a
conflict merge, where there is no finalised floor.

The order-qualified relation keeps both sides of the safety argument:

- ordered interference remains a dependency, so rejection still propagates to everything built on
  it;
- genuine concurrent interference remains a conflict and goes through the existing deterministic
  resolution;
- duplicate deploy ids still conflict even when one host saw the other.

## What changed

- `casper/src/merging.rs` adds `EventRelations`, using the scoped `MergeScope::ancestry` map. It
  defines conflict as shared id or incomparable interference, and dependency as the existing
  event-log dependency or ordered interference. Same-block chains are ordered by deploy ordinal.
- `MergeScope::merge` uses that relation for `compute_relation_map_for_merge_set`, alongside
  `NativeRelations`. Proposal, validation and replay all use `MergeScope::merge`.
- `DeployChainIndex::deploys_are_conflicting` is left unchanged for its other callers; only the
  shared-id part is factored into a helper.

## Recovery and compatibility

The refused merge wrote nothing, and `rejectedDeploys` is empty below the wedge. No state
migration or DAG rewrite is required: a binary carrying the new relation re-derives the stored
fringe and can produce the next block. This is the recovery path short of a new genesis.

This is a **consensus-rule change**, in the same class as Law 17e. Old and new binaries can select
different accepted sets at a merge, so a chain must upgrade its validators together; this is not a
rolling patch. No block-version schedule row is added here: a single compiled activation height
cannot both activate at the next height of an already-wedged chain and remain above the history of
every other chain. The release note must state the lockstep requirement.

## Operator visibility

#764 carries the `/health` diagnostic; it does not change the `/api/status` response.
The indicator is a process-local observation of a proposal refusal, not evidence of recovery.
It clears after the announcement callback for an accepted local proposal returns, or on restart.
The consensus fix does not depend on that flag.

## Non-claims

The Lean model abstracts an event log to the two created-and-not-destroyed sets the potential-COMM
check reads and the consumed-produce set that gives the dependency. It proves the relation and
propagation shape, not the whole `EventLogIndex`. The Rust fixtures pin the real predicate and
merge path, including the persistent-receive shape and the concurrent and duplicate-id negative
controls.
