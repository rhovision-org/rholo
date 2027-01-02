# Interoperability: transpiling to Rholang and speaking to the o-cap network

Rholang is built on the object-capability model: a **name** is a capability, and holding the
reference is holding the authority. Other object-capability systems share that model — Agoric's
JavaScript (Jessie, Endo), the OCapN/CapTP network protocol, F1R3FLY's f1r3lang, ALUX's Tolang — and
this part is about how they meet Rholang. One chain in this part is not a foreign language or a
foreign vat at all: [ASI:Chain](asi-chain.md), built on F1R3FLY, is a Rholang-family chain of the
same RChain/rnode lineage rholo was ported from.

There are three axes, and they are different problems:

| Axis | Question | Where it is answered here |
|---|---|---|
| **Language → Rholang** | how is a program written in another language translated so it runs on a node? | [Agoric JavaScript](javascript.md) (js2rho), [f1r3lang](f1r3lang.md), [Tolang](tolang.md), and the [translation matrix](matrix.md) |
| **Node ↔ o-cap network** | how does an object or vat somewhere else hold and call a capability on this node? | [CapTP and OCapN](captp-ocapn.md) |
| **Chain ↔ Rholang-family chain** | how does rholo meet another chain that runs Rholang on the same lineage? | [ASI:Chain and F1R3FLY shards](asi-chain.md) |

The rules that hold for all three axes are in [Principles](principles.md).

## The common model

A capability is a reference that *is* the authority to use what it denotes. There is no ambient
authority to check against, so two things follow: a capability that never leaves a program cannot be
used by anyone else, and a capability that is handed to another party has *been granted* to that
party. Rholang expresses this with unforgeable names (`new`), quoted names and bundles
(`bundle+{*name}` sends but does not allow listening), and fixed system channels such as `rho:weak`
that run as native code; the node's OCapN bridge expresses it on
the wire with CapTP exports, imports and swiss numbers. The calculus behind both is the reflective
higher-order ρ-calculus (Meredith and Radestock, 2005).

The [law register](../formal/laws.md) is the oracle for what a Rholang program means. The laws this
part leans on are the calculus (1–6), the wire and session laws (59–65), ERTP amounts and lifecycle
(129), the WeakMap (137), the cross-shard laws (26–29, 98–100) and storage charging (49). Interop
does not add a second source of truth: where another implementation and a law disagree, the law is
right and the other implementation has the bug.

## What already lives elsewhere

The node-side and client-side references predate this part and remain the authority for their
subjects:

- [OCapN interoperability](../node/ocapn.md) — the node side: listeners, transports, the published
  bootstrap, the chain bridge, revocation, the outbox worker, interop notes and limits.
- [Talking to a node from another implementation](../developer/ocapn.md) — the client how-to: turn
  the listener on, dial, fetch a capability, call it.
- [ERTP client compatibility matrix](../developer/ertp-compatibility.md) and
  [ERTP](../node/ertp.md) — the object API most peers want to reach.
- [The native/foreign outbox](../contributor/native-outbox.md) — the reverse direction (native →
  foreign).
- [Contribution and interop policy](../contributor/contribution-policy.md) — the binding rules on
  what an FFI surface may be and what a proposal must carry.

## The rule that governs every page in this part

Interop is **bounded by construction**. An interoperability surface is an adapter with a documented
subset, a documented wire or state form, and explicit non-claims; a foreign implementation's full
feature set is not this node's roadmap, and "they do X" is not by itself a reason to do X
([the policy](../contributor/contribution-policy.md#ffi-surfaces-are-bounded)). The default is no new
type, no new state leaf, no new wire form; the existing shapes carry the gain or the proposal says
why they cannot. So every page here states what is translated, what is refused, and what is not
claimed.

## Non-claims of this part

- The pages about other languages are **translator guidance**, not those languages' documentation;
  each cites the external source it was written from and a date.
- Nothing here claims that any of the other systems is complete, released, or sound. Where a
  concrete failure is recorded, it is cited, not generalised.
- No page here replaces the law register, the findings register, or a decision record.
