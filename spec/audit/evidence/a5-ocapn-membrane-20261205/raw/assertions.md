# Assertion map — A5 OCapN membrane slice 2

Source `c05b24437c070b7c7488b859726f37a804b24ffc`; binary
`4f3c44cb8c6703470a1ce527da28620e4ef3c6adaa09ff02a17e066945f13540`.

| Assertion | Where |
| --- | --- |
| The published ERTP object accepts `makeIssuerKit` and `getRevIssuer` and refuses anything else with a refusal naming the capability and the allowed set | `membrane_unit.log` — `api::ocapn::tests::the_published_ertp_contract_exposes_only_its_two_arms` |
| One capability cannot spend another's share of the bridge budget | `membrane_unit.log` — `api::ocapn::tests::one_capability_cannot_spend_anothers_share_of_the_bridge_budget` |
| One session cannot spend the whole bridge budget; a second session is served | `membrane_unit.log` — `api::ocapn::tests::one_session_cannot_spend_the_whole_bridge_budget` |
| A session's registering calls are bounded and the refusal names the session | `membrane_unit.log` — `api::ocapn::tests::a_session_registration_bound_names_the_session` |
| The node's registering calls are bounded and the refusal names the node | `membrane_unit.log` — `api::ocapn::tests::the_node_wide_registration_bound_refuses_and_names_the_limit` |
| A delivery with no session has no budget and is refused | `membrane_unit.log` — `api::ocapn::tests::a_delivery_without_a_session_is_refused` |
| A returned object's method name is still length-bounded | `membrane_unit.log` — `api::ocapn::tests::a_returned_object_accepts_its_own_arms_and_refuses_an_oversized_name` |
| A revoked facet refuses and revoking all refuses every facet (unit policy) | `membrane_unit.log` — `api::ocapn::tests::revocation_refuses_a_facet_and_then_the_whole_bridge` |
| The revoke route is 404 without a bridge, records and lists a capability, and refuses an empty or ambiguous request | `http_revoke.log` — `web::http::tests::ocapn_revoke_*` |
| The registering builder refuses a method that would close its literal | `shard_invoke.log` — `shard_invoke::tests::a_registering_method_that_would_close_its_literal_is_refused` |
| A denied method is refused before a deploy: the break arrives inside 5 s and the chain height does not move; a quote-bearing method is treated as just another denied method | `ocapn_membrane.log` — `a_denied_method_is_refused_before_a_deploy_and_names_the_allowlist` |
| A returned issuer still answers `getAmountMath` and `makeEmptyPurse`, and a purse it returns answers `getCurrentAmount` | `ocapn_membrane.log` — `a_returned_issuer_answers_its_own_arms` |
| A revoked facet refuses new operations while finalized blocks and an already-returned purse stay readable; revoke-all stops the purse too; the listing reports it | `ocapn_membrane.log` — `a_revoked_facet_refuses_new_operations_while_finalized_state_stays_readable` |
| Native deploys succeed with every CapTP listener disabled | `ocapn_membrane.log` — `native_deploys_succeed_with_every_captp_listener_disabled` |
| The existing per-capability contention still refuses exactly one session | `ocapn_listener.log` — `two_sessions_contend_for_one_capabilitys_share_and_one_gets_nothing` |
| The bridge still answers chain calls from a block, and the transports still work | `ocapn_listener.log` (12 tests), `ocapn_two_nodes.log` |
| Ordinary deploys still land in a block | `deploy_block.log` |
