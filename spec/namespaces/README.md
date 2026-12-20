# Namespace and placement schemas

These schemas and fixtures are **outside consensus**. They fix the vocabulary for namespace
identity, registry compare-and-append, advisory routing and epoch-tagged placement before a
protocol operation can use it. Existing `rho:*` and `rho:id:` grammar is unchanged.

- `namespace.schema.json` — identity derives from the canonical issued root descriptor; placement
  and display names are not fields.
- `registry.schema.json` — a change appends a revision conditioned on the expected prior revision;
  revocation is terminal for future resolution but historical revisions remain.
- `routing.schema.json` — a shard hint is advisory, never authority or proof of location.
- `placement.schema.json` — governed epoch-tagged placement beside identity.

`shared/src/namespace.rs` implements the validators and `shared/src/namespace.rs`'s tests consume
the fixtures, including shard-derived identity, stale expected revisions and conflicting placements.
