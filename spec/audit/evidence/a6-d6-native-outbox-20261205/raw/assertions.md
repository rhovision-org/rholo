| Assertion | Where |
|---|---|
| A deploy records an immutable intent atomically with a native effect; both are readable at the finalized post-state, and the writer's index key is the worker's. | `casper_intent.log`: `the_outbox_intent_and_its_native_effect_land_in_the_same_post_state` |
| An un-crossable payload, a bad locator and a conflicting re-use of the operation key are refused with no state written; a duplicate is idempotent; the 65th intent in a block is refused; the write is priced. | `rholang_unit.log`: `the_crossable_rule_names_each_refusal`, `outbox_enqueue_refuses_a_conflicting_payload_without_writing`, `outbox_refuses_the_sixty_fifth_intent_in_one_block`, `outbox_enqueue_replies_the_key_and_height_and_charges_the_write` |
| The consensus validator and the CapTP bridge accept exactly the same values. | `par_value.log`: `the_consensus_outbox_validator_agrees_with_the_captp_bridge` |
| The worker writes `Pending` before I/O, reuses the operation key, keeps a refusal terminal, holds an unfinalized block, and resumes without duplicate records. | `casper_unit.log`: the `outbox::worker::tests` arms |
| The delivery ledger survives a reopen; the cap refuses a new record and allows an update; a non-canonical record is refused. | `casper_unit.log`: the `outbox::ledger::tests` arms |
| A finalized intent is delivered exactly once to the fixture peer. | `outbox_e2e.log`: `an_enqueue_commits_and_the_worker_delivers_it_exactly_once` |
| A lost reply is retried under the same key and the peer applies once (its log shows `duplicate`). | `outbox_e2e.log`: `a_lost_reply_is_retried_and_the_peer_applies_once` |
| A foreign refusal is terminal and the intent's block stays finalized. | `outbox_e2e.log`: `a_foreign_refusal_leaves_native_finality_untouched` |
| An unreachable peer leaves the intent pending while the block stays final. | `outbox_e2e.log`: `an_unreachable_peer_holds_the_intent_while_the_block_stays_final` |
| With the worker disabled, the intent is still committed and the status route is absent. | `outbox_e2e.log`: `the_worker_disabled_leaves_the_intent_committed_and_no_route` |
| A SIGKILLed node resumes the committed intent; the restarted, persistent peer answers the retry as a duplicate and applies once. | `outbox_sigkill.log`: `a_sigkilled_node_resumes_the_committed_intent_without_resending_a_delivered_effect` |
| A fetched object can be delivered to after the fetch (the session no longer auto-releases an answer's imports). | `ocapn_round_trip.log`: `the_worker_shape_fetches_the_fixture_and_delivers_to_it` |
