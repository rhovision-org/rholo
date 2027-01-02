# Principles of interoperability with object-capability chains and networks

These are the rules this repository applies when a program, object or value crosses a boundary into
or out of Rholang — a different language compiled to Rholang, or a different node or vat reaching a
capability on this one. Each rule names the mechanism that carries it and the failure it prevents.
They are the explanation of the [contribution and interop
policy](../contributor/contribution-policy.md); where the two disagree, the policy is binding.

## 1. Authority is a capability, not an address

In an object-capability system a reference is the authority: holding the name *is* holding the
capability to use what it denotes. There is no separate identity check to pass, and no ambient
authority to borrow. Rholang makes the reference unforgeable — a name introduced by `new`, quoted and
passed as a name, never reconstructible from bytes a caller chooses — and attenuates it with
`bundle+{*name}`, which lets a holder send to a name without listening on it.

**Prevents:** authorization by naming. A design that identifies a caller by an account string, an
address or a public key, and then *checks* that string against a permission table, has added ambient
authority and a confused-deputy path. When a chain that authenticates by address interoperates with a
capability system, the key is the *source* of a capability that is then granted; it is not an identity
the callee looks up.

## 2. One wire standard: OCapN, the CapTP protocol

Two capability systems that want to talk should share a protocol rather than invent a pair of
adapters. The wire here is [OCapN](https://ocapn.org/)'s CapTP: sessions, exports and imports,
`op:deliver`, promises, sturdyrefs and third-party handoff over a netlayer. Encodings are pinned to
the reference implementations' own vectors (`ocapn/tests/reference_vectors.rs`), because a codec that
round-trips against itself but orders bytes differently from a peer passes every local test and fails
every handshake.

Where the draft and the tested implementations disagree, this port follows what the implementations
do and accepts every reading they produce — **Law 64** — and the points where that happened are
listed under [interop notes](../node/ocapn.md#interop-notes). The bridged value shape is a law in its
own right (**Law 59**): a value crosses and comes back as the same value, an injective mapping, with
no lossy shape — a tuple crosses tagged, never as a bare list that a pattern would miss.

**Prevents:** two implementations that each believe they interop and never do. The codec is the
boundary most likely to look green locally and fail on the wire.

## 3. Translate a named subset; refuse the rest loudly

A translator is total on a documented subset and every construct outside it is a compile error that
names the line and the construct — not a silently dropped statement and not a placeholder that
becomes wrong code at run time. js2rho's subset is the worked example ([the JavaScript
page](javascript.md)); a construct it does not translate does not produce Rholang, it produces a
refusal.

**Prevents:** partial translation. A translator that emits "almost right" Rholang for a construct it
does not understand produces a contract that looks deployed and does the wrong thing.

## 4. Preserve the calculus, not the source syntax

Translation targets the ρ-calculus core — `Nil`, parallel composition, send, receive/join, `new`,
`match` — and the laws of that core (Laws 1–6). Two consequences: a source construct with no
counterpart is either encoded in the core or refused, never added as a new Rholang primitive; and when
a foreign implementation's behaviour disagrees with the calculus, the calculus wins and the
disagreement is a bug in the other implementation (a recorded case is [the f1r3lang guard semantics
issue](f1r3lang.md#the-guard-case-and-the-lineage-claim)). The [law register](../formal/laws.md) is the oracle; another
implementation is a source of test vectors, never of truth.

**Prevents:** a translation that faithfully reproduces another implementation's defect, and a port
that grows a new type for every foreign convenience.

## 5. The FFI surface is bounded by construction

An interoperability surface is an adapter with a documented subset, a documented wire/state form and
explicit non-claims. The burden is on the proposal: the default is no new type, no new state leaf, no
new wire form, and "why not?" is answered by [the policy](../contributor/contribution-policy.md). The
Agoric exception exists, is per-decision, and is not a precedent.

**Prevents:** scope creep. A surface that keeps growing to cover every hypothetical caller stops
being an adapter and becomes a second implementation nobody owns.

## 6. Determinism is a property of the committed state, not of a node's memory

Everything a deploy can observe must be a function of the committed state and the deploy. There is no
garbage collector whose timing depends on one node's memory, no wall clock, no fresh randomness a
deploy did not pay for, no iteration order that is not canonical. Where garbage collection *is*
wanted, it is made explicit and charged: the WeakMap's `collect` sweep is a pure function of the
committed state and the weak table (Law 137a–c), runs only when a deploy asks for it, and is paid by
that deploy.

**Prevents:** consensus divergence. A boundary that leaks a node-local fact into the state produces
two validators with two different states and no way to tell which is right.

## 7. Turns and eventual sends: a call across a boundary is a message

Rholang has no synchronous call. A send is asynchronous; a "call" is a send carrying a reply channel.
A JavaScript event-loop turn maps to one message handed to whoever is next ([the JavaScript
page](javascript.md#turns-and-vats)); a bridged OCapN `op:deliver` becomes a deploy and answers through its
reply channel. A caller that blocks waiting for an answer it has not asked for, or that assumes a
message it sent and a message it received were ordered relative to another sender, is wrong on both
sides of the boundary.

**Prevents:** deadlock and phantom ordering — code that looks sequential because the local path
happens to be fast.

## 8. Gas and storage are paid; state is durable

Every operation is metered, and storage is charged up front with consumed storage refunded (**Law
49**). A deploy is bounded in size (128 KiB on a node), so a program that is too large is split into a
shared library or several deploys rather than sent as one. Data stored in the tuple space lasts as
long as the space — an object's state is durable once deployed, and there is no per-object lifetime
you can end early except by consuming the cell. Listing a store is real work over real state, and it
is charged like any other work.

**Prevents:** free unbounded work hidden behind an interop call, and a mental model from a host
language (where objects die when nobody points at them) that does not hold on chain.

## 9. Capability hygiene: attenuate, do not leak; revoke by not serving

A capability is granted by handing over the reference, so what you hand over matters: a name, a
bundle that only allows sending, or a registrar entry that pins one object. Do not put a bare
capability where data is expected — a capability crossing the OCapN bridge does so as a descriptor
(a CapTP import), never as the underlying Rholang name, and a capability that is *returned* to a peer
stays a node-side object the peer holds a handle to.

Revocation of a node's published facet is a node-local act (`POST /api/v1/ocapn/revoke`): it stops
new calls and does not rewrite history, and a capability a peer already holds on chain is not
recalled by it.

**Prevents:** accidental disclosure of a listening name (which would let a holder consume messages
meant for its owner), and the belief that a node-side switch can undo a chain effect.

## 10. Value crosses as ERTP; cross-chain value moves by the protocol's own laws

An amount is not a number: it is a pair of brand and quantity in the ERTP algebra, with addition and
subtraction that conserve supply and refuse a foreign brand (**Law 129**). Across shards, value moves
only by the two-phase protocol whose escrow conserves value and whose decision is durable before its
effects (**Laws 26–29, 98–100**). A chain that wants to interoperate on value maps onto this algebra
or it is not moving this chain's value.

**Prevents:** a bridged balance that can be minted twice or lost between two ledgers, and a brand
comparison that compares strings.

## 11. An interop claim is evidence, and evidence is committed

What establishes that an implementation interoperates is a committed artefact: a known-answer vector
from the reference encoder, a conformance suite run against a live node, a decision record naming the
consumer, the bounded domain, the non-claims and the evidence (decisions
[734](../contributor/decision-record-734.md) and [735](../contributor/decision-record-735.md),
[758](../contributor/decision-record-758.md)). A green local test that only talks to itself is not
evidence about the wire. **Shared lineage is not evidence either**: a chain built on the same node, or
a fork of the same repository, is a reason to expect a test to pass — the committed run is what makes
it a claim (the case this comes from is [ASI:Chain](asi-chain.md#nodes-and-consensus--not-yet-and-not-claimed)).

**Prevents:** an interop claim that is a belief about another project's code rather than a fact about
these bytes — including the belief that "it is built on the same node" already makes two networks
interoperable.

## 12. Identity does not cross implicitly

A bridged CapTP call is signed by the node's deployer key: the chain records the node as the caller
and the node's vault pays the phlo. Until a session is bound to a deployer key, the bridge publishes
the node's own authority, not the peer's — the per-session bound is a resource bound on a connection,
not an identity. Say so rather than letting a peer assume the chain knows who it is (the named limit
is in [the OCapN reference](../node/ocapn.md#limits), and Law 63a, the bridged deploy's attribution,
is the open register row).

**Prevents:** an integration whose security argument rests on an identity the chain never had.

## Anti-patterns

- **Turning a capability into data.** Serialising a name as a string and handing the string to a
  caller who is then trusted to "only use it properly".
- **Importing the whole foreign feature set.** A source language's extension is not a reason for a
  Rholang primitive; encode it or refuse it.
- **Treating another implementation as the oracle.** "The other node does X" is a vector, not a law.
- **Making an asynchronous calculus synchronous.** Adding a blocking call to hide the turn model.
- **A translation that emits placeholders for what it cannot translate.**
- **A bridge that trusts the transport.** Plaintext or unauthenticated transports are test tools;
  the remote one is `noise`, and its limits are [named](../node/ocapn.md#limits).
- **A revocation that claims to recall a chain effect.** Revocation stops new calls; it does not
  undo state.
- **A memory-GC mental model on chain.** Storage is charged and durable; collection is explicit.
- **Lineage as interop evidence.** "It is built on the same node, so we interoperate." A fork or a
  shared code base is a reason to test, not a claim; the evidence is a committed artefact
  (principle 11), and the case that prompted the rule is [ASI:Chain](asi-chain.md).
