# A5 OCapN membrane slice 2 witness (2026-12-05)

**Issue:** [#713](https://github.com/rhovision-org/rholo/issues/713) (A5, parent #688).
**Gate:** `A5-OCAPN-MEMBRANE-SLICE` (D5 remains **partial**).
**Evidence:** `spec/audit/evidence/a5-ocapn-membrane-20261205/`.
**Source:** `c05b24437c070b7c7488b859726f37a804b24ffc`; binary `target/debug/rnode`
`4f3c44cb8c6703470a1ce527da28620e4ef3c6adaa09ff02a17e066945f13540`.

## Run

Local loopback, one host, debug build, one test process at a time. Reproduce with
`tools/ocapn-membrane-drill.sh`; it writes `target/a5-ocapn-membrane/` and exits non-zero on any arm
failure.

```sh
cargo test -p rchain-node --lib api::ocapn -- --test-threads=1 --nocapture
cargo test -p rchain-node --lib web::http -- --test-threads=1 --nocapture
cargo test -p rchain-casper --lib shard_invoke -- --test-threads=1 --nocapture
cargo test -p rchain-node --test ocapn_membrane -- --test-threads=1 --nocapture
cargo test -p rchain-node --test ocapn_listener -- --test-threads=1 --nocapture
cargo test -p rchain-node --test ocapn_two_nodes -- --test-threads=1 --nocapture
cargo test -p rchain-node --test deploy_block -- --test-threads=1 --nocapture
```

The numeric budget tests are unit tests in `node/src/api/ocapn.rs`; the revocation-route tests are in
`node/src/web/http.rs`; the builder test is in `casper/src/shard_invoke.rs`. They need no node, and
the drill runs them so the evidence carries them rather than citing a development run.

## Topology

Each membrane arm starts one in-process standalone node with the OCapN listener on
`tcp-testing-only`, a funded deployer key and `propose-on-deploy`, then dials it with a fresh session
key — the listener tests' own shape, so a foreign-peer path rather than the node's API. The
native-path arm starts the same node with **all four** OCapN listener options unset and the dial route
off.

## What was run

| Clause | Test |
| --- | --- |
| The published ERTP object exposes exactly `makeIssuerKit` and `getRevIssuer` | `api::ocapn::tests::the_published_ertp_contract_exposes_only_its_two_arms` |
| A denied method is refused before a deploy; the refusal names the capability and allowed set | `a_denied_method_is_refused_before_a_deploy_and_names_the_allowlist` |
| A returned issuer keeps its contract's arms | `a_returned_issuer_answers_its_own_arms` |
| One capability cannot take another's share | `api::ocapn::tests::one_capability_cannot_spend_anothers_share_of_the_bridge_budget` |
| One session cannot spend the whole bridge budget | `api::ocapn::tests::one_session_cannot_spend_the_whole_bridge_budget` |
| A session's registering calls are bounded | `api::ocapn::tests::a_session_registration_bound_names_the_session` |
| The node's registering calls are bounded | `api::ocapn::tests::the_node_wide_registration_bound_refuses_and_names_the_limit` |
| A delivery with no session is refused | `api::ocapn::tests::a_delivery_without_a_session_is_refused` |
| A revoked facet refuses new operations; finalized state stays readable | `a_revoked_facet_refuses_new_operations_while_finalized_state_stays_readable` |
| Revoke route validation and listing | `web::http::tests::ocapn_revoke_is_404_without_a_bridge`, `ocapn_revoke_records_and_lists_a_capability`, `ocapn_revoke_refuses_an_empty_or_ambiguous_request` |
| Native deploys work with every CapTP listener disabled | `native_deploys_succeed_with_every_captp_listener_disabled` |
| The registering builder checks the method literal | `shard_invoke::tests::a_registering_method_that_would_close_its_literal_is_refused` |
| The existing per-capability contention is unchanged | `ocapn_listener::two_sessions_contend_for_one_capabilitys_share_and_one_gets_nothing` |
| The bridge still answers from a block | the remaining `ocapn_listener` suite (12 tests) |

## Findings while building the witness

1. **The registering builder did not apply the method `check_renderable` rule.** `invoke_term` has
   always checked a method before printing it into a signed term; `invoke_member_term` printed the
   peer-chosen method unchecked. The published allowlist means only a static safe literal reaches the
   builder now, but the builder should not depend on its caller — it checks the method directly, and
   the refusal names the method.
2. **The per-session bound is per connection, not per peer.** The key is the node's fresh session
   public identifier (`own_pi`), threaded through `ExportView`. A peer that reconnects gets a fresh
   allowance. This is a resource bound on one connection; it threads no deployer identity and changes
   nothing about `deployerId` or who pays. The reconnect-resistant bound is the Law 63a / AUDIT C221
   relay work, which this slice does not do.
3. **The registration cap is process-lifetime and does not delete entries.** 64 registering calls per
   session and 8,192 per node process; past either, the call is refused with a named reason. A
   restart resets the counter, not the chain entries. This bounds growth; it does not close C221.
4. **Revoking the published ERTP name does not revoke a purse already returned.** They are different
   facets: the purse's target is the registry URI the registering deploy minted. Revoking the purse's
   URI (or `all`) is a separate act. That is the intended "finalized effects and already-held
   capabilities remain readable" semantic, not an omission.
5. **Returned objects are not statically allowlisted.** A per-kind map (`issuer`, `purse`, …) would
   have to track ERTP's arms and would fail closed on a legitimate arm it did not know. Returned
   capabilities are governed by their contract's own arm dispatch; the published surface is the
   attenuation claim.
6. **The capability share is charged before the session share.** The existing W-N8-02 contention
   arm expects the second asker to draw the *capability's* sentence; charging the session first spent
   the session token on the refused call and changed that test's observable. The order is now
   capability → session → node, so the common refusal spends only the bucket it names.
7. **The conformance fixtures are not `ChainCapability`.** The allowlist and the registration bounds
   do not touch them; the 24/24 conformance transcript is unaffected by this slice.
8. **The recorded rows stand.** W-N8-02 (the spend bound is not per peer) remains CONFIRMED: the new
   bound is per connection and resets on reconnect. W-N8-04 (a peer that proved nothing is handed a
   kit) remains CONFIRMED: `makeIssuerKit` is one of the two allowed arms. AUDIT C221 remains closed
   by decision — the relay is the fix; the registration cap is a bound on the residual, not a
   dissolution of the liability.
9. **The witnesses must not race the capability share.** CI runs the test binary with the default
   parallel scheduler; a deploy and its block can complete inside the one-per-second refill, so a
   second call on the same returned capability drew the share's refusal instead of the property
   under test. The witnesses now wait the refill explicitly before a same-capability repeat. The
   recorded drill used `--test-threads=1`, where block latency already exceeded the window; the
   sleeps make both schedules deterministic, and the membrane behaviour is unchanged.

## Evidence

`spec/audit/evidence/a5-ocapn-membrane-20261205/` (gate `A5-OCAPN-MEMBRANE-SLICE`, locality
`local-devnet`): `raw/assertions.md`, `raw/command.txt`, `raw/result.txt`, the four suite logs,
`raw/source-sha.txt`, `raw/binary-sha256.txt`, `raw/test-binaries.txt`. Packed with
`tools/evidence-pack.py` and verified with `--require-pins`; `execution_proven` is false.

The foreign controls are cited, not re-run: `spec/audit/evidence/ocapn-conformance/` (the OCapN
project's Python suite, 24/24) and `spec/audit/evidence/ocapn-noise/` (Agoric's Noise core). They
remain the independent interoperability evidence, and they are not a live session-level foreign
`noise` peer.

## Non-claims

- One local loopback host, debug build; not a multi-host, multi-validator or production-timing result.
- **D5 remains partial.** Attenuation, bounds, revocation and native-path isolation are witnessed; a
  published session-level foreign `noise` peer and an independent interop control beyond the cited
  conformance/Noise runs are still missing.
- No session-to-deployer binding (Law 63a / AUDIT C221, closed by decision); the per-session bound is
  per connection, not per peer, and a reconnect resets it.
- No registry GC; registration growth is bounded and refused, never deleted; the node-wide counter is
  process-lifetime.
- Revocation is in-memory and node-local; it is cleared by a restart and does not revoke peer-held
  descriptors, registry entries, blocks or receipts.
- No returned-object method allowlist; returned capabilities keep their contract's arms.
- No consensus, genesis, block-format, reducer or system-process change; no RC arm; no D7 change.
