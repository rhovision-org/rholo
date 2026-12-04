# Generalized 2PC — the invariants and their tests

Source `5e83580e0f` (branch `feat/688-a4-native-2pc`). The participant is the deployed
`examples/transactional-gate/TransactionalGate.rho`; the coordinator is `casper/src/gateway/`.

1. **A caller-authorized intent prepares, commits once, and applies once.**
   `generalized_txn.rs::a_caller_signed_intent_prepares_commits_and_applies_once`: prepare replies
   `ready`, commit replies `committed`, the gate reads `(1, 7)`, and a repeated commit reads the
   receipt without a second apply.
2. **A stale read is refused; an abort releases the reservation.**
   `generalized_txn.rs::a_stale_version_is_refused_and_an_abort_releases_the_reservation`: the aborted
   transaction's gate can be re-used by a new transaction at the same version, and a later prepare
   with `expectedVersion = 0` replies `("abort", "stale version")`.
3. **A conflicting reservation is refused.**
   `generalized_txn.rs::a_conflicting_reservation_is_refused`: while one transaction holds the gate,
   a second prepare replies `("abort", "resource already reserved")`; the first commits and the value
   moved once.
4. **A wrong caller signature, a foreign coordinator, or a wrong decision digest changes nothing.**
   `generalized_txn.rs::an_unauthorized_caller_or_coordinator_changes_nothing`: prepare with a
   signature over a different intent is refused; a commit signed by another key is refused as "not
   the reserved coordinator"; a commit from the right key over a different digest is refused as a
   bad coordinator signature; the gate still reads `(0, 0)`.
5. **The gateway drives the invoke leg on the right shard, and a conflict has one winner.**
   `gateway_generalized.rs::the_gateway_commits_a_two_shard_generalized_transaction` (both gates read
   `(1, 5)` and `(1, 7)`);
   `gateway_generalized.rs::a_conflicting_generalized_transaction_cannot_both_commit` (exactly one
   committed, both gates show that one delta).
6. **A commit that failed after the decision is re-driven once on restart.**
   `gateway_generalized.rs::a_commit_that_failed_after_the_decision_is_redriven_once_on_restart`: the
   record is `Committed` with a pending child leg; a gateway reconstructed over the same ledger and
   participant state completes it; the child gate reads `(1, 7)`.
7. **A timed-out prepare is compensated.**
   `gateway_generalized.rs::a_timed_out_generalized_prepare_is_compensated`: the child prepare
   executes but its reply is lost; the coordinator aborts every attempted leg; the gate reads
   `(0, 0)` and a new transaction then commits `(1, 3)`.
8. **The admin route accepts the caller-signed invoke leg and returns the committed receipt.**
   `node/tests/generalized_txn.rs::the_admin_route_coordinates_a_generalized_transaction`: the
   participant is installed by an ordinary signed deploy, the admin `POST /api/v1/txn` with
   `kind:"invoke"` commits, and a re-submitted terminal request returns the same record.
9. **The model.** `spec/Rchain/Generalized2PC.lean` states and proves: a prepare without a caller
   authorization is `none`; a stale or conflicting prepare is `none`; a commit without a coordinator
   authorization is `none`; a commit applies the reserved delta once and clears the reservation; a
   second commit is refused; an abort releases only its own reservation.
