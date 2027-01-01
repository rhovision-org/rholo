# Decision record: weak references — a WeakMap with a deterministic sweep (Law 137, issue #812)

**Status: proposed; model, register rows and Rust implementation in this PR.**

## Decision

Add **Law 137a–137c** and a bounded weak-map primitive for compilers of dynamic languages (issue
[#812](https://github.com/rhovision-org/rholo/issues/812), suggested by Dan Connolly in
`rhovision-org/js2rho` PR #33):

- **Surface — the WeakMap only, keyed.** A fixed system channel `rho:weak` (byte 35, `BodyRefs::WEAK`)
  with five operations: `set(map, key, value, ret)`, `get(map, key, ret)`, `has(map, key, ret)`,
  `delete(map, key, ret)` and `collect(ret)`. `map` and `key` are names the program made with `new`;
  knowing the name is the capability. A weak set is a weak map whose values are `Nil`. There is **no
  listing operation**, no `WeakRef`, no `FinalizationRegistry`, no finalizers.
- **Storage.** One native leaf per `(map, key)` slot under a new trie prefix `PREFIX_WEAK = 0x0D`
  (`rspace/src/native_store.rs`), holding the canonical `Par` bytes of the key and the value
  (`rholang/src/weak_map.rs`). Each call is charged the encoded bytes it moves through
  `Costs::native_store_cost` (the C301 precedent).
- **Held (Law 137a).** A key is *held* when it occurs in a stored term of the committed state — a
  datum leaf, a continuation leaf, a join leaf, or any native leaf other than the weak table itself —
  or in the value of an entry whose key is already held (the ephemeron closure). A sweep keeps
  exactly the held entries and drops the rest, including an entry whose own value mentions the key.
- **The sweep (Law 137b).** A `collect` call sets a per-runtime request; at the end of that deploy's
  `evaluate_with_env` — on the post-deploy state, on both the play and replay runtimes through the
  same function (`rholang/src/weak_sweep.rs::sweep_after_collect`; the hook is in
  `rholang/src/runtime.rs`) — the runtime walks the committed trie from the current history root
  (`HistoryRepository::walk_leaves`, `History::node_bytes`), unions the hot-store and native
  overlays (deletions only remove terms, so the union over-approximates the held set and can never
  drop a held key), computes the closure, charges the deploy for the bytes scanned **before**
  applying anything, and then deletes the unheld entries as the deploy's own native actions
  (`NativeWriter::Deploy(ordinal)`). An unaffordable `collect` is an ordinary failed deploy with no
  deletes applied. No block-pipeline, checkpoint, merge or API change.
- **Observation (Law 137c).** After a sweep no stored term names an unheld key, so no state-resident
  program can pass it to a keyed read; with no listing operation, a holder of a key always reads the
  same value before and after a sweep. The residual observer is a holder of the key bytes off-chain,
  or a later deploy that carries the key: such a holder can observe absence after a sweep and learns
  only that the key was not otherwise mentioned in the state at that `collect`. That residual is
  stated, not proved away.
- **Non-claims.** No tuple-space garbage collection (data on unreachable names is untouched — the
  issue's own "not checked" line stays unanswered here), no `WeakRef`/`WeakSet`/`WeakArray`, no
  finalizers, no enumeration, no gas refund on a swept entry, no release claim. The rows are
  `proved-model` with named Rust witnesses.

## Why

Issue #812 names the consumer: js2rho compiles JavaScript, Smalltalk and Newspeak to Rholang and its
compiled subset lists `new WeakMap()` (as "a cell holding a Rholang map") and Agoric's
`weakMapStore`; its Smalltalk decision 37 records that weak collections "keep what they hold | Rholang
does not tell when an object is no longer used". `rspace/src/native_store.rs` states the situation
plainly: no garbage collection. A weak map is the Pareto slice of the issue — the construct the
compiled subset actually uses, and the one whose clearing is unobservable inside the state because
every key a state-resident program can name is held. `WeakRef`, `FinalizationRegistry` and
`WeakArray` are not in the compiled JS subset (`docs/subset.md` lists no `WeakRef` or
`FinalizationRegistry`), would add observable clearing (the information channel the issue warns
about) and finalizer scheduling, and are left to separate decisions. Pre-launch is the cheap time for
a new system contract and a new native prefix (#51-class); after genesis it is hard-fork-class.

## What changed

- Lean model and rows: `spec/Rchain/Weak.lean` (`Reach`, `sweep`, `law137a–c`); register rows
  `137a`, `137b`, `137c` in `spec/Rchain/Laws/Chunk10.lean`; `lawCeiling` 136 → 137,
  `entryCeiling` 204 → 207. Each row is `proved-model` with a `formal` proposition, a `mutant` and a
  `falsifier`, and named Rust witness tests.
- rspace: `rspace/src/native_store.rs` (`PREFIX_WEAK`, `overlay_slots`),
  `rspace/src/history/history.rs` (`History::node_bytes`),
  `rspace/src/history/instances/radix_history.rs`, `rspace/src/history/history_repository.rs`
  (`walk_leaves`), `rspace/src/rspace.rs` (`walk_state_leaves`), `rspace/src/replay_rspace.rs`
  (`inner`).
- rholang: `rholang/src/weak_map.rs` (leaf codec, slot, occurrence patterns, keyed operations),
  `rholang/src/weak_sweep.rs` (the sweep: `plan`, `collect_parts`, `sweep_after_collect`),
  `rholang/src/system_processes.rs` (`rho:weak` handler), `rholang/src/native_state.rs` (`store`),
  `rholang/src/runtime.rs` (the sweep request and its end-of-deploy hook in both runtimes).
- Docs: `spec/INVENTORY.md` rows, the reading in `docs/src/formal/laws.md`, the law-map row in
  `AGENTS.md`.

## Recovery and compatibility

Not a consensus-rule change for any state that never uses `rho:weak`: no existing leaf, rule or hash
changes. A state that uses it carries `PREFIX_WEAK` leaves that other readers treat as opaque native
leaves. The deploy is deterministic (the sweep reads only the committed state), replayable (the same
function runs on the replay runtime), and its deletes travel as ordinary deploy-attributed native
actions. A `collect` that cannot pay is a failed deploy (Law 51/131a shape), not a node fault. This
is a pre-launch #51-class addition: it needs activation with the new node version.

## What it does not claim

The laws are `proved-model`: claims about the Lean models tied to the Rust by the named witness
tests, not corpus-tied proofs; no new axioms. Occurrence is tested by byte patterns whose match is an
over-approximation of "the name occurs in the term" — a false positive keeps an entry alive. The
sweep is O(state) work paid by the caller's phlo; its cost is measured at the charge point, and a
deploy that cannot cover it applies no delete.
