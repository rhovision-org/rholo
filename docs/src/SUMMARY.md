# Summary

[Introduction](introduction.md)

# Part I — Rholang & the ρ-calculus

- [Why rholang](rholang/why-rholang.md)
- [Models of computation](rholang/models-of-computation.md)
- [Processes and names](rholang/processes-names.md)
- [Sends and receives](rholang/sends-receives.md)
- [Names are quoted processes](rholang/names-are-processes.md)
- [Unforgeable names](rholang/unforgeable-names.md)
- [Patterns and matching](rholang/patterns-matching.md)
- [Data structures](rholang/data-structures.md)
- [Control flow and state](rholang/control-flow.md)
- [Joins and concurrency](rholang/joins-concurrency.md)
- [Object capabilities](rholang/object-capabilities.md)
- [Smart contracts](rholang/smart-contracts.md)
- [Language reference](rholang/reference.md)

# Part II — The ρ-calculus, formally

- [The formal layer: how to read this set](formal/README.md)
- [The laws](formal/laws.md)
- [The cost model, and the gate that keeps it honest](formal/cost-model.md)
- [The decimal type, withdrawn (issue #527)](formal/decimal-removed.md)
- [Grammar and sorts](formal/grammar-sorts.md)
- [Substitution and matching](formal/substitution-matching.md)
- [Closedness and the Calculus of Constructions](formal/closedness-coc.md)
- [Concurrency: the model, the calculus, and the soundness theorems](formal/concurrency.md)
- [Effect scheduling](formal/scheduling.md)
- [Determinism of the block state transition](formal/determinism.md)
- [Cross-shard transactions](formal/cross-shard-transactions.md)
- [Progress: the shapes of non-progress](formal/progress.md)

# Part III — The node

- [Consensus (Casper)](node/consensus.md)
- [The tuple space (RSpace)](node/rspace.md)
- [Block merging (RCHIP-02)](node/block-merge.md)
- [Sorted matching (proposal)](node/sorted-matching.md)
- [Storage](node/storage.md)
- [Sync, checkpoints and history](node/sync-and-history.md)
- [Sync operations](node/sync-operations.md)
- [The archive service and its economics](node/archive-service.md)
- [Audit attestations](node/audit-attestations.md)
- [Operating the node](node/operating.md)
- [Ingress admission](node/admission.md)
- [Running a node: testnet now, mainnet later — validator and observer](node/validator-observer-setup.md)
- [Standalone durability and succession (A10)](node/standalone-succession.md)
- [Cross-shard invoke (remote deploy)](node/shard-invoke.md)
- [OCapN interoperability](node/ocapn.md)
- [ERTP: brands, issuers, purses and payments](node/ertp.md)
- [Running a validator: hardware requirements](node/validator-requirements.md)
- [Ringfencing a node](node/resource-ringfence.md)
- [Validator risk, hardware and participation](node/operator-risk.md)
- [Validator economics](node/validator-economics.md)
- [Developer rewards: activating a fee-funded service after genesis](node/developer-rewards.md)
- [Scaling and performance limits](node/scaling.md)
- [Local devnet (Docker)](node/devnet.md)
- [The public testnet](node/testnet.md)
- [The public fleet campaign (`rc-public-fleet`)](node/public-fleet.md)
- [Running a public testnet of your own](node/running-a-public-testnet.md)
- [Updating a running validator](node/updating.md)
- [The history chain](node/history-chain.md)
- [Security audit (October 2026)](node/security-audit.md)
- [Incident history](node/incident-history.md)

# Part IV — Building applications

- [Building applications: local devnet and public testnet](developer/building-apps.md)
- [QuantumOS on Rholo: operator integration](developer/quantum-os.md)
- [Tokens in Rholang: ERTP](developer/ertp.md)
- [ERTP client compatibility matrix](developer/ertp-compatibility.md)
- [Talking to a node from another implementation](developer/ocapn.md)
- [Packaged native channel proxies (A2)](developer/native-channel-proxies.md)
- [Porting an app from rnode](developer/porting-a-client.md)

# Part V — Contributor / port

- [Contribution and interop policy](contributor/contribution-policy.md)
- [Why Rust](contributor/why-rust.md)
- [Architecture & port status](contributor/architecture.md)
- [Decision record: network architecture (#688)](contributor/network-architecture.md)
- [Shard lifecycle and isolation (A3)](contributor/shard-lifecycle.md)
- [Native atomic transactions (A4)](contributor/native-2pc.md)
- [The native/foreign outbox (A6/D6)](contributor/native-outbox.md)
- [The end-to-end capability workload (A9)](contributor/e2e-workload.md)
- [The laws → Rust code](contributor/laws-to-rust.md)
- [On-chain validation phases (Laws 23–25)](contributor/onchain-validation-phases.md)
- [Plan: post-quantum migration](contributor/post-quantum-plan.md)
- [Registry-based contract upgrades (RCHIP #43)](contributor/genesis-contract-upgrade-path.md)
- [Design: governance-set parameters (plan H2)](contributor/governance-parameters.md)
- [Decision record: pre-genesis decisions (#688)](contributor/decision-record-688.md)
- [Decision record: Mainnet decision handoff (#730)](contributor/decision-record-730.md)
- [Decision record: OCapN foreign-peer acceptance (#734)](contributor/decision-record-734.md)
- [Decision record: ERTP interop, nat + set asset kinds (#735)](contributor/decision-record-735.md)
- [Decision record: ordered event-log interference (#763)](contributor/decision-record-763.md)
- [Decision record: no silent stoppage, safe fallback and reset (#785, #788, #789)](contributor/decision-record-131.md)
- [Decision record: typed consensus, messaging and node state (Law 132)](contributor/decision-record-132.md)
- [Decision record: finalising-layer conflict resolution and truthful settlement (#803)](contributor/decision-record-803.md)
- [Decision record: bounded state-export pages, deferred values and strict cold-leaf reads (Laws 134–136)](contributor/decision-record-134.md)
- [Decision record: only an active validator may make a block (C416)](contributor/decision-record-416-sender-is-active.md)
- [Decision record: the merge composes a cost move only when the winning write does not contain it (C417, issue #825)](contributor/decision-record-825-cost-composition.md)
- [Decision record: a sole validator's block is final when it is made (C415)](contributor/decision-record-415-sole-validator.md)
- [Decision record: weak references — a WeakMap with a deterministic sweep (Law 137, issue #812)](contributor/decision-record-812.md)
- [Decision record: ERTP issuer ledgers in Rholang, with native REV settlement (#758)](contributor/decision-record-758.md)
- [Decision record: reverse join cleanup and peek service (#765)](contributor/decision-record-765.md)
- [Decision record: namespace identity before shard placement](contributor/decision-record-namespace-identity.md)
- [Decision record: explicit observed-endpoint exchange for dynamic-IP nodes (#769 follow-up)](contributor/decision-record-769-observed-endpoint.md)

# Part VI — QuCalc: native AI & governance

- [Overview](qucalc/README.md)
- [Quantum operators → the ρ-calculus](qucalc/quantum-to-rho.md)
- [Multi-stakeholder governance](qucalc/multi-stakeholder-governance.md)
- [Architecture](qucalc/architecture.md)
- [Experimental: TreeProc + zero-action ledger concurrent reducer](qucalc/zfa-concurrent-reducer.md)
- [Using the extensions](qucalc/extensions.md)
- [Building a trust network](qucalc/trust-network.md)
- [Examples](qucalc/examples.md)
- [Upstream references](qucalc/references.md)

# Part VII — Testnet acceptance

- [Testnet acceptance specification](spec/testnet-acceptance.md)
- [Gate terms](spec/gate-terms.md)
- [Gate measurement](spec/gate-measurement.md)
- [The bounded adversary](spec/adversary.md)
- [Failure-mode HAZOP and disposition](spec/failure-hazop.md)
- [Deadly embrace: representability, shape and root cause (HAZOP)](spec/stall-coverage.md)
- [Node diagnostics](spec/node-diagnostics.md)
- [Resource safety case](spec/resource-safety-case.md)
- [RCHIP #55 — liveness enforcement](spec/rchip-55-liveness-enforcement.md)
- [What a joining node trusts](spec/trust-model.md)

# Part VIII — Methodology

- [Methodology: the papers and how to use them](methodology/README.md)
- [Paper A — The law-first port (draft)](methodology/law-first-port.md)
- [Paper B — Auditable development by AI agents (draft)](methodology/agentic-assurance.md)
- [Paper C — Release claims and derived readings (draft)](methodology/release-claims.md)
- [Paper D — The Rho Calculus Machine (draft)](methodology/rho-calculus-machine.md)

# Part IX — Interoperability

- [Interoperability: transpiling to Rholang and speaking to the o-cap network](interop/README.md)
- [Principles of interoperability with object-capability chains and networks](interop/principles.md)
- [CapTP and OCapN: a foreign vat's object as a Rholang capability](interop/captp-ocapn.md)
- [Agoric JavaScript (Jessie and Endo) to Rholang — the js2rho mapping](interop/javascript.md)
- [F1R3FLY's f1r3lang to Rholang](interop/f1r3lang.md)
- [ALUX's Tolang to Rholang](interop/tolang.md)
- [ASI:Chain and F1R3FLY shards — a Rholang-family chain](interop/asi-chain.md)
- [The translation matrix](interop/matrix.md)

---

- [Navigation for AI agents](ai-entrypoint.md)
- [Laws reference for AI agents](ai/laws-reference.md)
