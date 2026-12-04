# D3 shard-isolation witness (2026-12-04)

**Issue:** [#719](https://github.com/rhovision-org/rholo/issues/719) (A3, parent #688).
**Test:** `node/tests/shard_lifecycle.rs::two_partitions_finalise_independently_with_disjoint_membership`.

## Topology

Two shard genesis ceremonies, each with its own master and validator:

| Lane | Ceremony bonds | Node |
| --- | --- | --- |
| `/root` | A 100 | A, `/root`-only |
| `/root/child` | B 100 | B, `/root/child`-only |

The child's parent id is `/root`, but the parent is naming, not authority: the two ceremonies are
independent partitions. Both nodes run with `autopropose`; each produces and finalises alone. Each
lane is then stopped and restarted alone on fresh ports from its own store.

## Why two ceremonies

A single ceremony with two validator sets was attempted first: A (the ceremony key) created both
genesis blocks and kept `/root`; B recovered the child lane from A's stopped store. Two obstacles
made that topology unsuitable for this witness:

1. **Issue #456** requires the genesis ceremony's key to be the sorted-first bond on every lane it
   creates. A therefore had to be a child bond as well, even though B was the only child validator
   that would run.
2. **The absent bond stalled the round.** With A's 1-stake child bond (and, separately, with a
   zero-stake bond that the round still listed), B's child round included an absent validator; the
   own-record reconciler retired a sequence and the lane stopped advancing. Removing A from the
   child entirely is the two-ceremony topology.

The two ceremonies still demonstrate D3's isolation claim — two authoritative partitions, explicit
membership, wrong-shard refusal, independent finality and replay — without pretending one ceremony
can carry two validator sets. The certificate-anchored join from a peer remains D-3's
`shard_join.rs`.

## What the test asserts

`raw/assertions.md` in the evidence record lists the six assertions. In short: distinct genesis
identities; each node reports exactly one membership with its own genesis hash; each lane finalises a
non-genesis block and serves a certificate naming its own shard with a distinct `anchorPostState`;
child→A, root→B and `/root/other`→both are refused at the member boundary; and each lane restarts
alone and exceeds its pre-shutdown height.

## Findings while building the witness

1. **A non-genesis DAG needs a stored certificate on restart.** The checkpoint route can serve a
   current statement before the certificate is persisted. The test waits for `/api/status`
   `checkpointAge` to be non-null on each lane before stopping it. Without that wait, the restart
   refuses with "DAG holds N blocks but no checkpoint certificate is stored".
2. **Ports are not reusable immediately.** A just-closed protocol listener can fail the next bind
   with `Address already in use`. Each alone-restart uses fresh ports.
3. **A future-dated autopropose dummy can withhold the first restarted block.** The proposer reports
   "nothing to include ... 1 not valid yet" and does not fall back to an empty block, so a persisted
   dummy can stall a restarted single-validator lane. The test clears the node-local deploy pool
   (`deploypoolstorage`) before the alone restarts; the pool is not consensus state and no deploy
   effect is discarded. **This is a proposer liveness residual, not an A3 fix** and is recorded in
   the evidence non-claims.
4. **One ceremony cannot carry two validator sets here.** The attempted hand-off also showed that
   the genesis hash is published before the DAG insert (`set_chain_domain` precedes
   `put_block`/`insert_genesis`), so a store copy taken immediately after the hash appears can be
   empty; and opening a stopped store in place from a second in-process node produced
   `MDB_BAD_RSLOT`. The delivered topology avoids the hand-off entirely.

## Evidence

`spec/audit/evidence/a3-d3-isolation-20261204/`: `raw/assertions.md`, `raw/result.txt`,
`raw/command.txt`, `raw/run.log`; source `01bad3f8ae435bd0d714ce0521940d5ca8fdd443`, binary
`7bc77343c6069604d495f00e51d912bec68592d577951d4b382eab1a4e4e67c2`, verdict PASS. The record was
packed with `tools/evidence-pack.py` and verified with `--require-pins`; `execution_proven` is false.

## Non-claims

- One local loopback run, one host, debug build; not a multi-validator or production-timing result.
- Two ceremonies, not one; the child's parent id is naming, not authority.
- No demonstration of joining a lane from a peer certificate (D-3's `shard_join.rs`).
- The lifecycle policy's join and retire procedures are documented, not exercised by this test.
- No dynamic shard creation, protocol-level retirement, shard migration, cross-host isolation, or
  measured scale.
- The restart's pool clearing isolates a known proposer liveness residual; it does not fix it.
