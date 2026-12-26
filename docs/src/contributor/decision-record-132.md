# Decision record: typed consensus, messaging and node state (Law 132)

**Status: accepted (2026-12-25); implemented with direct Rust proofs.** This record follows Law 131,
which made a supervisor's non-progress state name its reason and fall back safely. It answers the
wider request to make state across consensus, messaging and node state a function of the type system
and the Calculus of Constructions, so a silent failure cannot be constructed. The Lean/CoC kernel is
the oracle; the production Rust state machines are type-enforced and directly proved with Kani, and
rows 132a/b/c are `proved-tied` with `rustProof` anchors.

## Decision

Add **Law 132** to the register as a new law with three clauses:

- **132a — indexed legal transitions.** A hardened machine has a phase type and a family of state
  types indexed by that phase. Events are phase-indexed, the reducer is total on well-formed states,
  and every outcome either advances to a declared target phase or names a non-empty reason. There is
  no unnamed no-op: duplicate, stale and irrelevant events are observable `Observed` outcomes.
  Catch-up exists only outside the liveness window (or with the explicit unknown-probe sentinel),
  and a block-waiting state exists only with a non-empty missing-parent set.
- **132b — refined ingress.** Raw wire, storage and API values cross a boundary only through a
  validated constructor into a refined type carrying its invariant. Missing or empty headers and
  payloads are named rejects; an uncompressed receiving stream is within its declared length while a
  compressed stream is bounded at restore; only a complete stream has a result.
- **132c — one state, one projection.** One owner holds each state and its transitions. Health,
  status, readiness and diagnostics are derived from that state; there is no second mutable flag
  that can disagree. A blocked state names a non-empty reason, and its health is that reason.

The Lean kernel is `spec/Rchain/Typed/State.lean`, with vertical-slice models in
`spec/Rchain/Typed/Node.lean`, `Messaging.lean`, `Consensus.lean` and the register propositions in
`Law.lean`. The emitted `typed` corpus (`spec/conformance/typed.tsv`) is consumed by
`node/tests/lean_typed_corpus.rs`.

## Why

Law 131 stopped the supervisor from sitting silently, but the state around it still allowed bad
shapes:

- `NodePhase` was a constructible enum and `NodePhaseCell` accepted any phase from any writer; a
  catch-up view with current coordinates was representable.
- `Protocol` carried optional header and payload; `Streamed` held an optional header beside a
  running byte count; data before a header was cached and a second header was accepted.
- The block receiver held the same block across `blocks_st`, `receive_st` and `child_relations`, so
  a block could be pending validation in one map and absent from another.

The common failure is that the type does not determine which combinations are states, so a
drop, a no-op or a contradictory flag reads as ordinary control flow.

## What changed

- A Law-132 kernel whose `State` is indexed by `Phase`, whose `Event` is indexed by the phase that
  accepts it, and whose `Outcome` names every non-advancing branch.
- Three vertical slices: node phase events with a validated catch-up witness and typed blocked
  reason; an admitted wire envelope and opaque stream state; a one-hot block-ingress entry whose
  parent/child relations are derived from the entries.
- Register rows 132a/b/c; `lawCeiling` 131 → 132 and `entryCeiling` 194 → 197.
- A `typed` conformance layer emitted to `spec/conformance/typed.tsv`, consumed by the Rust slices.
- Direct Rust proof anchors in the register (`rustProof`, checked by `tools/check-rust-proofs.sh`):
  the production node reducer (`shared/src/typed/node.rs`) proves transition invariants, the
  catch-up window witness, arithmetic totality and health projection; the production stream window
  (`shared/src/typed/stream.rs`) proves the receiving-length bound and exact completion. The Rust
  types keep invalid states unconstructible and compile-fail doctests pin the boundaries.

## Compatibility and boundaries

- Wire bytes, public JSON shapes and consensus acceptance rules are unchanged. Proto types remain
  boundary codecs (`InboundEnvelope::admit`, `TryFrom`), and the transport receiver remains the check
  that the claimed sender is the certificate's identity.
- The node phase cell's blocked reason now carries a typed `BlockReason`; existing messages are
  preserved through its description. The block receiver keeps the old transitions, including its
  idempotent no-op paths; an invariant violation is still a named error.
- Wire-visible behaviour that a stricter boundary could change — for example a stream carrying data
  before its header — is a malformed stream and is now refused by name rather than carried until
  the end. This is a refusal of a previously malformed input, not a consensus rule change.

## Proof boundary

- The Lean/CoC proofs cover the generic kernel and models. The production Rust state machines are
  the proved object on the Rust side: private constructors and compile-fail doctests make invalid
  shapes unconstructible, the emitted corpus covers the declared and boundary transition cases, and
  the `rustProof` Kani harnesses verify the production reducers directly. The Kani harnesses are run by
  `tools/check-rust-proofs.sh` and are listed in register rows 132a/b/c.
- The rollout state (`ProposeHealth`, `ShardHealth`, `SyncState`, `ProposerState`, `VerifiedBlock`,
  `TrustedMergeBase`, `PeerMessage`) is private/typed and covered by its witnesses; monotone counters
  remain telemetry by design.
- No fairness or liveness schedule is proved; `Fair` remains a named hypothesis as in Laws 51 and
  131.
