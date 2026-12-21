# Issue #765 — reverse join cleanup and peek service (Law 130)

Evidence for PR #767's Lean Law 130 and the Rust tie.

## Red before / green after

- Legacy rule (`JoinCleanupMode::Legacy`, the shipped default): two peeks on one channel and one
  send print only one result; the first match removes the shared reverse join while the second
  waiter remains in the row. Reproduced by
  `rspace::tests::legacy_join_cleanup_strands_a_remaining_waiter` and
  `property_tests::law130_legacy_cleanup_orphans_a_remaining_waiter`, and as the below-activation
  block control `casper/tests/join_cleanup.rs::block_path_stays_legacy_below_activation`.
- Corrected rule (`JoinCleanupMode::PreserveWaiting`): both peeks are served once and the datum
  remains. Witnessed by
  `rholang/tests/execution.rs::two_waiting_peeks_keep_one_published_datum_in_play_and_replay`,
  `three_waiting_peeks_each_wake_once_and_keep_the_datum`, and the block path
  `casper/tests/join_cleanup.rs::block_path_serves_both_peeks_under_preserve_waiting`
  (proposal/play, replay and reporting, with equal post-state roots).

## Lean

- `spec/Rchain/RSpace/JoinCleanup.lean`: Law 130a (`preserve_waiting_preserves_wellIndexed`,
  `join_removed_iff_row_empty`, `match_leaves_installed_untouched`,
  `legacy_orphans_a_remaining_waiter`, `never_drop_leaks`) and Law 130b
  (`peeks_all_served_once_and_datum_survives`, `legacy_two_peeks_cannot_serve_both`,
  `legacy_two_peeks_serves_only_one`, `replay_mirrors_play_cleanup`, `modeFor_*`).
- Register row: Law 130a/b in `spec/Rchain/Laws/Chunk09.lean`; register check at
  `lake build Rchain.LawsMain`: `130 laws, 192 entries, 10 axioms in the tree, all cited`.

## Commands run

```sh
cd spec && lake build Rchain.LawsMain
../tools/emit-lean-laws.sh
cd ..
cargo test -p rchain-rspace --lib
cargo test -p rchain-rholang --test execution
cargo test -p rchain-casper --test join_cleanup
cargo test -p rchain-casper --test reporting
cargo test -p rchain-casper --test exploratory_reply
cargo test -p rchain-casper --lib join_cleanup
cargo test -p rchain-casper --lib exploratory_post_state_simulation_uses_the_following_height
tools/emit-lean-laws.sh --check
tools/emit-lean-corpus.sh --check
tools/check-lean-conformance.sh --imports-only
tools/check-rust-witnesses.sh   # the 11 Law 130 witnesses on stdin
tools/emit-lean-counts.sh --check
python3 tools/check-inventory-coverage.py
cargo fmt --all -- --check
make check-docs
```

All passed (rspace 202 tests, execution 34, join_cleanup 2, reporting 1, exploratory_reply 5,
the 11 Law 130 witnesses). The full `tools/check-lean-conformance.sh` and the whole-register
Rust witness census are left to PR CI.

## Update 2026-12-21 — pre-mainnet reset

The follow-up to PR #767 removes the activation gate and the `Legacy` production path: the network
is pre-mainnet and resets from a new genesis, so production uses `PreserveWaiting` from height 0
(`JOIN_CLEANUP_MODE`). The below-activation schedule tests and the exploratory-height test from the
original record are retired; `Legacy` remains only as the finite/Lean falsifier counterexample. The
`modeFor_*` clauses and the schedule mirror were removed from Law 130b, and the runtime witness is
now `casper/src/runtime_manager.rs::production_join_cleanup_is_preserve_waiting`.
