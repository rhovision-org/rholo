# Decision record: the pre-genesis decisions split from #688

**Status: ratified. D-5 is final; D-1–D-4 are ratified and landed.
[#689](https://github.com/rhovision-org/rholo/issues/689) is closed.** This page is the single home for the five
decisions. [#688](https://github.com/rhovision-org/rholo/issues/688) remains the P2 architecture
roadmap (A0–A12, D1–D10); it is not the place a decision closes.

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
sentence in a chapter.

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

**Part B pre-Mainnet pulls (not decisions).** Three Part B items are pulled forward as optional,
non-gating work: A2's client/SDK channel subset ([#711](https://github.com/rhovision-org/rholo/issues/711)),
A5's foreign-membrane qualification ([#713](https://github.com/rhovision-org/rholo/issues/713)) and
A10's standalone durability and observer succession ([#712](https://github.com/rhovision-org/rholo/issues/712)).
They add no RC-1…RC-7 arm, create no D row, and do not alter D-1…D-5 or D-2R. The remaining Part B
items are deferred with the dispositions recorded on [#688](https://github.com/rhovision-org/rholo/issues/688).

Closure of [#689](https://github.com/rhovision-org/rholo/issues/689) required every row to be landed,
or deferred with a named owner, date and gate; it closed on 2026-12-04.
[#688](https://github.com/rhovision-org/rholo/issues/688) closes when its **Part A** is done and every
Part B item has a child issue or an explicit disposition (tracker §15); it does not wait on the full
P2 roadmap.
