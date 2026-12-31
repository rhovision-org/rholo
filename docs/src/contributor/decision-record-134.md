# Decision record: bounded state-export pages, deferred values and strict cold-leaf reads (Laws 134–136)

**Status: proposed; model, register rows and Rust witnesses in this PR.**

## Decision

Add **Laws 134a–134b, 135a–135b and 136** to the register and change the state-sync boundary to
adopt the three places where the 2026-12-31 f1r3node-rust audit found **f1r3node-rust ahead of
rholo** (its `master` at `3fe59ddf4`):

- **Law 134 — byte-bounded, lossless export pages** (f1r3node #1334 option (b); its `page_take`).
  A page request carries `maxBytes`; the exporter cuts at a node boundary within the budget, always
  emits at least the first node, reports `pageTake`, and returns the continuation of the last
  included node. `traverse_history` is lossless: it no longer pops the last entry and re-adds a
  history node only when one exists (the shared #1335 bug), and the responder's prefix cut is
  replaced by the budget cut (its old continuation was derived from `included.last().path`, which
  was populated only on the synthetic last-history-node). The importer validates a cut page with
  the page's own node count (`page_take`; 0 = the request's take), refused if above it.
- **Law 135 — deferred values in validated parts** (f1r3node #1503/#1506). The exporter defers
  over-budget data items (`defer_large_values`), serves a deferred value in bounded parts
  (`get_value_part`), and sets `deferredData`; the requester buffers parts in offset order
  (`ValueFetch`), validates the reassembled bytes against the leaf key before importing, and holds
  the page (its history is not imported and the chunk is not marked done) until every deferred value
  is present. A part that never arrives ends in the walk's existing abandoned exit (Law 131a).
- **Law 136 — strict missing-cold-leaf reads** (f1r3node #1225, and the ca-canary checked read).
  `RSpaceHistoryReaderImpl` carries `LeafReadPolicy`; the production constructors are `Strict`: a
  trie pointer to a cold leaf the store lacks is `RSpaceError::MissingLeaf { prefix, key, leaf }`,
  never an empty channel. An absent key (no trie pointer) remains an empty read, and a wrong-kind
  leaf remains `UnexpectedLeaf` (rholo's advantage over f1r3node, kept). `Permissive` exists only
  as an explicitly named constructor for import staging and tests.

**Wire.** The new proto fields are additive and take f1r3node master's field numbers:
`StoreItemsMessageRequestProto` `maxBytes = 4`, `acceptsDeferred = 5`, `valuePart = 6`
(`StoreValuePartRequestProto`); `StoreItemsMessageProto` `pageTake = 5`, `deferredData = 6`,
`valuePart = 7` (`StoreValuePartProto`). Absent fields decode to the legacy defaults (`0` / `false`
/ `None`), so an old message keeps the legacy count-only page and an old requester still receives
one.

## Why

The 2026-12-31 independent audit (`F1R3FLY-io/f1r3node-rust` #1577, PR #1578
`docs/audit/2026-12-31/rholo-comparison.md`) compared rholo with f1r3node-rust and found the only
places where f1r3node is ahead of rholo, all in this boundary: rholo had no byte-bounded page and
no deferred-value mechanism (a single oversized value could make LFS sync unfinishable), shared the
#1335 lossy traversal, and answered a missing cold leaf with an empty channel. Adopting these is a
Pareto slice: the smallest change that makes the exposed state-sync surface correct and feasible.

## What changed

- Lean models and rows: `spec/Rchain/Sync/PageExport.lean`, `spec/Rchain/Sync/Deferred.lean`,
  `spec/Rchain/Sync/LeafRead.lean`; register rows `134a`, `134b`, `135a`, `135b`, `136` in
  `spec/Rchain/Laws/Chunk10.lean`; `lawCeiling` 133 → 136, `entryCeiling` 199 → 204. All rows are
  `proved-model` with a `formal` proposition, a `mutant` and a `falsifier`, and named Rust witness
  tests.
- Wire/model: `models/proto/casper.proto` and
  `models/src/casper/protocol/casper_message.rs` (`StoreValuePartRequest`, `StoreValuePart`).
- rspace: `rspace/src/state/mod.rs` (`traverse_history` lossless, `resolve_page_take`,
  `validate_page_items`), `rspace/src/state/exporters.rs` (`get_history_and_data_within`,
  `defer_large_values`, `get_value_part`), `rspace/src/errors.rs` (`MissingLeaf`, `HistoryRead`),
  `rspace/src/history/history_reader.rs` (`LeafReadPolicy`),
  `rspace/src/history/instances/rspace_history_reader_impl.rs` (strict `fetch_data`).
- casper: `casper/src/engine/deferred_values.rs` (`ValueFetch`, `state_page_byte_budget`),
  `casper/src/engine/node_running.rs` (bounded page, deferral, value-part serving),
  `casper/src/engine/lfs_tuple_space_requester.rs` (page budget, held deferred page, part fetch).

## Recovery and compatibility

This is not a consensus-rule change: the hashed state is unchanged; only the transfer of the state
and the error a read returns for an incomplete store change. The new fields are additive: an old
peer decodes the legacy defaults and the responder serves it the legacy page. The page budget is
derived from the configured stream message limit by `state_page_byte_budget` (default 256 MiB
minus 1 MiB headroom, clamped to [64 KiB, 32 MiB]); the requester uses the shipped default today
and the configured value can be threaded through later.

## Non-claims

- The laws are `proved-model`: claims about the Lean models, tied to the Rust by the named witness
  tests, not corpus-tied proofs. No new axioms.
- No history pruning, cold-GC sweep or export leases (f1r3node features with their own decision).
- No change to when a reader for an unknown root fails (rholo's deferred-error reader is AUDIT
  C53; f1r3node's #1437 check is tag-only and not clearly stronger).
- The models keep the trie, cold store and validation predicate abstract: they are not a re-proof
  of Blake2b256 content addressing (Law 10) or of a particular store's walk termination (Law 69/70).
