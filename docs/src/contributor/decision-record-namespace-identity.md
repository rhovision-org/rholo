# Decision record: namespace identity before shard placement

**Status: rules fixed and validated outside consensus; the activated namespace protocol operation is
a separate opt-in feature (`rholang` feature `namespace-protocol`) and is not wired into the parser,
name resolution or consensus path.** This record answers the namespace/shard hardening request that
followed issue #765. It is deliberately earlier than any shard-scaling extension: identity must not
become a function of physical placement.

## Why this record exists

The node has several naming mechanisms — `rho:*` natives, `rho:id:` registry lookups, rooted
namespaces and fresh ERTP brands — and multi-shard execution is already real
(`docs/src/contributor/shard-lifecycle.md`). Nothing yet states which part of a name is its
identity and which part is merely where it is currently served. A scaling design that derives a name
from a shard, or treats a routing hint as proof of location, would turn shard placement into
contract identity and force a protocol fork to move or retire a shard.

## Decisions

1. **Identity is namespace plus local identity.** A name's identity is its namespace identifier plus
   its opaque local label. A shard is where it is currently served, not part of equality,
   derivation, display or serialisation. Display names are presentation only and Unicode
   normalisation does not choose identity.
2. **A namespace has one authoritative home; routing is advice.** A namespace descriptor derives
   from a canonical issued root descriptor containing origin and root bytes, with no placement.
   Placement is governed, epoch-tagged state beside identity. A routing hint is advice, never
   authority or proof of location, and holding a name does not grant authority to use a capability
   held elsewhere.
3. **Fresh names derive from a unique execution occurrence.** A fresh name derives from the unique
   execution occurrence (deploy identity plus execution position and term path) and a local label,
   never from a shard salt or unconstrained randomness. Replaying the occurrence yields the same
   names; executing the same deploy again elsewhere is a duplicate, not a way to mint a second set.
4. **Registry changes are authorised compare-and-append.** Public registry changes append an
   authorised revision conditioned on the expected prior revision. Names are never overwritten or
   recycled. Revocation stops future resolution without denying that historical references existed.
5. **ERTP token identity excludes shard and display name.** A token's identity is its namespace,
   token identifier and originating ledger. Changing a placement record cannot change a brand, token
   or balance identity; cross-shard acceptance still needs the escrow or message evidence required
   today.
6. **Crossing a shard moves messages or verified receipts, not synchronous state access.** A
   cross-shard reference carries the namespace identifier and name, with an optional shard hint.
   Existing `rho:*` natives and `rho:id:` keep their grammar; a `rho:id:` record is a legacy lookup,
   not the identity of everything it resolves to.

## Stages

- **Now, outside consensus.** `spec/namespaces/*.schema.json` and `shared/src/namespace.rs`
  validate descriptors, qualified names, routing records, compare-and-append registry revisions,
  epoch-tagged placement and ERTP token identity. Fixtures reject shard-derived identity, stale
  expected revisions and conflicting placements. No parser, name kind or consensus transition
  changes.
- **Later, activated.** `rholang/src/namespace_protocol.rs` is the separate `namespace-protocol`
  feature: a new name kind, registration, registry operation and epoch-tagged placement, with a
  schema version and revision. An unknown higher version is invalid. An activation schedule gates
  every operation (`introduced_in = None` means inactive). Old names and historical blocks stay on
  the old path.
- **Separately.** Moving a live namespace, or dynamically creating or retiring shards, waits for a
  handover rule covering in-flight messages and which placement is authoritative during the change.
  Those remain out of scope.

## Non-claims

These schemas and validators fix vocabulary and refusal rules; they do not add namespace syntax,
change `rho:*`/`rho:id:` parsing, activate a protocol operation, move a namespace, create a shard,
or alter ERTP accounting. The activated operation is an opt-in feature and is not reachable from a
deploy while the feature is off.

## See also

- [Shard lifecycle and isolation](shard-lifecycle.md) — what is static and what remains post-Mainnet.
- [Scaling and performance limits](../node/scaling.md) — the physical-sharding limits and policy.
- [Cross-shard transactions](../formal/cross-shard-transactions.md) — 2PC and acceptance laws.
- [Decision record: reverse join cleanup and peek service](decision-record-765.md) — the execution
  hardening that preceded this identity work.
- `spec/namespaces/README.md` — schemas and fixtures.
