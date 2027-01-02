# ASI:Chain and F1R3FLY shards — a Rholang-family chain

[ASI:Chain](https://superintelligence.io/products/asi-chain/) is the public Layer 1 of the Artificial
Superintelligence Alliance (SingularityNET, Fetch.ai, CUDOS), built by SingularityNET and F1R3FLY. It
is the first system in this part that is neither another language to translate nor a foreign vat on a
CapTP network: it executes **Rholang** on a node of the same RChain/rnode lineage this repository was
ported from. This page records what ASI:Chain is, its lineage, the schema announced for ASI:Chain and
F1R3FLY shards on the podcast cited below, and what that does and does not mean for rholo.

## What ASI:Chain is

[The product page](https://superintelligence.io/products/asi-chain/) describes ASI:Chain as "the
Layer 1 blockchain built for AI agents" and "the First AI-Native Layer-1", a sharded L1 whose contracts
are written in Rholang (with a MeTTa option listed as coming). The public testnet was announced on
2026-12-08 ("Omega Hive Alpha"); mainnet is "tentatively targeted for the second half of 2027, pending
security audits". The documentation is at [docs.asichain.io](https://docs.asichain.io/); the node is
the Rust node, and the repositories are under `github.com/asi-alliance` (`asi-chain-rust-node`,
`asi-chain-client`, `asi-chain-wallet`, `asi-chain-wallet-sdk`, the indexer, explorer and faucet).

From the [2026-12-08 announcement](https://superintelligence.io/asi-alliance-opens-public-asi-chain-testnet-for-ai-agents-as-singularitynet-launches-omega-hive-alpha/):

- ASI:Chain was "Built as a collaboration between SingularityNET and F1R3FLY for the ASI Alliance";
  F1R3FLY "has formally verified the protocol's key rules".
- The chain is a Layer 1 **blockDAG** with Rholang smart contracts and CBC Casper proof-of-stake;
  "The first Testnet runs Rholang smart contracts".
- "This first Testnet does not yet run MeTTa contracts or connect shards directly to one another."
- "Connecting shards directly to one another is a core part of ASI Chain's design" — it "arrives in an
  upcoming Testnet feature release, Testnet 2".

The ASI [architecture page](https://docs.asichain.io/architecture/) describes the node as one that
"combines CBC Casper consensus, Rholang execution and RSpace++ storage with P2P, gRPC and HTTP
services". The [overview](https://docs.asichain.io/overview/) gives network ID `ASItestnet`, the
native token ASI, and account addresses starting `1111`.

## The lineage

The ASI:Chain node is [`asi-alliance/asi-chain-rust-node`](https://github.com/asi-alliance/asi-chain-rust-node),
a GitHub **fork** of [`F1R3FLY-io/f1r3node-rust`](https://github.com/F1R3FLY-io/f1r3node-rust). Checked
on 2027-01-02:

- the fork's `master` was identical to upstream `master` (0 commits ahead, 0 behind);
- the public testnet tag `v0.4.46-testnet.20261230-e76231e` sits on branch
  `feature/validator-recovery-backports-20261228`, 17 commits ahead and 636 behind upstream `master`,
  touching 284 files — testnet backports of observer, proposer and bridge fixes, cold-store
  compression, cold mark-and-sweep, storage and API fixes;
- the ASI-specific branches are `feat/address-prefix-asi`, `feature/asi-native-token-metadata` and
  `feature/asi-u256-amounts`;
- `asi-chain-scala-node` is the frozen fork of `F1R3FLY-io/f1r3node`, superseded by the Rust node.

So ASI:Chain is built on F1R3FLY at the repository level: the same node, with ASI configuration and
backports. That is the same RChain/rnode line rholo is the Rust rewrite of — rholo is not a fork of
that node but a separate implementation of the same protocol and the same Rholang semantics, with
[the law register](../formal/laws.md) as its oracle.

## The schema: one public L1, and private shards around it

On the *Technical Tuesdays* episode **"ASI:Chain: The Decentralized Infrastructure for AGI and
Superintelligence"** ([youtube.com/watch?v=dt_8NxrABOA](https://www.youtube.com/watch?v=dt_8NxrABOA),
Artificial Superintelligence Alliance channel, streamed 2026-09-22, published 2026-10-06, 51 minutes),
Dr. Ben Goertzel (CEO, ASI Alliance and SingularityNET) and Greg Meredith (CEO, F1R3FLY.io) described
the design:

> **ASI:Chain is the public Layer 1. F1R3FLY builds custom private internal shards for organisations —
> corporations, businesses, government and similar — and the public L1 and those private shards are
> one family, designed to interoperate.**

The episode's own description frames the requirements as "secure interoperability, scalable and
customizable consensus, and privacy-preserving peer-to-peer networks for data indexing and exchange,
compute brokering, and agentic AI". The page cites the podcast for the schema by URL and date; the
auto-generated captions were not machine-readable when this page was written, so the statement above
is a summary of the two speakers' description, not a verbatim quotation.

What is published today supports the parts it can:

- [f1r3fly.io](https://f1r3fly.io/): "The ASI Chain public testnet is live, and it is built on
  F1R3FLY."; "ASI Chain is a Layer 1 blockDAG for AI agents, built by SingularityNET and F1R3FLY for
  the ASI Alliance."; "F1R3FLY is not trying to replace every chain … designed as a powerful execution
  layer that can coexist with other networks"; "Integration partners can help design bridges". No
  shard-to-shard or CapTP protocol is named there or present in the `f1r3node-rust` tree.
- The ASI docs page [Set Up a Private Shard](https://docs.asichain.io/nodes/private-shard/): "Start a
  shard of your own on one machine with one validator and a read-only node, then add a second
  validator." A private shard has its own genesis (`--standalone`, its own `bonds.txt` and
  `wallets.txt`), its own names (`--network-id`, `--shard-name`, `--shard-id`), its own native token
  name and decimals (the example shows `ASI`, 18 decimals), key files named `f1r3fly.key`, and the
  page states: "The shard has its own genesis and is not connected to ASI:Chain Testnet." It gives no
  step that bridges a private shard to the public chain.
- The 2026-12-08 announcement places direct shard-to-shard connection in Testnet 2.

So the schema is the announced design; what is live is the public testnet and standalone private
shards; the protocol that would connect a private shard to the public L1 is announced, not published.

## What that means for rholo

The implication of "ASI:Chain is built on F1R3FLY, and F1R3FLY intends ASI:Chain and its private
shards to interoperate" is that rholo — same Rholang, same protocol lineage — should be able to take
part on both sides of that family. That is true in three separate senses, and they are not equally
close. Each is bounded the way every page in this part is.

### Contracts — available today

ASI:Chain runs Rholang and rholo runs Rholang. A contract that stays inside the shared Rholang core
(`Nil`, parallel composition, send, receive and join, `new`, `match`, the persistence and peek
modifiers, bundles) means the same thing on either node, and [the law register](../formal/laws.md) —
not an ASI contract and not `f1r3node-rust` — is what it means. A contract written for ASI:Chain is a
source of vectors, never of truth (principle 4, [Principles](principles.md#4-preserve-the-calculus-not-the-source-syntax)).

What a contract must stay off to cross unchanged is the chain-bound surface:

- **System contracts.** rholo's `rho:` namespace is the RChain-lineage set — `rho:rchain:revVault`,
  `rho:rchain:pos`, `rho:rchain:deployId`, `rho:rchain:deployerId`, `rho:registry:lookup`,
  `rho:crypto:*`, `rho:io:stdout`, `rho:weak`, and the rest. A contract that names one of these is
  tied to the node that serves it; the ASI node is a different build with its own set.
- **Native token, vault and address.** rholo's native token is REV and the ASI chain's is ASI; ASI
  addresses start `1111` and carry 18 decimals per the private-shard example. Code that parses an
  address prefix, a token name or a vault channel does not port by copy.
- **Extensions.** The first ASI testnet runs Rholang, not MeTTa and not f1r3lang (announcement above).
  A program in one of those is a translation question for its own page: [f1r3lang](f1r3lang.md),
  and MeTTa has no page here.

Nothing on rholo's side has to change for this level: a Rholang contract in the shared core that runs
on ASI:Chain is a rholo program.

### Clients — the same API lineage; a test, not yet a claim

rholo exposes the RChain-lineage gRPC services — `DeployService`, `ProposeService`, `Repl`,
`TransportLayer`, `KademliaRPCService` (`models/proto/`) — and an HTTP `/api/status` that reports
`address`, `networkId`, `shardId`, `peers`, `minPhloPrice` and `latestBlockNumber`
(`node/src/api/dto.rs`); a deploy names its shard (`--shard-id /root`, [operating](../node/operating.md)).
The ASI docs describe a node with gRPC and HTTP services, a wallet CLI and a TypeScript wallet SDK,
and a client that selects a shard (their private-shard example uses gRPC `40401` and the HTTP API
`40403`). Both sides descend from the same rnode API, so an ASI-lineage client pointed at a rholo
node would speak the same service family — with the shard id and network id matched, and with the
differences above accepted (REV not ASI, rholo's address format) — but **no committed artefact yet
shows an ASI wallet, CLI or SDK run against a rholo node**. That run is the test that would settle
it; principle 11 ([Principles](principles.md#11-an-interop-claim-is-evidence-and-evidence-is-committed))
asks for the committed record, not the expectation.

### Nodes and consensus — not yet, and not claimed

A rholo node joining an ASI:Chain shard — or standing in for an F1R3FLY node in a private shard of
that schema — needs wire compatibility with `f1r3node-rust` (the P2P handshake, the block protocol,
state sync and finality) and, for the public-L1 link, the shard-interop protocol that is announced
for Testnet 2 and not published. rholo implements the same laws from the register — finality and the
DAG (14–19), sync (66, 68–71), the join and the chain's identity (80–85) — in its own port. Shared
laws are a reason to expect a test to pass; they are not evidence that it does.

The pieces are already on rholo's side of the table: standalone genesis (`rnode run -s`), shard
identity (`casper.shard-name`, `casper.parent-shard-id`, the node's `shard-id`, hocon `network-id`),
the [shard lifecycle](../contributor/shard-lifecycle.md), and cross-shard two-phase commit (Laws
26–29, 98–100; [native 2PC](../contributor/native-2pc.md)). The path to a claim is the one principle
11 sets: implement against the published protocol and the register — an implementation is a vector,
never a law — and commit a live or conformance interop record under `spec/audit/evidence/`. Until
then the accurate sentence is **same lineage, no recorded interop**: [lineage is not
evidence](principles.md#anti-patterns).

## Non-claims

- The schema is what its two speakers described on the podcast cited above; the captions were not
  readable when this page was written, so the statement is a summary attributed to the URL and date,
  not a verbatim quotation, and it is an announced design rather than a specification.
- No shard-interop protocol is published; nothing here implements or claims to implement one.
- No rholo node has joined, or is claimed able to join, an ASI:Chain shard or an F1R3FLY private
  shard; no ASI wallet, CLI or SDK is claimed to run against a rholo node.
- Nothing here is a claim about the ASI token, its supply or its economics, about MeTTa or f1r3lang
  on ASI:Chain (the first testnet runs neither), or about the ASI testnet's consensus beyond what
  its docs and the announcement say.
- Repository metadata, tags and documentation are as checked on 2027-01-02 and can change.

## Sources (accessed 2027-01-02)

- [Technical Tuesdays — "ASI:Chain: The Decentralized Infrastructure for AGI and Superintelligence"](https://www.youtube.com/watch?v=dt_8NxrABOA),
  Artificial Superintelligence Alliance, streamed 2026-09-22, published 2026-10-06; speakers Dr. Ben
  Goertzel (ASI Alliance, SingularityNET) and Greg Meredith (F1R3FLY.io) — the podcast cited for the
  schema.
- [ASI:Chain product page](https://superintelligence.io/products/asi-chain/),
  [2026-12-08 public testnet announcement](https://superintelligence.io/asi-alliance-opens-public-asi-chain-testnet-for-ai-agents-as-singularitynet-launches-omega-hive-alpha/).
- [docs.asichain.io](https://docs.asichain.io/) — [overview](https://docs.asichain.io/overview/),
  [architecture](https://docs.asichain.io/architecture/), [shard and node roles](https://docs.asichain.io/nodes/roles/),
  [set up a private shard](https://docs.asichain.io/nodes/private-shard/).
- [f1r3fly.io](https://f1r3fly.io/).
- GitHub: [`asi-alliance/asi-chain-rust-node`](https://github.com/asi-alliance/asi-chain-rust-node)
  (fork parent, `master` comparison, testnet tag and branches), `asi-alliance/asi-chain-scala-node`,
  [`F1R3FLY-io/f1r3node-rust`](https://github.com/F1R3FLY-io/f1r3node-rust).
