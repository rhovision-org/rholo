# Shard lifecycle and isolation

**Status.** A3 in [#688](https://github.com/rhovision-org/rholo/issues/688), tracked in
[#719](https://github.com/rhovision-org/rholo/issues/719). This is post-Mainnet, optional work: it
adds no release arm and no Mainnet gate. The irreversible part — per-shard bootstrap — is already
D-3; this page records the lifecycle and partition policy and the D3 isolation witness.

The machinery is real and static: one runtime, DAG, RSpace, data directory and sync lane per shard
([operating the node](../node/operating.md#shard-memberships)). What follows is how a shard is
created, joined, recovered and retired, and what isolation does and does not mean.

## The six decisions

1. **Create is a genesis ceremony.** A shard exists because a genesis master configured a
   `ShardSpec` with its own `GenesisBlockData` (bonds, wallets, PoS parameters) and created that
   shard's genesis block. One ceremony may create several shards **on one node**, but each shard's
   validator set is its own; a second master's ceremony is a separate partition. There is no
   on-chain shard registry and no post-genesis create operation.
   A shard created after genesis is a separately genessed partition, not a live extension of an
   existing shard. The `parent-shard-id` is naming; it does not confer authority or automatic
   cross-shard coordination.
2. **Join is the same descriptors, a pinned genesis, and a source or local state.** A joining node
   needs the shard's exact genesis data, the `genesisHash` it expects, and either a bootstrap or
   checkpoint source or a local chain. A cold joiner restores from that shard's checkpoint
   certificate (D-3). Membership is not bonding: a node can be a member and not bonded, and the
   proposer skips a lane where its key is not in the active set
   (`casper/src/blocks/proposer/proposer.rs`).
3. **Recover is restart on the same store, or a stopped copy / certificate.** There is no live LMDB
   snapshot API. Stop the node before copying or moving a shard directory; the `shard-id` marker
   refuses a directory that belongs to another shard. A non-genesis DAG also needs a stored
   checkpoint certificate (or a source) to attribute its accepted state on the next boot.
4. **Retire is removing the membership and restarting.** The other lanes keep running; the retired
   lane's data stays on disk. There is no protocol-level shard dissolution and no history deletion.
   Retirement must not strand a prepared or phase-two 2PC obligation: the gateway refuses to start
   when `stranded_legs` is non-empty. Removing the last validator halts that shard; that is an
   operational consequence, not a new refusal the node can prove.
5. **Partition policy.** Each shard has its own DAG, finality, state, RSpace, admission and data
   directory. There is no global merge and no relay to a shard the node does not validate.
   Cross-shard work is explicit — `casper::shard_invoke` for a caller-signed remote deploy, `rho:txn`
   for the same-node escrow gateway. Accounting keys on `(genesis identity, token_id)`. The deploy's
   unforgeable-name RNG is not shard-scoped (Law 26c retired; the seed sites are
   `casper/src/tools.rs`); `BlockRandomSeed` carries the shard for its own block seed, which is a
   different fact.
6. **The bootstrap format stays as D-3 left it.** `FinalizedFringe` is shard-blind; the checkpoint
   certificate is the shard pin. A `shard_id` field on the fringe is a #51 category-B change and is
   not proposed unless a reproduction proves the certificate pin ambiguous.

## Operating it

- **Create:** define every shard in the genesis ceremony (`casper.shards`). The first entry is the
  primary; each entry carries its own bonds, wallets and PoS parameters. A single-shard first
  Mainnet is unaffected.
- **Join:** configure the same descriptors, pin each `expected-genesis-hash`, and give the node a
  bootstrap or `checkpoint-source` (or an existing lane). A multi-shard joiner must pin each lane;
  one global hash would make a child lane verify in the primary's domain.
- **Recover:** stop the node; keep the lane's `shard/<segments>/` directory; restart. To restore the
  lane elsewhere, copy the **stopped** directory or join from a peer's shard certificate. Do not copy
  a live store.
- **Retire:** remove the entry from `casper.shards`, restart, and keep the directory. A gateway with
  an unconfirmed obligation on the retired lane refuses to start; resolve the transaction first.
- **Monitor:** `GET /api/v1/shards` lists the memberships, primary first, each with its own
  `genesisHash` and height; `/health` carries every member's phase. A node whose memberships have
  different heights is not a node-level readiness claim.

## Evidence

The D3 witness is `node/tests/shard_lifecycle.rs`: two shard genesis ceremonies — A creates and
validates `/root`, B creates and validates `/root/child` — with each lane restarted alone. It asserts
disjoint membership, distinct genesis identities, independent finality, wrong-shard ingress refusal
and replay from stored certificates. The child's parent id is naming, not authority; one ceremony
cannot carry two validator sets here because issue #456 requires the ceremony key to be the
sorted-first bond on the lane it creates, and an absent bonded validator in the other lane's round
stalled the own-record reconciler. The run is
`spec/audit/evidence/a3-d3-isolation-20261204/`; the decision record is
`spec/audit/runbooks/a3-d3-isolation-20261204.md`. The peer-certificate cold join remains D-3's
`node/tests/shard_join.rs` and `spec/audit/evidence/d3-per-shard-bootstrap-20261203/`.

## Fork classification

| Change | Class | Why |
| --- | --- | --- |
| Tests, runbooks, docs, evidence | None | No runtime behaviour |
| Membership add/remove in config | None | Node-local; other nodes unaffected |
| Retirement refusal (`stranded_legs`, markers) | None | Node-local startup guard |
| `shard_id` on `FinalizedFringe` | #51 category B (not proposed) | Sync request extension |
| Dynamic shard creation / on-chain registry | #51 category A (not planned) | Genesis state and network identity |
| Shard-scoped deploy-name derivation | #51 category A (not planned) | Every name derivation; Law 26c retired |
| Deleting finalized shard history on retire | Not planned | Data loss, not a consensus change |

## Identity is not placement

A shard is where a namespace or name is currently served, not what the name *is*. The rules that
separate identity from placement — namespace plus opaque local identity, one authoritative home,
advisory routing hints, execution-occurrence fresh names, append-only registry revisions, and ERTP
token identity independent of shard or display name — are recorded in
[decision record: namespace identity before shard placement](decision-record-namespace-identity.md)
and validated outside consensus by `spec/namespaces/` and `shared/src/namespace.rs`. Live namespace
moves and dynamic shard creation/retirement remain out of scope until a handover rule exists.

For a group deciding between its own network and a shard, see
[Building a trust network](../qucalc/trust-network.md#who-runs-which-network).

## What this does not claim

- No dynamic post-genesis shard creation, registration, migration or rebalancing.
- No protocol-level shard dissolution or history deletion.
- No relay to a non-member shard and no global merge.
- No production multi-shard scale or performance claim. Sharding multiplies across shards; it does
  not make one shard faster, and the measured-limits work is separate.
- The D3 witness is one local run; it is not a multi-validator, multi-host or adversarial result.
