# Decision record: keep the reverse join until the last waiter leaves (#765)

**Status: implemented on PR #767 (`research/765-rholo-review`), with Law 130 added to the Lean
register on `fix/767-lean-join-cleanup`, and hardened on PR #777 (semantic contract suite, atomic
ordinary settlement, explicit cleanup-mode construction and boundary waiter-shape validation, finite
model and JSONL trace check); the corrected rule is not activated (Legacy remains the default).**
This record answers [rhovision-org/rholo#765](https://github.com/rhovision-org/rholo/issues/765) and
records the semantic rule its fix must have before any release turns it on.

## Why this record exists

On a run of #765's term

```rholang
new stdout(`rho:io:stdout`), ex1 in {
  for (@a <<- ex1) { stdout!("A") } | for (@a <<- ex1) { stdout!("B") } | new n in { ex1!(*n) }
}
```

only `"A"` printed. The first peek's COMM removed the shared reverse join entry from the ordinary
join index although the second peek was still in the continuation row, so the next produce could
not find the second waiter. The rule being changed is consensus-visible execution, not a local
optimisation, so it is stated as a law and mirrored in the Rust implementation.

## Decisions

1. **The rule is an index invariant, not a special case for peeks.** The ordinary reverse join
   index names a waiter group on every channel of that group exactly while the group's ordinary
   continuation row is non-empty. A match removes the join from all of the group's channels iff
   the ordinary row becomes empty. `PreserveWaiting` implements that rule; `Legacy` keeps the old
   unconditional removal. The installed continuation's row and join index are separate and are
   never touched by an ordinary match.
2. **Law 130 is a new RSpace law, not an amendment to Laws 7, 8, 9, 11 or 95.** None of those
   models the runtime join table: Law 7 is the join key, Law 8/11 are COMM identity and replay
   agreement, Law 9 is the merge-time state-change map, and Law 95 is replay-record order and
   one-datum persistence. `spec/Rchain/RSpace/JoinCleanup.lean` models the waiting rows, both
   indices, and the produce/re-produce transition, and proves the invariant for `PreserveWaiting`
   together with the `Legacy` falsifier and the never-drop leak control (Law 130a) and the
   serve-every-peek/datum-survival/schedule clauses (Law 130b). The flat process model stays
   peek-free; `Surface.lean` names that boundary.
3. **The release gate stays separate.** `JOIN_CLEANUP_INTRODUCED_IN` remains `None`, so every
   height currently selects `Legacy`. A release must bind the constant to a scheduled version
   (which the compile-time assertions require to postdate v1 and name an activation row). Tests
   exercise the corrected block path through a `RuntimeManager` `JoinCleanupPolicy::Force`
   builder; production constructs `Schedule`. A forced policy is not a release mechanism.
4. **The mode is chosen by the executed block's height on every path.** Proposer play,
   validation/replay, reconstruction and reporting use the manager's policy for the block height,
   and `replay_compute_state_with` refuses a replay runtime whose mode disagrees with that height.
   Exploratory deploy uses the protocol height of the snapshot it reads: `b.block_number` for a
   pre-state simulation and the following block's height `b + 1` for a post-state simulation.
5. **The hot-store removal result is explicit.** `remove_continuation` returns
   `ContinuationRemoval::{Removed { ordinary_row_empty }, InstalledUntouched, Missing}` instead of a
   boolean, and the cleanup guard is the single `JoinCleanupMode::removes_join` function shared by
   play and replay. An installed or missing index cannot supply a placeholder emptiness. PR #777
   makes ordinary settlement one operation (`HotStore::settle_ordinary_continuation`): it locks the
   continuation row and all join-channel shards together, verifies the selected waiter's `Consume`
   identity, removes that waiter and applies the mode's join cleanup under those locks; play and
   replay call the same `settle_ordinary_match`.
6. **No historical repair.** The fix changes future execution and replay of blocks at or after
   activation; waiters already stranded in historical state are not repaired, and no DAG rewrite
   is part of this change.

## Recovery and compatibility

No state migration is required: a refused merge or a stranded waiter wrote data the corrected
rule reads differently, but the rule is a pure function of the height schedule. Mixed-version
validator quorums will accept different states once an activation height is set, so activation is
a hard-fork release decision, not a mixed-fleet rollout. Because the constant is `None` today,
this PR adds the rule and the formal tie without choosing that release.

## Non-claims and verification

The model abstracts patterns to "matches" and channels to finite keys; PR #777 extends it to
multi-channel join keys, arbitrary waiter kinds and explicit match selection, not the full Rholang
matcher. The executable differential is `spec/conformance/join_cleanup.jsonl`, checked against the
Lean model by `Rchain.JoinCleanupCheck`; the kernel theorems and the trace check are reported
separately. It does not claim to alter
content-addressed waiter selection, the cost model, or the replay-order law. The committed
witnesses are the RSpace unit/property tests, the `rholang/tests/execution.rs` runtime-pair tests,
the `casper/src/runtime_manager.rs` policy tests, and the block-path test
`casper/tests/join_cleanup.rs::block_path_serves_both_peeks_under_preserve_waiting`, with the
below-activation `Legacy` control. Evidence and exact commands are recorded under
`spec/audit/evidence/issue-765-20261219/`.
