# Decision record: the pre-genesis decisions split from #688

**Status: ratified. D-5 is final; D-1–D-4 are ratified and landed.
[#689](https://github.com/rhovision-org/rholo/issues/689) is closed.** This page is the single home for the five
decisions. [#688](https://github.com/rhovision-org/rholo/issues/688) remains the P2 architecture
roadmap for Part B (A0–A12, D1–D10); **its Part A closed on 2026-12-04** (see
[Part A close-out](#part-a-close-out-2026-12-04)), and it is not the place a decision closes.

## Why this record exists

#688 is a programme charter: a federation of autonomous domains, native interactions staying native,
CapTP reserved for foreign capability systems, explicit transaction coordination instead of implied
atomicity. The direction is sound, but a tracker of thirteen workstreams cannot close an irreversible
decision. The review on the issue separated the five decisions that must be taken **before the first
Mainnet genesis** from the roughly ninety percent of the programme that is post-Mainnet product work.

A decision here is closed in one of two ways:

- **landed** — code, tests, register rows and evidence in the tree; or
- **deferred** — a named owner, a date and a gate condition. A deferral is a dated obligation, not a
  roadmap line.

Everything in A2–A12 — packaged channel proxies, generalized read/write 2PC, standalone and observer
persistence, community publication, Mainnet anchoring, client packaging, foreign CapTP hardening —
adds no required arm to RC-1…RC-7. It is P2 and does not hold the release campaign.

## D-1 — deploy authorization binds to the shard's genesis

**Decision.** A deploy signature is computed over a domain-separated preimage:

```
u16 tag_len || "rchain-deploy-signature-v1" || 1-byte domain kind || 32-byte domain || DeployData
```

The domain is the shard's genesis block hash. Block 0 is signed and verified under a separate
`GenesisBuild` domain, because the block hash does not exist while the genesis is being assembled.
A deploy signed for one genesis does not verify under another, so the same key, term and shard name
cannot be replayed across independent networks.

**Why it is irreversible.** Signatures, deploy ids and replay validity are #51 category A. Changing
them after a genesis invalidates accepted history; the cheapest time is before the first genesis.

**Acceptance.** The domain-bound verification tests, a golden preimage vector, Law 84a with its Lean
declaration, Rust witness and falsifier, and a #51 category-A entry. The client surface must expose
the genesis hash (`genesisHash` on status; `rnode deploy --genesis-hash`) — a signer that cannot
learn the domain cannot sign.

**What it does not claim.** It does not bind off-chain metadata, attachments' contents, or a
foreign CapTP session to a native deployer; those are separate boundaries.

## D-2 — 2PC obligations survive delivery and membership change

**Decision.** The coordinator records, durably, every leg it has attempted and every phase-two
outcome it has confirmed. A terminal decision is not "complete" until every attempted leg has
confirmed its phase two. Recovery re-drives incomplete records, and an abort is sent to **every
attempted leg**, not only the ones that voted ready. A participant that receives an abort before its
prepare writes a bounded tombstone, so the late prepare does not lock the escrow. A node refuses to
start if a membership change would remove the only route to an unconfirmed obligation.

**Why it is irreversible in part.** The tombstone changes replay state for an abort-before-prepare
sequence, so it is #51 category A. The coordinator record is node-local; its recovery changes are
not a fork.

**What remains, explicitly.** 2PC is blocking by construction if the coordinator is permanently lost
or a leg becomes unreachable. That is the classic blocking caveat, not a defect this record claims to
remove. The residual has an owner, a date and a gate: either add presumed-abort or a consensus
decision log before `rho:txn` carries value across sovereign operators, or record a dated decision to
keep the gateway a same-node primitive.

**Acceptance.** Phase-two retry and completion tests, abort totality, the startup membership guard,
and amendments to Laws 28, 98c, 99a, 99c and 100b. The residual is a named deferred row, not a
sentence in a chapter. The A4 protocol — the escrow witness, the generalized invoke leg, the two
signatures and the recovery race fixed while building them — is in
[native atomic transactions](native-2pc.md).

## D-3 — per-shard bootstrap from the checkpoint certificate

**Decision.** The shard identity in the sync protocol is the checkpoint certificate, not a field on
the fringe. `FinalizedFringe` stays shard-blind. The per-shard bootstrap gap is closed by making the
checkpoint surfaces shard-aware, not by changing the fringe format speculatively.

**Why evidence first.** The issue proposes adding `shard_id` to the fringe. The current code pins the
shard in `Checkpoint.shard_id`, verifies it before trusting a fringe, and isolates each shard's sync
lane. The likely blocker is that the checkpoint HTTP routes and source are hardwired to the primary
shard, so a child lane collects primary-shard attestations and can never certify its own checkpoint.
That is a node-local routing defect, not a protocol format decision. A cold-join regression test must
name the actual failure before any proto field is added.

**Acceptance.** A wiped non-primary shard joins from the bootstrap's certificate and advances its own
finalized height, as a committed regression test. If the test passes without a code change, close
D-3 as docs-only and keep the test. If it fails, fix the named surface. Add a `shard` field to the
fringe request only if the reproduction proves the response itself is ambiguous.

**Landed (2026-12-03).** `node/tests/shard_join.rs` is green: a two-node network whose genesis
master is the sole bonded validator (100 of 100 per lane, `autopropose`, so each lane finalises on
its own — Law 14a/Law 104) serves a certificate for `/root` and `/root/child`, and a wiped, unbonded
joiner restores the child lane to the certificate's anchor and reports the same genesis identity.
The live run also found and fixed the multi-shard sync defects that unit tests had not reached: a
non-owning member answering a state request with an empty page, an empty continuation added as a
walk key, the empty state committed in the validation window/join roots, and the unpinned joiner not
recording its deploy domain (Law 101e–g, Law 117's note). The run is recorded in
`spec/audit/evidence/d3-per-shard-bootstrap-20261203/`.

**What it does not claim.** General multi-shard production operation is not claimed; a
single-shard first Mainnet is unaffected.

## D-4 — the developer fee share activates without a hard fork

**Decision.** The genesis must commit a developer share of each deploy's burn and the reserve's
custody keys/quorum. A genesis with a zero share has no reserve and can never enable one without a
fork. The project release genesis sets an opt-in `require-developer-reserve` guard so a zero-share
genesis is refused; foreign operators may leave the guard off because it is project policy, not a
protocol rule. The `G655-FORKLESS-DEVREWARDS` gate closes only on a run that injects **service**
crashes (the off-chain driver and observer, never a validator signing key) and shows exactly-once
balances and one protocol version/finalized state on every node.

**Why it is irreversible.** `PosParams` is genesis state. The share that genesis commits is the
ceiling that can ever be reserved without a fork.

**Acceptance.** The crash census, the node-state census, a zero-share negative control, and the
external gate row moved to `met` only from the run's own `verdict.json`. The mechanism, post-genesis
service and live arms already exist; this decision closes the evidence, not the design.

**Landed (2026-12-04).** The 18-arm census passes on a four-validator production genesis plus one
independent observer; `G655-FORKLESS-DEVREWARDS` is `met`. The record is
`spec/audit/evidence/g655-forkless-devrewards-20261204/`: the reserve's 2-of-2 transfer plus a stated
top-up, a 125748 claim paid once to the anchor-resolved beneficiary, both epochs' observer/builder
roots and digests agreeing, the negative arms, a validator restart, a 128 = 128 benchmark, one
protocol identity and finalized block on every validator, and four injected service crashes
converging to exactly-once balances. The harness changes are described in
`spec/audit/forkless-developer-rewards-20261123.md`; none changes the reward protocol.

**What it does not claim.** It does not show any reward algorithm is economically sound or
collusion-resistant.

## D-5 — token domains are accounting identity, not a genesis asset

**Decision.** No token is issued at genesis; REV is the only native asset. Token 1 and Token 2 in
#688 are architectural placeholders for local and community accounting, not protocol assets. REV's
ERTP brand bytes are deliberately chain-independent; REV's identity as an asset is the genesis and
accounting domain, not the brand constant. Any future protocol token identity must bind
`(genesis identity, token_id)` at genesis, and cross-domain accounting must key on both. An identical
token id on another domain is a different asset.

**Why it is docs-only.** There is no token-issuance mechanism in the tree and none is required for
the first Mainnet. The risk is not a missing feature; it is an accounting claim that silently
conflates two domains. The rule is recorded now so the future feature cannot choose the weaker
identity by accident.

**Acceptance.** This section and the ERTP notes in [the node ERTP page](../node/ertp.md) and [the
developer ERTP page](../developer/ertp.md). No code, no law row.

## Fork classification

| Decision | Classification | Why |
| --- | --- | --- |
| D-1 | **#51 category A** | Signatures, deploy ids, replay validity |
| D-2 abort tombstone | **#51 category A** | Replay state for abort-before-prepare |
| D-2 coordinator recovery | Node-local | The decision record is not consensus state |
| D-3 checkpoint routing | Node-local | No consensus rule or wire format changes |
| D-3 fringe field (only if proven) | #51 category B | Sync request extension |
| D-4 genesis guard | None | Opt-in genesis policy; the share mechanism already exists |
| D-5 | None | Decision only |

## Sequencing

The RC claims do not require D-1 or D-2, but D-1 changes the genesis hash. If the public-fleet
campaign has not started, land D-1/D-2 first so the fleet runs on final bytes. If it has started, do
not interrupt it: run the campaign on the current candidate, land D-1/D-2 into the next coordinated
genesis, and re-run candidate-pinned arms. D-3 and D-4 are campaign-safe and can proceed in parallel.

## Corrections this record makes

- **Law 26c is retired.** The RNG seed and unforgeable names are **not** shard-scoped in this port
  (`rholang/src/reduce.rs`, `casper/src/tools.rs`). The sentence to the contrary in
  [the cross-shard chapter](../formal/cross-shard-transactions.md) is stale and is corrected with
  D-3/D-2.
- **A locked escrow can be held after a lost route.** The same chapter's unqualified claim that a
  participant is never left holding its escrow is true only while the coordinator can still reach the
  participant's shard. D-2's guard closes that case; the blocking caveat on permanent coordinator
  loss remains.
- #33 and #428 are historical records, not current live gates.

## Ownership

| ID | Owner | Target | Status |
| --- | --- | --- | --- |
| D-1 | @patrickmockridge | 2027-01-28 | **landed** — deploy-domain binding and the per-shard genesis pin (#693, #697) |
| D-2 | @patrickmockridge | 2027-02-11 | **landed** — phase-two retry and the `stranded_legs` startup refusal (#695); residual D-2R |
| D-2R | @patrickmockridge | 2027-02-11 | **deferred**: add presumed-abort (or a consensus decision log) before `rho:txn` carries value across sovereign operators, or record a dated decision to keep the gateway a same-node primitive |
| D-3 | @patrickmockridge | 2026-12-24 | **landed** — the live two-node cold join is green; evidence `spec/audit/evidence/d3-per-shard-bootstrap-20261203/` |
| D-4 | @jimscarver + @patrickmockridge | 2027-02-25 | **met** — the 18-arm census passes on a four-validator production genesis; evidence `spec/audit/evidence/g655-forkless-devrewards-20261204/` |
| D-5 | @patrickmockridge | 2026-12-10 | **final** |

**Part B pre-Mainnet pulls (not decisions).** Four Part B items are pulled forward as optional,
non-gating work: A2's client/SDK channel subset ([#711](https://github.com/rhovision-org/rholo/issues/711)),
A5's foreign-membrane qualification ([#713](https://github.com/rhovision-org/rholo/issues/713)),
A10's standalone durability and observer succession ([#712](https://github.com/rhovision-org/rholo/issues/712))
and A6's native/foreign async outbox ([#740](https://github.com/rhovision-org/rholo/issues/740)).
They add no RC-1…RC-7 arm, create no D row, and do not alter D-1…D-5 or D-2R. A10's first slice
(restart durability) merged in [#716](https://github.com/rhovision-org/rholo/pull/716); the
succession slice — observer replication, promotion to standalone, the abrupt-kill witness, the named
refusals and D8 evidence — merged in [#723](https://github.com/rhovision-org/rholo/pull/723) and
D8 is ticked. A5's transport qualification merged in
[#715](https://github.com/rhovision-org/rholo/pull/715), and the remaining membrane slice —
published-arm attenuation, per-session spend and per-session/node-wide registration bounds, runtime
revocation and the native-path isolation witness — merged in
[#733](https://github.com/rhovision-org/rholo/pull/733). The foreign-peer acceptance row was then
delivered against Agoric's published `@endo/ocapn` 1.1.1 over WebSocket, with the OCapN Python
conformance suite against a live node as the independent control
([#734](https://github.com/rhovision-org/rholo/issues/734),
[decision record 734](decision-record-734.md)); D5 is still not ticked because there is no
published session-level foreign `noise` peer and no session-to-deployer binding (Law 63a / AUDIT
C221). A2's client slice merged in [#714](https://github.com/rhovision-org/rholo/pull/714); the
remaining slice — `rnode channel` CLI, owner-authenticated grant/revoke, revocation-during-wait and
the two-network D2 subset witness with a replay witness — is delivered through
[#711](https://github.com/rhovision-org/rholo/issues/711). Full D2 remains partial: the
`remoteCap!(msg)` interpreter syntax, an automatic local continuation and subscription/join are
post-Mainnet. A6's pre-Mainnet subset — the consensus outbox (`rho:rchain:outbox`,
`PREFIX_OUTBOX = 0x0C`), the node-local delivery ledger and worker, the separate-process CapTP
fixture peer, and the D6 failure matrix including a SIGKILL restart — is delivered through
[#740](https://github.com/rhovision-org/rholo/issues/740); its design and non-claims are on
[native-outbox.md](native-outbox.md). D6 remains **partial**: no foreign transactional participant
adapter and no foreign atomicity, no session-to-deployer binding, no outbox GC, and exactly-once only
relative to a peer that persists and dedupes operation keys. A new prefix, urn and dispatch ids are
consensus-visible but pre-mainnet, with no genesis-content change and no Lean law. A9's first measured
slice — one single-host workload with three sequential scenes (a two-shard two-leg commit, native
federation in both directions, and outbox delivery to the fixture peer) — is delivered through
[#749](https://github.com/rhovision-org/rholo/issues/749); its design, measurement schedule and
non-claims are on [e2e-workload.md](e2e-workload.md), and the evidence is
`spec/audit/evidence/a9-e2e-workload-20261206/`. It measures latency and settlement, not throughput,
scaling or an off-host positive; the cooperative application and the public Playground–Testnet
demonstration remain with [#686](https://github.com/rhovision-org/rholo/issues/686), and A9 stays P2
and non-gating. The thin embedding
boundary, a versioned backup manifest and a boot-time foreign-bond-drift rule remain deferred. The
remaining Part B items are deferred with the dispositions recorded on
[#688](https://github.com/rhovision-org/rholo/issues/688).

Closure of [#689](https://github.com/rhovision-org/rholo/issues/689) required every row to be landed,
or deferred with a named owner, date and gate; it closed on 2026-12-04.
**Part A of [#688](https://github.com/rhovision-org/rholo/issues/688) closed on 2026-12-04** (see
[Part A close-out](#part-a-close-out-2026-12-04)). Every Part B item has a child issue (#711, #712,
#713) or an explicit disposition in the tracker (§15); the full P2 roadmap does not hold the
closure.

## Part A close-out (2026-12-04)

#688's Part A is the basic-user-functionality scope: execute Rholang on each of the three tiers
with the existing clients, interact natively between independent Rholo networks with signed
deploys, and rely on the network being safe and recoverable. This section records the evidence and
the dispositions; it satisfies the issue's §15 closing condition.

### A1 — native federation is demonstrated locally

`node/tests/native_federation.rs::participant_invokes_native_capabilities_in_both_directions`
(#702, with the genesis-readiness fix from #710) starts two isolated networks
(`federation-source`, `federation-target`) with distinct validator keys, network ids, genesis
identities and bonds. The same participant signs in each target's genesis domain and invokes in
both directions; there is no gateway and no shared state — the source's reply channel stays empty.
The test reads the four stages separately:

- **submission** — the deploy service admits the signed deploy and returns its id;
- **reply** — the value on `` `rho:rchain:deployId` `` is the `("federation-receipt", …)` tuple;
- **inclusion** — `GET /api/block/{hash}` lists the deploy with the participant as deployer and no
  error;
- **finality** — `/api/v1/deploy-settlement/{id}` reaches `stage: "finalizedSuccess"` with
  `settlementConfirmed: true`, and the reply data is in that settled block.

The last two sentences of A1 are documented semantics rather than assertions in the federation
fixture. A timeout leaves the outcome unknown ([the ADR](network-architecture.md#native-invocation));
the client resolves it through `/api/v1/deploy-settlement/{id}` (`finalityUnknown`,
`includedUnfinalized`, `finalizedSuccess`) before retrying ([admission](../node/admission.md),
"Finality is not admission"). A retry of an uncertain operation reuses the deploy id by
resubmitting the same signed deploy; the pool's duplicate reservation refuses the second
admission before the parse (`casper/tests/deploy_reparse_once.rs`). The timeout path itself is
pinned in the 2PC context by
`casper/tests/gateway_faults.rs::a_leg_whose_reply_never_arrives_times_out`. A re-signed retry is a
new deploy and must be idempotent at the contract.

**What this does not claim.** Public Playground–Testnet interoperability. That demonstration
remains open in [#686](https://github.com/rhovision-org/rholo/issues/686); no public federation
run is claimed here.

### A7 — basic-path security and recovery

#658 and #666 closed on 2026-11-24: the durable-state census has a class and a tested or counted
falsifier for every row, the four surfaces are published, and the two live arms are explicitly
re-scoped to the release campaign. The basic-path clauses map to committed evidence:

| Clause | Evidence |
| --- | --- |
| Wrong shard is rejected | `node/src/api/shard_routing.rs::deploy_to_a_non_member_shard_is_rejected_with_the_membership`; `node/tests/gateway.rs::gateway_node_refuses_a_non_member_shard` (400 naming the members) |
| Wrong genesis is rejected | `models/src/casper/protocol/casper_message.rs::a_deploy_signature_is_bound_to_its_genesis_domain`; the deploy path in `casper/src/api/block_api_impl.rs` verifies in the node's chain domain and fails closed when no genesis identity exists |
| Replayed deploy has no duplicate effect | `casper/tests/deploy_reparse_once.rs::a_byte_identical_resubmission_is_refused_before_the_parse`; `casper/tests/admission_trace.rs::a_duplicate_is_refused_but_is_not_a_bound` |
| Lost reply is recoverable without a duplicate effect | `casper/tests/gateway_txn.rs::gateway_is_idempotent_under_txn_id` and `gateway_recovers_an_in_flight_transaction_from_the_ledger`; `node/tests/deploy_block.rs::faucet_delivery_is_successful_finalized_and_idempotent`; the settlement-stage unit tests in `node/src/web/http.rs` |
| Partition, sub-quorum stall or bootstrap failure fails closed | `casper/tests/finalization.rs` (`a_silent_bonded_validator_does_not_cap_the_fringe`, `a_validator_that_spoke_and_then_stopped_does_not_cap_the_fringe`, `the_round_closes_when_a_validator_goes_quiet_inside_the_window`); `node/tests/listener_failure.rs`; `node/tests/shutdown.rs`; `node/tests/shard_join.rs`; the durable-halt tests |
| Ingress resource use is bounded | `tools/check-bounded-ingress-queues.sh --gate`; `tools/check-spawn-observability.sh --gate`; `MAX_DEPLOY_TERM_BYTES` and the 429 tests in `node/src/web/http.rs` |
| OCapN listeners stay off by default | `node/src/configuration/configuration.rs` defaults all four listeners to `None` and `enable_ocapn_dial` to `false`; [the OCapN page](../node/ocapn.md) "Turning it on"; `node/tests/ocapn_listener.rs` only enables a listener explicitly; startup refuses noise/websocket without an identity and a wildcard bind without an advertised host |

These are the basic-path arms. The census's two live arms, and any public-fleet repetition, stay
release-campaign work; they are not part of the #688 closure.

### Tiers

Standalone and community are usable and documented through the existing client path. The Mainnet
tier's entry path is documented in
[the ADR](network-architecture.md#selectable-execution-tiers), but real-REV/fee/accounting
readiness is **not met and not claimed here**. It is owned by the release trackers.

### D7 — release readiness is handed off

The release trackers own readiness, and this record adds no release authorization. The measured
state on 2026-12-04:

- `spec/audit/mainnet-gates.json`: 47 of 47 internal gates `met`; the register itself says a
  closed register is not a release authorization.
- `spec/audit/release-campaigns.md`: 7 claims / 27 arms; 13 `safe`, 14 `not-observed` (every claim
  still has an open arm).
- `spec/audit/mainnet-gates.external.json`: 9 rows, 7 open (1 `blocked`, 2 `external`, 1 `owes`,
  3 `reviewable`); `spec/audit/launch-gate.dispositions.json` has a disposition only for
  `G428-M5`, which remains a continuing blocker.
- `tools/check-launch-gate.py --gate` therefore exits 3; `--assert-ready` requires every external
  row `met` or `superseded`.
- The campaign's next actions are `rc-public-fleet`, `rc-offhost`, `rc-failover`, `rc-multi-host`,
  `rc-equivocation`, `rc-fleet-upgrade`, and `launch-gate`.

**What this does not claim.** Mainnet readiness, a release date, or a release authorization.
