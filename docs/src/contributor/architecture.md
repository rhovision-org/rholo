# Architecture & port status

The port is a Cargo workspace at the repo root — one crate per original sbt module, mirroring the sbt
dependency graph. This chapter consolidates the layer map, per-crate status, rewrite order, and
remaining work (folded from [`AGENTS.md`](../../../AGENTS.md) and the project
[`README.md`](../../../README.md)).

## Layer map

- **Rholang** (`rholang/`, `models/`) — the ρ-calculus interpreter. Key invariants: canonical total
  order (`legacy/models/src/main/scala/coop/rchain/models/rholang/sorter/ScoreTree.scala`),
  capture-avoiding substitution
  (`legacy/rholang/src/main/scala/coop/rchain/rholang/interpreter/Substitute.scala`), reduction
  (`legacy/rholang/src/main/scala/coop/rchain/rholang/interpreter/Reduce.scala`), spatial matching
  (`legacy/rholang/src/main/scala/coop/rchain/rholang/interpreter/matcher/SpatialMatcher.scala`). The
  K-framework semantics under `legacy/rholang/src/main/k/rholang/` are the (unfinished) reference
  semantics. These paths resolve at the pinned revision [`1b7583649`](https://github.com/rhovision-org/rholo/tree/1b7583649/legacy/).
- **RSpace** (`rspace/`) — the concurrent tuple space. Key invariants: join commutativity
  (`legacy/rspace/src/main/scala/coop/rchain/rspace/hashing/StableHashProvider.scala`), deterministic
  COMM (`legacy/rspace/src/main/scala/coop/rchain/rspace/trace/Event.scala`), merge monoid
  (`legacy/rspace/src/main/scala/coop/rchain/rspace/merger/StateChange.scala`,
  `legacy/rspace/src/main/scala/coop/rchain/rspace/merger/EventLogMergingLogic.scala`), Merkle radix
  trie (`legacy/rspace/src/main/scala/coop/rchain/rspace/history/RadixTree.scala`), replay
  (`legacy/rspace/src/main/scala/coop/rchain/rspace/ReplayRSpace.scala`).
- **Rosette** (`rosette/`, `roscala/`) — the C++ actor VM. Key invariants: actor atomicity, reflective
  meta/parent chain, fork-join barrier.
- **Casper** (`casper/`, `block-storage/`, `sdk/`) — CBC-Casper consensus + DAG. Key invariants: >2/3
  finality (`legacy/sdk/src/main/scala/coop/rchain/sdk/consensus/Stake.scala`), fringe/estimator
  (`legacy/block-storage/src/main/scala/coop/rchain/blockstorage/dag/Finalizer.scala`,
  `legacy/block-storage/src/main/scala/coop/rchain/blockstorage/dag/MessageMapSyntax.scala`), block
  validation (`legacy/casper/src/main/scala/coop/rchain/casper/Validate.scala`), merge determinism
  (`legacy/sdk/src/main/scala/coop/rchain/sdk/dag/merging/ConflictResolutionLogic.scala`).
- **Crypto** (`crypto/`) — Blake2b256, `Blake2b512Random`, secp256k1, Curve25519.

## Module status

Ported in dependency-respecting order (easiest/leaf modules first). Each crate mirrors one upstream
Scala module (now under [`legacy/`](https://github.com/rhovision-org/rholo/blob/1b7583649/legacy/)):

| Crate | Status |
|-------|--------|
| `sdk` | **done** (root leaf; Laws 14 & 17; DAG interface: `BlockRequester`/`DagManager`/`DagView`/`DagData` + Casper validation syntax + `FatalError` + primitive syntax) |
| `shared` | **core done** (Base16/Serialize/DagOps/store+KeyValueCache/Stopwatch/LongOps/PathOps/SeqOps/Matcher/Language/Time/Debug helpers + LMDB store under the `lmdb` feature) |
| `crypto` | **done** (Law 19: Blake2b256, Blake2b512Random, secp256k1/Ed25519, Curve25519, PEM key writing) |
| `graphz` | **done** (DOT builder) |
| `models` | **done** (rholang AST + Law 1 sorter + Casper/routing wire layer + JSON serde) |
| `block-storage` | **done** (DAG finalizer + BlockStore/ApprovedStore/BlockDagStorage) |
| `rspace` | **done** (hashing/radix-tree/history/merger + play/replay engine, merger execution `computeTrieActions`, replay verification, reporting, hot-store back-fill, util, state/exporters incl. `traverseHistory`/`validateStateItems` + store-backed instances, store→ReplayRSpace factory, and the disk exporter `RSpaceExporterDisk.writeToDisk` in `state/exporters`) |
| `comm` | **done** (PeerNode/PeerTable + Kademlia gRPC discovery, gRPC/TLS transport client/server/receiver, buffers/PacketOps/StreamHandler, rp Connect/HandleMessages, WhoAmI external-IP discovery + UPnP port-forwarding orchestration + weupnp SSDP/SOAP gateway discovery) |
| `rholang` | **done** (Env + de Bruijn substitution + accounting + spatial matcher + Reduce/dispatch + normalizer/compiler + full parser — map-vs-block disambiguation, `_` wildcard, `bundle+/-/0`, peek `<<-`, method calls, n-ary `par`, multi-receipt `for`; **string method library** (RCHIP #37 — `substring`/`indexOf`/case/`split`/`format`/`toString`, character-indexed), **bit operations** (RCHIP #12 — `bitAnd`/`bitOr`/`bitXor`/`bitNot`/`shiftLeft`/`shiftRight`/`shiftRightUnsigned` on integers, the first four also on byte arrays) and **exact integer arithmetic** (RCHIP #51 — checked `i64` that promotes to `BigInt`, never wraps); **native system contracts** — `rho:registry:{lookup,insertArbitrary,insertSigned:secp256k1}`, `rho:rchain:pos`, `rho:rchain:revVault`/`multiSigRevVault`, `rho:block:data` and `rho:io:http` (RCHIP #54 HTTP claim registry) as Rust system processes over `native_state.rs` (see [`spec/RUST-FIRST.md`](../../../spec/RUST-FIRST.md)); **gas metering** — `Chargeable` + size-proportional costs + `substituteAndCharge` + `ChargingRSpace` produce/consume storage/event charging **and the storage refund on a match** (law 49 — charged before the event and COMM costs, which is what makes it a refund); PrettyPrinter/StoragePrinter + RhoRuntime/ReplayRhoRuntime/ReportingRuntime + `par_ops` in `models`) |
| `casper` | **done** (validate effectful checks, RuntimeManager, merge index/merging, BlockApi/BlockApiImpl, BlockReportApi, GraphGenerator, reporting/rhoReporter, multi-parent Casper, genesis (native system-contract install + de-blessed `createGenesisBlock`; `compute_bonds`/`get_active_validators` read the native PoS leaf), protocol/engine/storage, comm/discovery wiring: CommUtil/BlockReceiverState+not_validated/BlockRetriever/NodeRunning handlers, engine state machines: LfsState/LfsTupleSpaceState/LfsBlockRequester/LfsTupleSpaceRequester/NodeSyncing/NodeRunning/BlockReceiver.apply + NodeLaunch genesis helpers) |
| `node` | **done** (configuration, diagnostics, api incl. Deploy/Propose/Repl gRPC adapters + WebApi/AdminWebApi + DTOs, tonic gRPC + axum HTTP `/api` transport binding, NodeRuntime/Setup assembly + `rnode` binary, web routes/status/version/transaction, effects/runtime REPL, dag, instances incl. ProposerInstance, CLI subcommands (`runCLI` thin-client: deploy/deploy-status/find-deploy/propose/show-block/show-blocks/vdag/mvdag/listen-*/last-finalized/is-finalized/bond-status/status/keygen/repl/eval) backed by tonic gRPC clients, `/reporting` trace route over `BlockReportApi`, `/status` route, `/api/v1` JSON routes, node runtime wiring (`setupNodeProgram`: `RSpaceImporterStore` factory, block receiver/processor streams, transport/protocol server + peer-message stream, `NodeLaunch.apply`, request-dependencies loop, proposer stream + `BlockApiImpl` propose trigger + autopropose tap)); the genesis ceremony boots end-to-end under a 32 MiB worker stack (deep contract recursion), verified by the node-level integration tests (`genesis_boot_exposes_block_over_http`, `http_surface_without_genesis`); the interactive REPL has a rustyline prompt/history/tab-completion + an isolated `eval-*` store; a scripted Docker multi-node pipeline (`docker/rnode/Dockerfile` + `tools/devnet.sh`) boots a 1–5 node network; the `/api/v1/openapi.json` OpenAPI document route is served |
| `rspace-bench` | **done** (criterion crate: `EvalBench` `mvcepp.rho` reduce, `WideBench` `wide-setup.rho`+`wide.rho`, `KeyBench` `Blake2b256Hash` key encode, and raw play/replay `RSpace` produce/consume) |

Deferred (orphaned, not wired into `build.sbt`): `legacy/roscala/`, `legacy/rosette/` (C++ VM).

**Corrected:** the `node` row above listed `revvaultexport` among the done features. It is **not ported** —
there is no Rust module and no CLI subcommand for it (the `Commands` enum has no `RevVaultExport`), and the
Scala oracle is `legacy/node/src/main/scala/coop/rchain/node/revvaultexport/` (seven files: the trie
traverser, the balance getter, the mainnet1 balance/reporting mains). It is a registered deferral in
`spec/RUST-FIRST.md`'s "Still deferred" sense rather than a done feature; a doc that claims otherwise is
the kind of claim this repository treats as a defect.

## Rewrite order & ratings

The 15 components were scoped for a faithful Rust port and rated by difficulty and time. The
**rewrite order is dependency-driven and easiest-first**; it deliberately differs from the
*formalization* phases (which rank by invariant value — see [`AGENTS.md`](../../../AGENTS.md)). Both run
in parallel: laws are proven in phase order while code is ported in dependency order.

### Ratings (Scala main LOC → difficulty → est. person-days)

**The `Main LOC` column is the port-scoping estimate** — the size of the *Scala* module being ported,
read when the rewrite was scoped, and it is what the difficulty and person-day figures below were
derived from. It is **not** the Rust tree's size: the crates have diverged from it (native system
contracts, the `ocapn` crate, and the invariants the port carries structurally rather than in the
Scala's shape), so the Rust tree's own, re-measured LOC is in the table at the end of this section.

| Module | Main LOC | Difficulty | Est. | Depends on | Note |
|---|---|---|---|---|---|
| `graphz` | 231 | Easy | ~1 | `shared` | trivial string builder |
| `sdk` | 678 | Easy | ~3 | `shared` | Laws 14, 17 |
| `crypto` | 1,431 | Easy | ~5–8 | `shared` | 1:1 crate mappings |
| `rspace-bench` | (bench) | Easy | ~3–5 | rspace/rholang/models | gated |
| `block-storage` | 1,074 | Medium | ~7 | shared/models/sdk | finalizer + monotonicity |
| `shared` | 3,092 | Easy–Med | ~10–15 | — | foundational; LMDB FFI |
| `models` | 4,252 | Medium | ~12–18 | shared/crypto | bit-exact sorter |
| `comm` | 3,366 | Hard | ~15 | shared/crypto/models | lock-free buffers, gRPC/TLS |
| `rspace` | 6,840 | Hard | ~20–30 | shared/crypto | concurrency, Merkle, replay |
| `node` | 7,456 | Medium | ~30–45 | casper/comm/crypto/rholang | glue |
| `rholang` | 9,372 | Hard | ~30–45 | models/rspace/shared/crypto | interpreter, gas, matcher |
| `casper` | 9,916 | Hard | ~50 | everything | central hub |
| `roscala` | 4,533 | Hard | ~25–40 | — | **orphaned — defer** |
| `rosette` (C++) | ~50k | Hard | ~80–150 | — | **orphaned — skip** |

Total in-scope (non-orphaned): roughly **200–220 person-days**.

### The Rust tree, re-measured (<!-- recount:date -->2026-12-20<!-- recount:end -->)

`tools/recount-artifact.sh --print` measures it. **Production** is a crate's own `.rs` source with
every `#[cfg(test)]` item removed; **All .rs** is the plain `wc -l` total, so the difference is the
crate's tests, benches and examples. `spec/` evidence harnesses and `vendor/` are listed separately
because neither is part of the node's build.

| Crate | Production LOC | All .rs LOC |
|---|---|---|
| `sdk` | <!-- recount:crate:sdk-production-lines -->1,367<!-- recount:end --> | <!-- recount:crate:sdk-lines -->3,111<!-- recount:end --> |
| `shared` | <!-- recount:crate:shared-production-lines -->3,538<!-- recount:end --> | <!-- recount:crate:shared-lines -->5,590<!-- recount:end --> |
| `crypto` | <!-- recount:crate:crypto-production-lines -->2,383<!-- recount:end --> | <!-- recount:crate:crypto-lines -->4,983<!-- recount:end --> |
| `graphz` | <!-- recount:crate:graphz-production-lines -->394<!-- recount:end --> | <!-- recount:crate:graphz-lines -->837<!-- recount:end --> |
| `models` | <!-- recount:crate:models-production-lines -->9,054<!-- recount:end --> | <!-- recount:crate:models-lines -->14,239<!-- recount:end --> |
| `block-storage` | <!-- recount:crate:block-storage-production-lines -->4,318<!-- recount:end --> | <!-- recount:crate:block-storage-lines -->8,003<!-- recount:end --> |
| `comm` | <!-- recount:crate:comm-production-lines -->5,798<!-- recount:end --> | <!-- recount:crate:comm-lines -->11,651<!-- recount:end --> |
| `rspace` | <!-- recount:crate:rspace-production-lines -->12,246<!-- recount:end --> | <!-- recount:crate:rspace-lines -->19,852<!-- recount:end --> |
| `rholang` | <!-- recount:crate:rholang-production-lines -->24,919<!-- recount:end --> | <!-- recount:crate:rholang-lines -->45,770<!-- recount:end --> |
| `casper` | <!-- recount:crate:casper-production-lines -->51,495<!-- recount:end --> | <!-- recount:crate:casper-lines -->117,610<!-- recount:end --> |
| `node` | <!-- recount:crate:node-production-lines -->30,005<!-- recount:end --> | <!-- recount:crate:node-lines -->66,427<!-- recount:end --> |
| `ocapn` | <!-- recount:crate:ocapn-production-lines -->8,297<!-- recount:end --> | <!-- recount:crate:ocapn-lines -->12,599<!-- recount:end --> |
| `qucalc` | <!-- recount:crate:qucalc-production-lines -->714<!-- recount:end --> | <!-- recount:crate:qucalc-lines -->1,087<!-- recount:end --> |
| `rspace-bench` | <!-- recount:crate:rspace-bench-production-lines -->0<!-- recount:end --> | <!-- recount:crate:rspace-bench-lines -->509<!-- recount:end --> |
| `spec/` + `vendor/` | — | <!-- recount:workspace-lines -->4,757<!-- recount:end --> |
| **total** | **<!-- recount:rs-production-lines -->154,528<!-- recount:end -->** | **<!-- recount:rs-lines -->317,025<!-- recount:end --> over <!-- recount:rs-files -->621<!-- recount:end --> files** |

`casper` is the largest crate at <!-- recount:crate:casper-production-lines -->51,495<!-- recount:end -->
production lines (<!-- recount:crate:casper-lines -->117,610<!-- recount:end --> including tests) — well
past the 9,916 the port was scoped against — because it now carries the node's consensus, merge, gateway
and sync-engine code as native Rust.

### Rewrite order (bottom-up)

`sdk` → `shared` → `crypto` + `graphz` → `models` → `block-storage` +
`rspace` + `comm` → `rholang` → `casper` → `node` → `rspace-bench`. **Defer** `roscala`/`rosette`.

### Findings

- **`rosette`/`roscala` are orphaned** (absent from `build.sbt`, imported by nothing) — deferred.
- **Hoist `Blake2b256Hash`** out of `rspace` into `crypto`/`shared` so `models` stops depending on
  `rspace` (`legacy/models/src/main/scala/coop/rchain/models/ByteStringSyntax.scala`,
  `legacy/models/src/main/scala/coop/rchain/models/FringeData.scala`,
  `legacy/models/src/main/scala/coop/rchain/models/BlockMetadata.scala`).
  **Done**: `Blake2b256Hash` is `crypto/src/hash/blake2b256_hash.rs` and `models/Cargo.toml` has no
  `rspace` dependency.

## Remaining work

The execution core, RSpace, rholang, casper, and the node's pure/API surface are ported — including
the LMDB store, the node transport binding + `runCLI` (thin-client deploy/propose/status/keygen/
repl/eval/listen over tonic gRPC clients), the comm/discovery engine wiring (`CommUtil`/
`BlockReceiver`/`BlockRetriever`/`NodeRunning`), and the full casper engine (the checkpoint and
metadata requesters, `NodeSyncing`, `NodeRunning`, `NodeLaunch.apply`, `BlockReceiver.apply`,
`BlockProcessor.apply`).
The node runtime wiring (`setupNodeProgram`) is also ported: the `RSpaceImporterStore` factory, the
block receiver/processor streams, the transport/protocol server + peer-message stream,
`NodeLaunch.apply`, and the request-dependencies loop.
Remaining:

- **Formalization** — **the per-law status is not restated here, deliberately**: a status repeated by
  hand is one nothing checks, and this bullet carried a stale one for exactly that reason (it said
  laws 3, 4-full, 5 and 7–19 were "stated" long after most became definitions and theorems, and it
  called Law 1 conditional on thirty comparator `axiom`s after the register had counted them down to
  two). The answer to "is this proved?" is
  [`spec/Rchain/Laws.lean`](../../../spec/Rchain/Laws.lean), emitted to
  [`spec/LAWS.md`](../../../spec/LAWS.md) and [`spec/laws.tsv`](../../../spec/laws.tsv) and gated by
  `tools/check-lean-conformance.sh`; [`spec/INVENTORY.md`](../../../spec/INVENTORY.md) is the narrative
  version and [`spec/README.md`](../../../spec/README.md) the entry point. Two facts are worth keeping
  here because they are about *scope* rather than status: Law 19's crypto primitives are axiomatized by
  design (the one deliberate boundary), and Laws 12–13 (Rosette) are **orphaned** — the VM is out of
  scope.
- **Cast / raw-byte remediation** — the ~300 `as`-cast sites from the adversarial audit were **triaged**
  (see [`spec/AUDIT.md`](../../../spec/AUDIT.md) §8): two genuinely untrusted-input narrowing casts were
  fixed; the remainder are documented-faithful Scala fixed-width equivalents. The *safe-by-construction
  type system* itself is done: the sort-indexed `Par<S>` (compile-time Name/Proc) plus the load-bearing
  `Closed`/`WellScoped` refinements and the `free_count` fields that carry Law 5's linearity on the
  AST nodes
  ([`spec/RHO-CALCULUS.md`](../../../spec/RHO-CALCULUS.md)).
