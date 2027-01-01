# CapTP and OCapN: how a foreign vat's object becomes a Rholang capability

[OCapN](https://ocapn.org/) (the Object Capability Network, *CapTP*) is the capability transport
Agoric's stack speaks. A foreign peer — an Agoric vat, an `@endo/ocapn` client, any implementation of
the protocol — opens a session to a node and holds **live references** to objects on it. A reference
to a capability on this node is a real remote object: the peer calls it and the call is answered from
the chain.

This page is the *translation* view: which CapTP concepts become which Rholang objects, and where
the boundary between node-local state and consensus is. The node-side reference (listeners,
configuration, transports, rate limits, revocation, the outbox) is [OCapN
interoperability](../node/ocapn.md); the client how-to is [Talking to a node from another
implementation](../developer/ocapn.md). Neither is repeated here.

## Vocabulary, and what each is on this node

| CapTP / OCapN concept | On this node |
|---|---|
| **Vat** | the node process. Its OCapN identity is an Ed25519 key kept in `api-server.ocapn-identity-key`; the session keys are ephemeral and off-chain (Ed25519 stays disabled as a chain signature algorithm) |
| **Bootstrap object** (export 0) | what a peer gets when the session starts: a small object whose `fetch(swiss)` resolves a swiss number to a published capability. It publishes the fixtures always, and the chain-backed capabilities only when the node has a deployer key |
| **Object / capability** | a Rholang name backed by a contract or a registry entry — e.g. `rho:rchain:ertp` (the ERTP object API) or `rho:rchain:revVault/getBalance`. The name never leaves the node as data |
| **Export** | an entry in the node's export table (`ocapn/src/captp.rs`), handed to the peer as a descriptor |
| **Import** | a peer's reference to that export, held in the session; the peer calls it as if it were local |
| **`op:deliver`** | becomes a **signed deploy**. The node builds a Rholang term that looks the capability up by its registry name and calls the method the delivery named, signs it with the node's key and submits it; the deploy's reply channel resolves the CapTP promise |
| **Promise / answer** | the answer table (`captp.rs`, `conn.rs`). The promise is resolved by what the deploy writes to its reply channel; the reply arrives when a block carrying the deploy is produced (on a node with autopropose off, nothing answers until something proposes) |
| **Capability passed as an argument** | a descriptor (an import/export reference), never the bare name |
| **Capability returned by a call** | a CapTP import the peer can call: the underlying Rholang name never leaves the node. The returned value is registered on chain (`insertArbitrary`), because a returned value with no source literal must be reachable — registration is bounded |
| **`op:listen`** | the listen/GC side of the table; the session's import/export bookkeeping is node-local |
| **`op:abort`** | ends the session (`session.rs`); nothing reaches consensus |
| **Sturdyref** | a swiss number on the bootstrap; the enliven route dials out (`enliven.rs`) |
| **Third-party handoff** | `handoff.rs`; the serving side forwards between sessions (`owner.rs`, `proxy.rs`) |
| **Netlayer** | `tcp-testing-only` (plain TCP, unauthenticated — test only), `unix` (local, socket mode `0600`), `noise` (authenticated, encrypted; the remote transport), `websocket` (the transport `@endo/ocapn` speaks; weaker than `noise`). `onion` is not built |

## What a "typical" CapTP object has to look like here

The published surface is **attenuated to its documented arms**. `rho:rchain:ertp` answers exactly
`makeIssuerKit` and `getRevIssuer`; `rho:rchain:revVault/getBalance` answers `getBalance`. A delivery
naming any other method of a published capability is refused with a `break` that names the capability
and the allowed set — before a budget token is spent, before a term is built, and before a deploy is
submitted. A capability the node *returns* from a call is a different object: its arms are its
contract's own (`getBrand`, `makeEmptyPurse`, `deposit`, …), so it is left to the contract's arm
dispatch rather than to a static per-kind list that would drift.

That is the shape any new bridged object should take: a Rholang contract on a fixed channel or a
registered name, a small named set of arms, arguments and results that cross as the OCapN value
shapes (Law 59), and a refusal that names what was allowed.

## What is node-local and what reaches consensus

| Node-local (not a consensus rule) | Reaches consensus |
|---|---|
| sessions, export/import and answer tables | the signed deploy a `op:deliver` produces |
| the listener and its transport | the term the deploy runs on chain, and its reply |
| rate limits — 4/s total, 1/s per capability, 2/s per session | the registration (`insertArbitrary`) a returned value needs |
| the revocation set (`POST /api/v1/ocapn/revoke`), in memory | the native outbox intent (`rho:rchain:outbox`) — the intent only, not its delivery |
| the dial policy, the identity key, the advertised host | — |

Three consequences the node reference states in full, and that a translator or client should design
around:

- **Every call costs a block.** A bridged call is a deploy; the answer is the deploy's reply.
- **Capabilities cross as descriptors, never as data.** A returned object arrives at the peer as an
  import it can call.
- **The node is the on-chain caller.** The deploy is signed by the node's deployer key, so the node's
  vault pays the phlo and the chain records the node as `deployerId` for every peer. There is no
  binding between a CapTP session and a deployer key yet, so the chain cannot tell one peer from
  another (Law 63a, the bridged deploy's attribution, is the open register row).

## The reverse direction: the outbox

The bridge above is foreign → native. The outbox is native → foreign: a deploy commits an immutable
foreign-call intent with `rho:rchain:outbox`, and an off-by-default node worker delivers it after it
finalises. Consensus holds only the intent; attempts, results and refusals stay in a node-local
ledger, so a foreign outcome cannot reverse a finalised effect. The worker dials only the configured
`outbox-worker-peer` — a committed locator is caller-chosen consensus data, and a worker that
followed it would be an SSRF primitive with durable state. The design, bounds and non-claims are in
[the native outbox page](../contributor/native-outbox.md).

## Writing your own translation

If you are implementing a CapTP peer or a bridge for another object:

1. Express the object as a Rholang contract (or a registered name) with a small, named set of arms.
2. Pick the value shapes from the OCapN passable union — a tuple crosses as OCapN's tagged value
   (`<desc:tagged 'rho:tuple' [...]>`), so a contract's `(brand, value)` pattern matches. Do not
   invent a wire shape per object (Law 59).
3. Check your encoder against the reference vectors (`ocapn/tests/reference_vectors.rs`) before
   trusting a round trip against yourself.
4. Attenuate: publish only the arms the caller needs, and hand out bundles/descriptors rather than
   names.
5. State what is not claimed. The bridge's limits are in [the OCapN
   reference](../node/ocapn.md#limits) and are not repeated here.

## Laws and records

- **Law 59** — the CapTP value bridge round-trips its domain, is injective and never emits a lossy
  shape; **Law 64** — where references disagree, the port speaks the implementations' reading and
  accepts every reading they produce; **Law 62** — a peer cannot extend this node's reach (dial
  policy); **Law 63a** — a bridged delivery's attribution is `open`.
- Decision records: [OCapN foreign-peer acceptance (#734)](../contributor/decision-record-734.md),
  [ERTP interop, nat + set asset kinds (#735)](../contributor/decision-record-735.md), [ERTP issuer
  ledgers with native REV settlement (#758)](../contributor/decision-record-758.md), and the
  [native outbox](../contributor/native-outbox.md).
- [ERTP client compatibility matrix](../developer/ertp-compatibility.md) — what an Agoric client can
  and cannot yet do against the node's ERTP.
