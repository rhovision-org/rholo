# D3 shard-isolation witness (2026-12-04)

**Issue:** [#719](https://github.com/rhovision-org/rholo/issues/719) (A3, parent #688).
**Test:** `node/tests/shard_lifecycle.rs::two_partitions_finalise_independently_with_disjoint_membership`.

## Topology

One genesis ceremony, then a hand-off:

| Lane | Ceremony bonds | Who runs it |
| --- | --- | --- |
| `/root` | A 100 | A, `/root`-only, after the ceremony |
| `/root/child` | A 1, B 100 | B, `/root/child`-only, from A's stopped child store |

A is the genesis master. It creates both genesis blocks with `autopropose` off, so the child store
stays genesis-only. B's child store is copied from A's stopped directory (a stopped store, not a live
snapshot); B pins the child genesis hash and runs with no bootstrap or checkpoint source. A retires
the child membership and restarts `/root`-only. Each lane then produces and finalises alone.

## Why the bonds are asymmetric

Issue #456 requires the genesis ceremony's key to be the **sorted-first bond** on every lane it
creates. A is the ceremony key, so A must be the first sorted bond on the child as well; A therefore
holds a 1-stake child bond while B holds 100. B's 100 of 101 is a strict supermajority, so B
finalises the child alone. A's 1-stake child arm never proposes because the ceremony master runs
without `autopropose`. A key whose public key sorted after A's was not usable for B here; the third
test key was chosen for a public key greater than A's.

## What the test asserts

`raw/assertions.md` in the evidence record lists the seven assertions. In short: distinct genesis
identities; retired child directory retained; each node reports exactly one membership with its own
genesis hash; each lane finalises a non-genesis block and serves a certificate naming its own shard
with a distinct `anchorPostState`; child→A, root→B and `/root/other`→both are refused at the member
boundary; and each lane restarts alone and exceeds its pre-shutdown height.

## Findings while building the witness

1. **A genesis hash is published before the DAG insert.** `set_chain_domain` runs before
   `put_block`/`insert_genesis` (`casper/src/engine/node_launch.rs:329-349`). Waiting only for
   `genesisHash` and then shutting the master down could copy a store with no genesis DAG entry. The
   test now waits for each lane's `latestBlockNumber` to report the stored genesis (height 1) before
   shutdown.
2. **A non-genesis DAG needs a stored certificate on restart.** The checkpoint route can serve a
   current statement before the certificate is persisted. The test waits for `/api/status`
   `checkpointAge` to be non-null on each lane before stopping it. Without that wait, the restart
   refuses with "DAG holds N blocks but no checkpoint certificate is stored".
3. **An in-place second handle in the same process is not a restart.** Opening the stopped child
   store in place from another in-process node produced `MDB_BAD_RSLOT`; the test copies the stopped
   store to a separate data directory instead.
4. **Ports are not reusable immediately.** A just-closed protocol listener can fail the next bind
   with `Address already in use`. The ceremony, the pair, and each alone-restart use fresh ports.
5. **A future-dated autopropose dummy can withhold the first restarted block.** The proposer reports
   "nothing to include ... 1 not valid yet" and does not fall back to an empty block, so a persisted
   dummy can stall a restarted single-validator lane. The test clears the node-local deploy pool
   (`deploypoolstorage`) before the alone restarts; the pool is not consensus state and no deploy
   effect is discarded. **This is a proposer liveness residual, not an A3 fix** and is recorded in
   the evidence non-claims.

## Evidence

`spec/audit/evidence/a3-d3-isolation-20261204/`: `raw/assertions.md`, `raw/result.txt`,
`raw/command.txt`, `raw/run.log`; source `8baee55fd090bdb8c3e39a0a5dc640e8c70b3b8c`, binary
`6b302874e53ecfe4384d70078159af8513ec7e4e2766232c7a640650a03da82f`, verdict PASS. The record was
packed with `tools/evidence-pack.py` and verified with `--require-pins`; `execution_proven` is false.

The certificate-anchored cold join from a peer is D-3's `shard_join.rs` and its record
(`spec/audit/evidence/d3-per-shard-bootstrap-20261203/`), not this run.

## Non-claims

- One local loopback run, one host, debug build; not a multi-validator or production-timing result.
- The child lane is seeded from a stopped store; there is no live LMDB snapshot API.
- No dynamic shard creation, protocol-level retirement, shard migration, cross-host isolation, or
  measured scale.
- The restart's pool clearing isolates a known proposer liveness residual; it does not fix it.
