# Changelog

## Unreleased

- **A deploy that transfers from its deployer's own vault is refunded after a merge (C417,
  [#825](https://github.com/rhovision-org/rholo/issues/825)).** The merge kept the vault value the deploy
  wrote, which has the phlo charge in it but not the refund, and dropped the refund: the deployer paid the whole
  limit and the difference left the supply. Later deploys' charges, a producer's fee and a later
  transfer in the same block could be dropped the same way. A failed deploy's cost accounting, which
  the merge dropped entirely because a failed deploy has no deploy chain, is now composed too. Law
  97c is amended in place. **This changes merged states: every node
  of a network must take it together, and it does not replay a chain that merged such a deploy under the old rule.**
  Decision: [`decision-record-825-cost-composition.md`](docs/src/contributor/decision-record-825-cost-composition.md).
- **Only an active validator may make a block (C416).** A block signed by a key with no stake used to
  pass validation. It is now refused as `sender-not-active` unless a highest block it builds on names
  its sender with stake, and as the retryable `sender-unverified` when the only ones that do failed
  validation on this node. A newly activated validator builds its first block on the newest blocks. **This changes block validity: every node of a network must take it together.** No
  existing Testnet or Playground block is affected.
- **A lone validator's deploy is final when its block is made (C415).** With `--propose-on-deploy` and no
  `--autopropose`, the newest deploys on a one-validator chain stayed unfinalized until somebody sent
  another, because finality waited for three more blocks and nothing asked for them. The finalized read
  (Law 125, amended in place) now also takes the newest block of a chain on which one validator has been
  the whole active set since genesis, from that validator's third block on. No block is added. The fringe recorded in blocks, block validation,
  the wire and stored data are unchanged, and so is every chain with more than one validator at genesis.
  Decision: [`decision-record-415-sole-validator.md`](docs/src/contributor/decision-record-415-sole-validator.md).
- **OCapN foreign-peer acceptance (A5/D5 residual [#734](https://github.com/rhovision-org/rholo/issues/734),
  parent #688).** A committed harness drives Agoric's published `@endo/ocapn` 1.1.1 over its
  WebSocket netlayer against a real `rnode`, one fresh node per scenario: server-identity challenge
  verification and wrong-key refusal, ERTP capability import and brand pass-back, a denied ERTP arm
  refused before a deploy with chain height unchanged, single-facet and revoke-all refusal while a
  returned purse and an observed block remain readable, per-capability and per-session bridge-bound
  refusals, and peer-kill survival with a native signed deploy still landing. The OCapN Python
  conformance suite at `31f0b806108a55d76a6ede5af7e413818dfb9221` passes 24/24 against the live node
  over `tcp-testing-only` as the independent protocol/session control. Harness:
  `tools/ocapn-foreign-peer/` and `tools/ocapn-foreign-peer-drill.sh`; evidence
  [`spec/audit/evidence/a5-ocapn-foreign-peer-20261219/`](spec/audit/evidence/a5-ocapn-foreign-peer-20261219/);
  runbook `spec/audit/runbooks/a5-ocapn-foreign-peer-20261219.md`; scope
  [`docs/src/contributor/decision-record-734.md`](docs/src/contributor/decision-record-734.md).
  **D5 remains unticked**: there is still no published session-level foreign `noise` peer
  (`@endo/ocapn-noise` is unpublished with no netlayer, and the suite's new `Noise_XK` meta-netlayer
  is a different protocol from this node's Endo-XX `noise`); session-to-deployer binding (Law 63a /
  AUDIT C221), registry GC and durable revocation remain non-claims. No consensus, genesis,
  block-format, reducer, fee-rule, state-leaf, Rholang, CapTP-wire or Lean-law change; no RC arm;
  no D7 change.
- **The end-to-end capability workload (A9 [#749](https://github.com/rhovision-org/rholo/issues/749),
  parent #688).** One reproducible single-host workload with three sequential scenes: three two-leg
  escrow commits on a two-shard gateway, five signed remote invokes in each direction between two
  isolated networks, and three outbox intents delivered exactly once to the CapTP fixture peer. The
  `a9-e2e-workload-v1` report records submit-to-reply, submit-to-settlement and
  enqueue-to-delivery times, inclusion blocks and finalized height/lag; no timing value is an
  assertion. The composite shape is measured: the coordinator reads a leg's reply from finalized
  state, so a `propose-on-deploy`-only gateway can stall finality and miss the reply past its 30 s
  phase timeout, while autopropose keeps it visible near that same timeout; a terminal abort is
  retried with a fresh transaction id and recorded. Evidence:
  [`spec/audit/evidence/a9-e2e-workload-20261206/`](spec/audit/evidence/a9-e2e-workload-20261206/);
  design and non-claims:
  [`docs/src/contributor/e2e-workload.md`](docs/src/contributor/e2e-workload.md). One host, loopback,
  three sequential scenes — not a throughput, scaling or off-host claim; #686's public demonstration
  remains open and the outbox still uses the in-tree fixture rather than a foreign participant. No
  consensus, genesis, block-format, reducer, fee-rule,
  system-process, durable-identifier or Lean-law change; no RC arm; no D7 change.
- **Native/foreign async outbox: the consensus intent, the node worker and the D6 failure matrix**
  (A6 [#740](https://github.com/rhovision-org/rholo/issues/740), parent #688). `rho:rchain:outbox`
  records an immutable foreign-call intent under `PREFIX_OUTBOX = 0x0C` in the same deploy as the
  native effect it belongs to; an operation key over `(deployer, nonce)` makes a retry idempotent and
  a different payload under the same nonce a named refusal. Payloads are validated **crossable** at
  enqueue (the `par_value::par_to_value` domain), canonically encoded, bounded (64 intents per block,
  16 KiB payload) and priced before mutation. An off-by-default, per-shard worker scans the finalized
  tip's trailing window through the per-block index leaf, writes a `Pending` delivery record before
  any CapTP call, and records `Delivered`/`Refused`/retry durably in a node-local LMDB ledger; it dials
  exactly one configured peer, because an intent's locator is caller-chosen consensus data. A
  read-only admin `GET /api/v1/outbox` reports counts and the pending queue; there is no force-retry
  route. The separate-process `ocapn-outbox-peer` fixture supplies an idempotent, persistent sink and
  lost-reply/refusal/crash controls. **A session now retains an answer's imports** (it no longer
  tells the peer to release an object the resolver is about to deliver to). Witnesses:
  `rholang/src/outbox.rs`, `rholang/src/native_state.rs`, `rholang/src/system_processes.rs` and
  `casper/src/outbox/` unit tests; `casper/tests/outbox_intent.rs` (intent + native effect in one
  post-state, key agreement, determinism); `node/tests/outbox_par_value.rs` (the mirrored validator);
  `node/tests/outbox.rs` (delivery once, lost reply retried, refusal with finality untouched,
  unreachable peer, worker disabled, SIGKILL restart) and `ocapn/tests/outbox_peer_round_trip.rs`.
  Evidence: [`spec/audit/evidence/a6-d6-native-outbox-20261205/`](spec/audit/evidence/a6-d6-native-outbox-20261205/);
  design and non-claims:
  [`docs/src/contributor/native-outbox.md`](docs/src/contributor/native-outbox.md). D6 remains
  **partial**: no foreign transactional participant adapter or foreign atomicity, no
  session-to-deployer binding, no outbox/delivery GC, and exactly-once only against a peer that
  dedupes operation keys. The prefix, leaves, urn and dispatch ids are consensus-visible but
  pre-mainnet; no genesis content, reducer, fee rule or Lean law changes; no RC arm; no D7 change.
- **ERTP interop: `nat` + `set` asset kinds and the Agoric-shaped surface** ([#735](https://github.com/rhovision-org/rholo/issues/735)).
  `makeIssuerKit` gains `(name)` and `(name, kind)` forms for the `nat` and `set` kinds; `copySet` was
  refused by name at this slice. A `set` amount is a canonical `ParSet` of ground scalars (256
  elements / 1 KiB each / 16 KiB total), and the ledger's brand and holding leaves carry the kind.
  The issuer answers `getAllegedName`, `getAssetKind`, `isLive` and `burn`, the mint `getIssuer`, the
  purse `getAllegedBrand`, and the deposit facet `receive` as well as `deposit`;
  `getCurrentAmountNotifier`/`getRecoverySet`/`recoverAll` reply a named unsupported refusal. The
  brand stays a bare name and `displayInfo` is deliberately not stored. A `nat` balance stays a bare
  `Int`; a `set` balance is `(brand, set)`. The algebra is proved once in
  [`spec/Rchain/Amount.lean`](spec/Rchain/Amount.lean) (Law 129) and tied to the contract and native
  tests. Witnesses: `casper/tests/ertp.rs` (set algebra, deposit/withdraw/burn, accessors, `receive`,
  unsupported kind) and the native ledger's set tests. **Consensus-visible but pre-mainnet:** the
  `PREFIX_ERTP` leaf format and genesis ERTP content change (no chain has run `PREFIX_ERTP`, no
  genesis post-state hash is pinned); see `spec/GENESIS.md` and
  [`docs/src/contributor/decision-record-735.md`](docs/src/contributor/decision-record-735.md). Not
  claimed at this slice: `copySet`/`copyBag`, arbitrary-precision `NAT`, brand facets, `displayInfo`,
  notifiers, recovery, and set amounts over CapTP (Syrup has no set). No reducers, fee rules or RC
  arms change.
- **ERTP interop: the `copyBag` asset kind** ([#735](https://github.com/rhovision-org/rholo/issues/735)
  follow-up). `makeIssuerKit(name, "copyBag")` adds the third kind. A `copyBag` amount is a canonical
  `ParMap` from a bounded ground label to a positive `Int` count (256 labels / 1 KiB per label /
  depth 64 / 16 KiB total; names, URIs, capabilities, processes and remainders are refused; zero
  counts are normalised away and sums are `NonNegI64`-bounded). `add` sums counts, `subtract`
  requires every count, `isGTE` is the pointwise order, and `min`/`max` refuse two incomparable bags.
  Law 129 gains `copyBag_subtract_add` (`(x + y) - y = x`, the identity Agoric's
  `amountProperties.test.js` exercises) and `copyBag_add_not_idempotent`; `set` remained as delivered
  at that slice, and its addition was amended to disjoint union on 2026-12-07 (below).
  Witnesses: `casper/tests/ertp.rs`, the native ledger's bag tests, and the CapTP map-shape test.
  **No typed copy-bag wire form is claimed:** a string-labelled bag crosses as an ordinary Syrup
  `Struct`, a non-string label is refused, and the peer learns the kind from `getAssetKind`. Not
  claimed: `copySet`, arbitrary-precision `NAT`, brand facets, `displayInfo`, notifiers, recovery.
  The `PREFIX_ERTP` kind tag is additive and pre-mainnet; no reducers, fee rules or RC arms change.
- **ERTP interop: set `add` is a disjoint union** ([#735](https://github.com/rhovision-org/rholo/issues/735)
  follow-up, 2026-12-07). dckc's [draft #752](https://github.com/rhovision-org/rholo/pull/752) showed
  that plain set union is not an Agoric `AmountMath` kind: `(x + y) - y = x` fails and a set cannot
  record that an element arrived twice. The native `setUnion` op, which the contract's set `add`
  already calls, now refuses two sets that share an element with `(false, "the sets overlap: adding
  set amounts is a disjoint union")`; a deposit that would overlap the purse's balance is refused
  before the payment is consumed, so the payment stays live. Plain union remains only in
  `ertp_total_set`, the informational total over live holdings (a lower bound on minted elements).
  Law 129 is amended in place: set idempotence is replaced by
  `set_add_eq_some_union_iff_disjoint`, `set_add_overlap_refused`,
  `set_subtract_add_of_disjoint` and `set_add_self_eq_some_iff_empty`. Nat stays `NonNegI64`;
  `checkedNatAdd` models the per-amount boundary, and no aggregate mint-supply bound is claimed
  (the ledger has no mint counter). `ERTP.rho` and the genesis content are unchanged. Not claimed:
  BigInt nats, unforgeable/remotable set elements or copyBag labels (Zoe invitations), and the
  generic `AmountMath` class / corpus proposed in #752. No reducers, fee rules or RC arms change.
- **OCapN membrane attenuation, bounds and revocation** (A5 slice 2 [#713](https://github.com/rhovision-org/rholo/issues/713),
  parent #688). The **published** chain capabilities now expose exactly their documented arms —
  `rho:rchain:ertp` answers `makeIssuerKit` and `getRevIssuer`, `revVault` its fixed `getBalance` — and
  a denied method is refused before a budget token, a term or a deploy. Returned capabilities keep
  their contract's own arms. Bridged deploys gain a **per-session** share (2/s of the node's 4/s,
  keyed on the node's fresh per-session identifier; a per-connection resource bound, not a deployer
  identity), and message-method calls gain a **per-session and node-wide registration bound** (64 per
  session, 8,192 per process) with named refusals instead of unbounded `insertArbitrary` growth. An
  operator can revoke a facet or the whole bridge at runtime through admin
  `POST /api/v1/ocapn/revoke`, with `GET /api/v1/ocapn/revocations` listing it; revocation is
  in-memory and node-local, refuses new operations, and leaves finalized blocks, receipts and
  already-held capabilities readable. `invoke_member_term` now applies the `check_renderable` method
  rule that `invoke_term` already applied. Witnesses: `node/tests/ocapn_membrane.rs` (attenuation,
  returned-arms, revocation, native deploy with every CapTP listener disabled) and the budget unit
  tests in `node/src/api/ocapn.rs`. Evidence:
  [`spec/audit/evidence/a5-ocapn-membrane-20261205/`](spec/audit/evidence/a5-ocapn-membrane-20261205/).
  D5 remains **partial**: no published session-level foreign `noise` peer, no session-to-deployer
  binding (Law 63a / AUDIT C221), no registry GC, no durable revocation. No consensus, genesis,
  block-format or reducer change; no RC arm; no D7 change.
- **Packaged native channel proxies: CLI, owner-authenticated gate and the D2 subset witness** (A2
  [#711](https://github.com/rhovision-org/rholo/issues/711), parent #688). `rnode channel
  install|package|send|receive|peek|receipt|grant|revoke` drives the packaged channel; the reference
  `OwnerGate.rho` now registers `(0, *gate)`, binds its value parameters, captures the installer as
  the owner and authenticates owner-signed `grant`/`revoke`, pruning a revoked caller's pending
  receives with a `("error","revoked")` receipt. The client gains grant/revoke term builders,
  payload-literal parsing and an operation ID over the normalized payload; the frozen operation-ID
  preimage and golden vector are unchanged. Witnesses: `casper/src/protocol/channel_proxy.rs` unit
  tests, `casper/tests/channel_proxy_replay.rs` (play/replay equality for install, grant, calls and
  revoke), `node/tests/channel_proxy.rs` (two networks: grants, denial, dedupe, lost reply, client
  resume, revocation-during-wait) and `node/tests/channel_cli.rs` (the CLI end to end, including a
  fresh-process receipt). Evidence:
  [`spec/audit/evidence/a2-channel-proxy-20261205/`](spec/audit/evidence/a2-channel-proxy-20261205/).
  D2 remains **partial**: no `remoteCap!(msg)` interpreter syntax, no automatic local continuation,
  no subscription/join, no owner rotation, no durable outbox. No consensus, genesis, block-format,
  reducer or system-process change; no RC arm; no D7 change.
- **The built-in exact decimal type is removed before mainnet** (issue #527, option R). Wire tag 35 is
  `reserved` and a sender gets the existing `Malformed("expr_instance")` refusal; the `1.5d` literal no
  longer parses; sort rank 14 is retired and never reused. `models/src/decimal.rs` and
  `spec/Rchain/Decimal.lean` are archived in place as commented code, Law 87a–e are `retired` in the
  register, and [`docs/src/formal/decimal-removed.md`](docs/src/formal/decimal-removed.md) records what
  was built, why it went and what a future attempt must do differently. A chain that was decimal-free
  replays unchanged; a chain that ever carried tag 35 or a `d` literal cannot be replayed and needs a
  fresh genesis. `Release:decimal-genesis` is withdrawn in the #51 ledger.
- **Shard lifecycle policy and the D3 isolation witness** (A3 [#719](https://github.com/rhovision-org/rholo/issues/719),
  parent #688). A new [shard lifecycle page](docs/src/contributor/shard-lifecycle.md) records
  create/join/recover/retire and the partition policy. `node/tests/shard_lifecycle.rs` runs two
  shard genesis ceremonies into two partitions with disjoint membership and asserts distinct genesis
  identities, wrong-shard ingress refusal, independent finality and an alone restart of each lane
  from its stopped store. Evidence:
  [`spec/audit/evidence/a3-d3-isolation-20261204/`](spec/audit/evidence/a3-d3-isolation-20261204/).
- **Generalized native 2PC over gated read/write legs** (A4 [#721](https://github.com/rhovision-org/rholo/issues/721),
  parent #688). The coordinator now accepts an **invoke** leg that calls an ordinary Rholang
  participant's `prepare`/`commit`/`abort` arms, alongside the original REV-escrow leg. The reference
  [`TransactionalGate`](examples/transactional-gate/TransactionalGate.rho) holds one versioned
  resource and one reservation, refuses a conflicting or stale prepare, and applies a committed
  delta exactly once. The caller signs the canonical intent digest; the coordinator signs the same
  digest at commit; the participant verifies both with `rho:crypto:secp256k1Verify` and refuses a
  wrong signer or digest. The [native atomic transactions page](docs/src/contributor/native-2pc.md)
  records the protocol, the participant-defined isolation rule, the trust model and D-2R, and the
  limits. Tests: `casper/tests/generalized_txn.rs`, `casper/tests/gateway_generalized.rs`,
  `node/tests/generalized_txn.rs`. Building the escrow witness also found and fixed a recovery race
  where `recover_in_flight` could overwrite a decision from a stale scan (it now re-reads under the
  per-`txn_id` lock). Escrow evidence:
  [`spec/audit/evidence/a4-d4-native-2pc-20261204/`](spec/audit/evidence/a4-d4-native-2pc-20261204/).
- **Standalone observer succession and the D8 witness** (A10 [#712](https://github.com/rhovision-org/rholo/issues/712),
  parent #688). The succession half of standalone durability is now witnessed: an unbonded observer
  verifies the master's checkpoint certificate against the genesis bonds, follows a post-anchor block,
  and on device loss its **own data directory** starts as the standalone with the same genesis
  descriptors and the operator-held genesis-bonded validator key. The successor keeps the genesis
  identity, reports `proposer: true`, proposes above the observer's chain and finalises a new anchor;
  the pre-loss deploy is still resolved by deploy id and its effect is not duplicated. A separate
  subprocess test `SIGKILL`s a real `rnode` and restarts the same store. Wrong-genesis pins, a corrupt
  stored certificate and a disjoint foreign bond set are refused with named reasons; a key outside the
  genesis bonds can serve but cannot extend the chain. The
  [succession page](docs/src/node/standalone-succession.md) records the procedure, the recovery-point
  fields and the non-claims (no restore-to-device, no embedded node API, no backup-file manifest, no
  boot-time foreign-superset bond rule). Evidence:
  [`spec/audit/evidence/a10-d8-succession-20261205/`](spec/audit/evidence/a10-d8-succession-20261205/).
- **Multi-shard cold join, checkpoint restart and forkless developer rewards** (#689 D-3/D-4, #704).
  A cold child-shard joiner restores its genesis trie from the bootstrap's per-shard checkpoint
  certificate: a non-owning shard no longer ends the walk with an empty page, an empty `last_path`
  no longer loops, and `/api/v1/shards` publishes each shard's `genesisHash`. A restart refuses a
  stored fringe that disagrees with the genesis-derived anchor instead of falling back to genesis.
  The forkless developer-rewards gate is `met` on a passing 18-arm live census; the evidence records
  are under [`spec/audit/evidence/`](spec/audit/evidence/).

## v0.1.0 — 2026-10-25 (pre-release)

The first tagged release of rholo, the Rust RChain node rewritten from the Scala rnode. It is the build
for the public testnet (`testnet.rhobot.net`, validators in nyc3 and ams3) and the Rholang playground
(`playground.rhobot.net`). **This is a testnet release, not a mainnet release:** the mainnet gate
[#428](https://github.com/rhovision-org/rholo/issues/428) is still open.

Tag `v0.1.0` → `dev` at `a5259969a`. This release covers 2,185 commits, from the first Rust commit
(13 Aug 2026) to that head. Work before the move to the community org is dated, and work after it
cites PR numbers.

### Highlights

- **Any validator can propose, with no coordination.** With `--propose-on-deploy` and attestation on by
  default, whichever bonded validator receives a deploy proposes it. The others attest, and the deploy
  finalises. No round-robin script, designated proposer or `--autopropose` heartbeat is needed.
  (#80, #215, #219, #379, #395)
- **Validators can go down and come back.** When one of four equal validators stops, the others keep
  finalising at 75% of stake. A restarted validator rejoins the tip in under 20 s with no operator
  action. An eight-validator net with one validator partitioned now finalises, and it reconverges
  after the partition heals. (#213/#216, #223/#230, #392, #402, #408, #410, #411, #444, #450)
- **Dynamic validator set.** The whole lifecycle runs on chain: observer → trusted → bonded → active
  → withdrawing → paid out. The active set is drawn at random, weighted by stake, at each epoch
  boundary. Slashing is graded by the offence, and delegated stake is supported. Testnet acceptance
  rows A2.1–A2.5 cover this. (#36, #182–#186, #193, #198, #201, #206)
- **Consensus across continents.** The testnet runs four equal validators on two hosts, one in New
  York and one in Amsterdam, so every 3-of-4 quorum crosses the Atlantic.

### The Rust port itself (13–22 Aug 2026, before the move)

- The whole node is rewritten in Rust as a Cargo workspace, one crate per original sbt module. The
  Scala tree is preserved at `1b7583649`.
- A formal specification in Lean 4 and Coq comes first. The spec is the reference, not the Scala
  node. The CBC-Casper finality rule is reconstructed in TLA+.
- The registry, PoS and REV vault system contracts run natively in Rust, including the bond and
  withdraw handlers.
- The type system enforces the calculus: a compile-time Name/Proc sort, `Sorted<Par>` canonical
  forms, `Closed`/`WellScoped`/`FreeCount` refinements, and non-negative stake and balance types.
- No production code path can panic. Every store, DAG, lock and deserializer call is fallible, and
  untrusted input is validated where it enters.
- Gas is charged in proportion to size. Phlo limits are enforced and the matcher is bounded.
- Two red-team audits and a full-system HAZOP were run (R1–R12), with a test-coverage gate.
- A full OpenAPI v1 schema, LMDB storage, the REPL, and a Docker multi-node pipeline.

### Consensus and liveness

- Finality counts the live weight set, and a validator outside the live partition no longer voids a
  finality candidate. (#108, #216)
- The round gate escapes a stall on an elapsed monotonic clock. (#215, #379, #395)
- A quorum-supported liveness clock, bounded hash announcements and a missing-parent lease. (#408)
- A block waiting on a missing parent is held until the parent arrives instead of being dropped.
  (#230, #231, #238)
- Block merging (RCHIP-02) is deterministic. The fringe record is a function of its key (C215),
  concurrent native writes conflict cleanly, and the native merge relation is recorded on chain.
  (#101, #280, #299, #304, #331)
- Merge search and the ingress pipeline are bounded. (#121, #141, #147, #151)
- A deploy that can never be included is refused, and a silent block says why. (#365)
- Same-channel state survives a four-validator rejoin, and each channel is diffed once.
  (#434, #444, #448–#451)

### Resource safety (#420)

- Host resource sampling with a degraded/headroom status. The node refuses to start below the
  resource floor. (#439, #440)
- The deploy pool is bounded in bytes, and work below the admission floor is refused. (#442, #443)
- Failure and fallback states are durable, and the safety case is in the book. (#436, #446)

### Proof of stake and validator economics

- The epoch model adds a staking vault, a reward split, committed rewards and staged withdrawal
  with quarantine.
- Deploy fees are the only validator reward. Nothing is minted. The signer takes `executor-share`
  (25% by default), and the rest is split by stake each epoch.
- `fundPot` lets anyone add to the reward pot without a fork. (#373)
- Equivocation is slashable, slashes are bounded by the offence, and absence costs income.
  (#182, #184, #185, #186, #198)
- A multi-signature REV vault is installed at genesis.

### Genesis and fork readiness

- An activation schedule stages block versions by height. (#373)
- The minimum phlo price and the maximum number of parents are committed into genesis state and
  checked against every block. (#373, #376)
- A developer allocation that vests linearly over 36 months. Its recipient is a genesis parameter,
  defaulting outside dev mode to the repository's production address. (#388, #467)
- The rooted-name master dictionary and the RhoGOV governance class contracts are installed at
  genesis. (#194)

### Rholang

- RCHIP #12: bit operations. (#279)
- RCHIP #37: string functions. (#47)
- RCHIP #39: binary deploy attachments, read with `rho:attachment:N`. (#53)
- RCHIP #51: exact integer arithmetic. Overflow promotes to BigInt. (#49)
- RCHIP #54: `rho:io:http`, a deterministic HTTP-result oracle. (#48)
- An exact decimal value type, with its Lean tie. (#389, #390)
- Block timestamps in the header, exposed through `rho:block:data`. (#44, #45)
- Parser and matcher fixes found by running 165 legacy `.rho` programs, plus a bounded AST depth.

### Interoperability

- OCapN over Noise, websocket and Unix-socket transports, passing 24/24 conformance tests. A peer
  can hold an ERTP issuer, with REV as an ERTP brand. (#248, #251, #268, #269, #271, #272)
- Multi-shard nodes, cross-shard invoke and a two-phase-commit transaction gateway (laws 26–29).
- The Rholang reducer compiles to wasm32. (#187, #188)
- A deployer index, a faucet that reports each drip's outcome, an OpenAPI document and `/health`.
  (#246, #277, #306, #355)

### Recovery and operations

- A reconciliation tool and `--restore-from-master` for a diverged chain. (#301, #312, #321)
- `--sync-anchor` restores to a named block, and its ancestry travels with it. (#303)
- Untrusted state-sync data is refused, and restore fails closed. (#383, #402, #410, #411)
- A failed reset stops the node, and an interrupted reset can be repaired. (#325, #330, #343)
- Builds name the commit they came from. CI builds a static musl `rnode` with a checksum. (#32)

### Security and assurance

- There is no `unsafe` code. 80 laws are machine-checked in Lean 4 and Coq, and CI checks the law
  register against the code.
- Red-team, type-safety, HAZOP and production-readiness wargame passes were run, and every finding
  is closed in the register.
- Critical fixes cover two ways a block could create REV, peer identity spoofing, Kademlia over
  mutual TLS, revocation that took a peer's stake, and propose being open to the network.
  (C109–C117)
- CI actions are pinned and a dependency policy is enforced. (#404, #415, #433)

### Performance

- About 203,000 lines of Rust build into a single 43.6 MB native binary with no JVM.
- A read is 58% faster after the reset was removed from the read path. (#369)
- Rebuilding the DAG index is no longer quadratic, and the DAG is not copied per block.

### Known issues

- **#457:** on this release, a brand-new node joins a chain with history only when **every peer** can
  reach its protocol and discovery ports (40400/40404). A bootstrap-only firewall leaves it at `h=0`
  with a healthy peer count; the workaround is to seed it from a synced node's data directory, leaving
  out `node.key.pem` and `node.certificate.pem` (see `docs/src/node/validator-observer-setup.md`). A
  separate latent walk defect — a refused body could strand a key — is fixed on `dev`.
- **#456:** on this release the genesis hash depends on which validator created it, so a joiner must
  receive genesis rather than recompute it. On `dev`, the ceremony identity is the first bond in
  `bonds.txt` and any other key refuses to create a genesis (#465).
- This release needs a **new genesis** and cannot replay older chains.
- Post-quantum signatures and key exchange are planned (#274) and not shipped.

### Deferred RCHIPs

Each row on the hard-fork tracker #51 has a named owner. #43 (genesis-contract upgrade, design in
PR #437) and #40 (storage rent) still need decisions. The economics and staking rows (#4, #7/#8, #30,
#31, #32, #38, #46, #47) are owned by Patrick.

### Contributors

Patrick Mockridge, Aria Fani (AixAria), Jim Whitescarver, Shplarggle and nutzipper, with dependabot.
The node descends from the RChain Cooperative's Scala rnode.
