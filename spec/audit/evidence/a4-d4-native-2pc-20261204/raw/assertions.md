# D4 assertions and where each is exercised

Local, loopback run at source `61fc486500f14ac42b6c81245bdd3f6502822b13`. Each line names the
assertion and the test that makes it falsifiable.

1. **Two gated participants, commit with conservation.**
   `gateway_commits_a_two_shard_transaction_and_records_the_decision` (committed, two ready votes,
   durable record); `gateway_moves_the_escrow_on_every_leg` (coordinator 70/60 and destination
   30/40 on `/root` and `/root/child`, each shard's total 100);
   `two_shard_2pc_commits_all` and `two_shard_2pc_replay_rederives_the_post_state_hash` (production
   phase terms through the block pipeline re-derive the play post-state).
2. **Abort with conservation and compensation.**
   `gateway_aborts_every_leg_when_one_cannot_prepare` (short child vault; both shards back to their
   opening totals, destination absent); `two_shard_2pc_aborts_all_when_a_leg_fails`;
   `an_aborted_transaction_refunds_the_escrow_and_leaves_a_terminal_receipt` (node route: aborted
   record, root ready / child abort, terminal receipt; a follow-up small transaction commits, so the
   root prepare was refunded).
3. **Conflicting requests.**
   `conflicting_transactions_cannot_both_commit` (two distinct `txn_id`s for the same 70 REV on
   `/root`; the first commits, the second abort votes, the destination moved exactly once and the
   shard total is 100).
4. **Crash after the durable decision.**
   `a_failed_phase_two_leaves_the_decision_intact` (a rejected commit does not undo `Committed`; the
   leg is `Pending` and the record is incomplete);
   `a_terminal_commit_is_retried_until_every_leg_confirms` (a gateway reconstructed over the same
   ledger and participant state re-drives phase two and completes);
   `a_decision_that_cannot_be_written_sends_no_phase_two`.
5. **Ambiguous replies.**
   `a_leg_whose_reply_never_arrives_times_out` (silence is an abort vote with a reason);
   `a_timed_out_prepare_receives_the_abort` (the abort reaches the attempted, escrow-locking leg).
   These model silence/timeout, not duplicate or corrupt messages.
6. **Membership-change recovery.**
   `recover_in_flight_refuses_a_leg_that_left_the_membership` and
   `a_ready_leg_on_a_non_member_shard_is_stranded` / `an_attempted_leg_without_a_vote_is_stranded`
   (the obligation is identified); `a_node_refuses_to_start_with_an_obligation_on_a_shard_it_no_longer_has`
   (the node refuses the start by name). The re-add/start/let-recovery-finish procedure is the
   documented operator path.
7. **Final receipts.**
   `a_committed_transaction_is_a_terminal_receipt_across_a_node_restart` (same data directory, fresh
   ports: the record is served unchanged, a re-submitted identical request returns it, and the
   in-flight list is empty); `gateway_is_idempotent_under_txn_id` (a terminal record is returned and
   no participant is contacted); `concurrent_calls_for_one_txn_id_open_the_transaction_once`.
8. **Recovery race regression (found while building the witness).**
   `recovery_resumes_the_record_under_the_lock_not_the_stale_snapshot` (a stale `Proposed` snapshot
   is not driven over a completed record; no second prepare reaches either participant).
9. **Escrow versus generalized.**
   The only leg type is `(shardId, amount, to)` REV escrow; `rho:txn` is the only participant. The
   scope and non-claims are `docs/src/contributor/native-2pc.md`. No generalized read/write leg
   exists to test.
