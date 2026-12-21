# Decision record: keep the reverse join until the last waiter leaves (#765)

**Status: implemented on PR #767 (`research/765-rholo-review`), with Law 130 added to the Lean
register on `fix/767-lean-join-cleanup`, and hardened on PR #777 (semantic contract suite, atomic
ordinary settlement, explicit cleanup-mode construction and boundary waiter-shape validation, finite
model and JSONL trace check). The corrected rule is the production rule from genesis; this is a
pre-mainnet network and the network will be reset rather than migrated.**
This record answers [rhovision-org/rholo#765](https://github.com/rhovision-org/rholo/issues/765) and
records the semantic rule its fix must have.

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
   unconditional removal only as the formal/test counterexample falsifier. The installed
   continuation's row and join index are separate and are never touched by an ordinary match.
2. **Law 130 is a new RSpace law, not an amendment to Laws 7, 8, 9, 11 or 95.** None of those
   models the runtime join table: Law 7 is the join key, Law 8/11 are COMM identity and replay
   agreement, Law 9 is the merge-time state-change map, and Law 95 is replay-record order and
   one-datum persistence. `spec/Rchain/RSpace/JoinCleanup.lean` models the waiting rows, both
   indices, and the produce/re-produce transition, and proves the invariant for `PreserveWaiting`
   together with the `Legacy` falsifier and the never-drop leak control (Law 130a) and the
   serve-every-peek/datum-survival/replay-agreement clauses (Law 130b). The flat process model stays
   peek-free; `Surface.lean` names that boundary.
3. **No activation gate.** There is no `JOIN_CLEANUP_INTRODUCED_IN` constant and no
   `JoinCleanupPolicy`: the network is pre-mainnet and will be reset, so the corrected rule is the
   production rule from genesis (`JOIN_CLEANUP_MODE = PreserveWaiting`). `Legacy` is retained only
   in the finite/Lean models and their tests as the falsifier counterexample.
4. **Every path uses the same rule.** Proposer play, validation/replay, reconstruction, reporting
   and exploratory deploy all construct their spaces with `JOIN_CLEANUP_MODE`; there is no
   height-dependent mode selection. Exploratory deploy therefore has no protocol-height variant.
5. **The hot-store removal result is explicit.** `remove_continuation` returns
   `ContinuationRemoval::{Removed { ordinary_row_empty }, InstalledUntouched, Missing}` instead of a
   boolean, and the cleanup guard is the single `JoinCleanupMode::removes_join` function shared by
   play and replay. An installed or missing index cannot supply a placeholder emptiness. PR #777
   makes ordinary settlement one operation (`HotStore::settle_ordinary_continuation`): it locks the
   continuation row and all join-channel shards together, verifies the selected waiter's `Consume`
   identity, removes that waiter and applies the cleanup rule under those locks; play and replay
   call the same `settle_ordinary_match`.
6. **No historical repair.** Pre-mainnet history is discarded by the reset rather than migrated;
   waiters already stranded in pre-reset state are not repaired, and no DAG rewrite is part of
   this change.

## Recovery and compatibility

No state migration is required: the pre-mainnet network resets from a new genesis, and every block
of the new chain executes the corrected rule from height 0. Operators must not run this binary
against a pre-reset store; the old chain's history is abandoned rather than replayed.

## Non-claims and verification

The model abstracts patterns to "matches" and channels to finite keys; PR #777 extends it to
multi-channel join keys, arbitrary waiter kinds and explicit match selection, not the full Rholang
matcher. The executable differential is `spec/conformance/join_cleanup.jsonl`, checked against the
Lean model by `Rchain.JoinCleanupCheck`; the kernel theorems and the trace check are reported
separately. It does not claim to alter
content-addressed waiter selection, the cost model, or the replay-order law. The committed
witnesses are the RSpace unit/property tests, the `rholang/tests/execution.rs` runtime-pair tests,
the `casper/src/runtime_manager.rs` production-rule test, and the block-path test
`casper/tests/join_cleanup.rs::block_path_serves_both_peeks_under_preserve_waiting`. The `Legacy`
negative controls remain in the finite/Lean model tests. Evidence and exact commands are recorded under
`spec/audit/evidence/issue-765-20261219/`.
