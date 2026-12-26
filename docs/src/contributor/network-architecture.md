# Network architecture decision record

**Status — Ratified 2026-12-04 (A0).** Maintainer approval on
[PR #701](https://github.com/rhovision-org/rholo/pull/701), merged as `d10ac93c`.
The topology and message sequences remain in §§3–8 of the
[architecture tracker](https://github.com/rhovision-org/rholo/issues/688).
The decisions below identify the authority for each operation and the evidence
that applies to the current implementation.

## Native invocation

Rholo-to-Rholo calls use native Rholo interfaces. For a remote mutation, the
participant signs for the target shard's genesis domain and submits to its
deploy service. The target validates the signature, binds the caller's
`deployerId`, and applies its own admission, execution and consensus rules.
Reusing a key across networks preserves caller identity. Each network retains
its own state, grants, fees and balances. [Native signed invocation](../node/shard-invoke.md)

Submission, inclusion, a contract reply and finality are separate observations.
A timeout leaves the outcome unknown. When retrying an application operation,
reuse its logical operation ID and reconcile any existing receipt with the
owner. Finalized execution across Playground and Testnet is tracked in
[#686](https://github.com/rhovision-org/rholo/issues/686).

## Packaged native channel capabilities

The future programming interface packages an exported remote facet as a local
channel handle. A client-side binding supplies the target genesis, shard,
exported reference and scoped grant. The owner enforces the grant and controls
the underlying RSpace channel. The participant retains its signing key.

Send, consuming receive and non-consuming observation are distinct permissions.
A consuming receive is an owner-side mutation and needs durable consumption
and result evidence. A permitted non-consuming observation uses an authenticated
read or signed read deploy. The binding carries a stable operation ID and
preserves the owner's receipt for reconciliation after a lost reply; owner-signed
grant/revoke and revocation during a pending receive are implemented in the
reference gate. In-reducer resolution, an automatic local continuation and
subscription/join semantics remain future work under A2.

## Foreign CapTP/OCapN edge

CapTP/OCapN is the optional interoperability edge for foreign capability peers.
Classify a call by the protocol and authority it uses. A native client submits
its own signed deploy directly. In the current foreign bridge, a chain-backed
call is signed by the configured node deployer, so the node's `deployerId` is
recorded on chain. The foreign edge manages session and reference authority.
Listeners are opt-in. [Node reference](../node/ocapn.md) · [Client interoperability guide](../developer/ocapn.md)

## Selectable execution tiers

A client can enter directly at any tier by selecting the network where the
operation should run. Each tier provides its own execution and persistence
boundary; entering a tier is a client choice, not a compulsory hop.

| Tier | Entry path and authority | Existing client path | Evidence |
| --- | --- | --- | --- |
| Standalone | `rnode run -s` creates a genesis on first boot and executes against its own local state. The genesis master needs `--validator-private-key-path`. | `rnode deploy --shard-id /root` over the node's gRPC deploy service, or the SDK equivalent; the CLI resolves the target's `genesisHash` and signs in that domain. | [Start a standalone node](../node/operating.md#start-a-node) |
| Community | A genesis master creates the network's own genesis and validators; joiners sync to it. Its members operate it on their own authority, with no Mainnet dependency. | The same CLI/SDK path, targeting that network's shard and genesis; r-wallet selects a configured network and signs the same native deploy. | [Create a network](../node/validator-observer-setup.md#5-creating-a-network-the-genesis-master); [public Testnet](../node/testnet.md) |
| Mainnet | The production network is the tier for real REV, fees and settlement. Its entry endpoint and readiness are set by the release campaign. | The same native deploy path; readiness is not claimed here. | [Release campaigns](https://github.com/rhovision-org/rholo/blob/dev/spec/audit/release-campaigns.md) |

State changes persist on the selected network. Publication to another network
is a separate action targeting that network. Cross-domain token accounting uses
the pair `(genesis identity, token_id)`. [Pre-genesis decision record](decision-record-688.md)

For people and bots rating each other, [Building a trust network](../qucalc/trust-network.md#who-runs-which-network)
maps networks of one person, a group and several groups onto these tiers. That page is a guide and is not part of
this ratified record.

## Explicit atomic coordination

An atomic outcome requires an explicit transaction protocol. The existing
`rho:txn` participant and the gateway's admin-only `POST /api/v1/txn` coordinator
cover escrow across the shards the gateway serves. The coordinator drives
signed phase deploys under its configured membership. Prepared obligations can
block while the coordinator's durable decision is unavailable. A deploy reply
or CapTP promise resolution reports a call result. General read/write 2PC and
coordination across independent sovereign networks require their own participant,
trust and recovery rules. [Protocol, implementation and evidence](../formal/cross-shard-transactions.md)

## Evidence and remaining scope

| Area | Evidence and scope |
| --- | --- |
| Native invocation | The [signed-deploy primitive](../node/shard-invoke.md) is implemented. Bidirectional participant-signed calls with finalized-success evidence remain open in [#686](https://github.com/rhovision-org/rholo/issues/686). |
| Channel packages | The client subset, `rnode channel` CLI, owner-authenticated reference gate and two-network D2 subset witness are implemented through [#711](https://github.com/rhovision-org/rholo/issues/711) (`node/tests/channel_proxy.rs`, `casper/tests/channel_proxy_replay.rs`; evidence `spec/audit/evidence/a2-channel-proxy-20261205/`). In-reducer `remoteCap!` syntax, automatic resolution/continuation and subscription/join remain future work; D2 is not ticked. |
| Shard isolation and lifecycle | A3 is tracked in [#719](https://github.com/rhovision-org/rholo/issues/719). The [lifecycle policy](shard-lifecycle.md) records create/join/recover/retire and the partition rules; a two-lane local witness (`node/tests/shard_lifecycle.rs`; `spec/audit/evidence/a3-d3-isolation-20261204/`) demonstrates disjoint membership, wrong-shard refusal, independent finality and alone restarts. Dynamic creation, protocol-level retirement and scale remain open. |
| Foreign interoperability | The [documented bridge and transports](../node/ocapn.md#limits) establish the current scope. Transport qualification and membrane bounds are tracked in [#713](https://github.com/rhovision-org/rholo/issues/713); terminology reconciliation with [QuantumOS #173](https://github.com/rhovision-org/quantum-os/issues/173) remains a roadmap item. |
| Execution tiers | The linked runbooks establish the available entry paths. Mainnet claims derive from the [release campaign tracker](https://github.com/rhovision-org/rholo/blob/dev/spec/audit/release-campaigns.md). Standalone durability and observer succession are tracked in [#712](https://github.com/rhovision-org/rholo/issues/712); cross-tier publication or anchoring retains separate acceptance criteria. |
| Atomic coordination | The [transaction chapter](../formal/cross-shard-transactions.md#acceptance) records the law and implementation evidence for member-shard escrow. Live acceptance arms require their own evidence. |

The five pre-genesis decisions are recorded in the
[pre-genesis decision record](decision-record-688.md). [#689](https://github.com/rhovision-org/rholo/issues/689)
is closed: D-1–D-4 are landed and D-5 is final, with D-2R a dated deferred row.
Release readiness is decided through the existing release trackers.

## Part B pre-Mainnet pulls

Three Part B items are pulled forward before Mainnet as **optional, non-gating** work. They add no
RC-1…RC-7 arm, do not change D7, and do not delay Part A. Each is bounded to a fork-safe slice:

| Item | Pulled slice | Child issue |
| --- | --- | --- |
| A2 | Client/SDK packaged channel subset (#714), `rnode channel` CLI, owner-authenticated reference gate with revocation-during-wait, and the two-network D2 subset witness with a replay witness; no reducer syntax and no automatic continuation | [#711](https://github.com/rhovision-org/rholo/issues/711) |
| A5 | Production transport qualification (#715), method attenuation for the published surface, per-session spend and per-session/node-wide registration bounds, runtime revocation, native-path isolation, and the foreign-peer acceptance with Agoric's published `@endo/ocapn` over WebSocket plus the live-node Python conformance control (#734); D5 remains unticked because no published foreign `noise` session peer exists | [#713](https://github.com/rhovision-org/rholo/issues/713), [#734](https://github.com/rhovision-org/rholo/issues/734) |
| A10 | Standalone restart durability (#716), observer replication, promotion of the observer to standalone, named replica refusals and D8 evidence; no restore-to-device | [#712](https://github.com/rhovision-org/rholo/issues/712) |
| A6 | Native/foreign async outbox: the consensus intent, the node-local delivery worker, the CapTP fixture peer and the D6 failure matrix; D6 remains partial (no foreign participant adapter or atomicity, no session-to-deployer binding, no outbox/delivery GC) | [#740](https://github.com/rhovision-org/rholo/issues/740) |
| A9 | One single-host end-to-end capability workload — a two-shard two-leg commit, native federation in both directions, and outbox delivery — with measured latency and settlement; three sequential scenes, not a throughput or scaling claim | [#749](https://github.com/rhovision-org/rholo/issues/749) |

A3, A4, A11 and A12 remain post-Mainnet with the explicit dispositions recorded on
[#688](https://github.com/rhovision-org/rholo/issues/688). A6 and A9 have delivered pre-Mainnet,
non-gating slices; their residual scope is named in the table and on their child issues. No non-claim below is removed until the
corresponding slice lands and its evidence is reviewed. A4 now has both the D4 escrow witness and a
generalized invoke-leg implementation over a participant-defined gate contract; cross-sovereign
decision authority remains deferred. See [native atomic transactions](native-2pc.md).

## Non-claims

- Packaged native channel proxies are implemented as a **client/SDK subset**: a
  package handle, an owner-authenticated gate, `rnode channel …` and the D2
  subset witness. The `remoteCap!(msg)` and `for (x <- remoteCap)` syntax in §5
  of the tracker is not implemented in the interpreter, there is no automatic
  local continuation or in-reducer resolution, and full D2 remains post-Mainnet.
- Generalized 2PC over gated read/write legs (A4) is implemented for a
  participant-defined contract with one versioned resource: a caller-signed
  intent, a coordinator-signed decision, and participant-side reservation and
  stale-version refusal. It is not a serializability claim and not a
  cross-sovereign decision log; the scope, trust model and non-claims are in
  [native atomic transactions](native-2pc.md). Foreign transactional
  participation (A6) is not claimed.
- CapTP/OCapN is a foreign interoperability edge, not the native transport. The
  current foreign bridge signs chain-backed calls as the node's configured
  deployer. The published surface is attenuated to its documented arms, bridged
  deploys are bounded per node, per capability and per session (a per-connection
  bound, not a peer identity), registering calls are bounded and refused at their
  caps, and an operator can revoke a facet at runtime (in-memory, node-local).
  The foreign-websocket acceptance row and independent live-node conformance control are delivered
  ([#734](https://github.com/rhovision-org/rholo/issues/734),
  [decision record](decision-record-734.md)); there is no session-to-deployer binding, no registry
  GC, and no published session-level foreign `noise` peer, so D5 remains partial.
- The tiers are selectable, not compulsory. Observer backup and succession
  (A10), community publication and Mainnet anchoring (A11), and shared client
  packaging (A12) are future work.
- No live Playground–Testnet interoperability is claimed; that demonstration is
  open in [#686](https://github.com/rhovision-org/rholo/issues/686).
- This record claims no Mainnet readiness and grants no release authorization.
