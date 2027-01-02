# Issue #788 restart qualification — 2027-01-02

Disposable, exact-revision qualification of the #788 state: a lone validator restarted with a
durable own-latest record naming a block its own DAG does not hold. The issue's done criterion asks
that "a lone validator in that state produces a block again within a stated time, or the limit is
documented"; the CI test that first exposed the state (`node/tests/shard_lifecycle.rs`,
`two_partitions_finalise_independently_with_disjoint_membership`) waits **120 s**.

**Result: PASS.** The restarted lone validator retired the unreachable record after **60.03 s** and
proposed a new block **61.10 s** after reaching `Running` (**62.0 s** from the launch command) — inside
the 120 s bound. It then continued producing blocks.

## Pinned revision

`rnode 0.1.0 (d8414dce787c47c70e47580fecd5c428a72dbdf7)` — the PR #828 head, now merged into `dev`
as `3b6178d3d4`. The node-launch, own-record and proposer paths are unchanged from `dev`
`c80f98252b` (`casper/src/engine/node_launch.rs`, `node/src/instances/proposer_instance.rs`,
`node/tests/shard_lifecycle.rs` have no commits between the two).

## Setup

Disposable data directory `/tmp/rholo-788-qual/data-signed` (removed after the run) with:

- a validator key from the test fixture (`validator.hex`, private
  `a68a6e6cca30f81bd24a719f3145d20e8424bd7b396309b0708a16c7d8000b76`, public
  `04f700a417754b775d95421973bdbdadb2d23c8a5af46f1829b1431f5c136e549e8a0d61aa0c793f1a614f8e437711c7758473c6ceb0859ac7e9e07911ca66b5c4`);
- `genesis/bonds.txt` = that public key with stake 100; `genesis/wallets.txt` = its REV address
  `11112VYAt8rUGNRRZX3eJdgagaAhtWTK8Js7F7X5iqddMVqyDTtYau` with 1×10¹² (so the dev-mode dummy
  deploys pay phlo);
- flags: `run -s --dev-mode --autopropose --deployer-private-key <validator key> --host 127.0.0.1
  --api-host 127.0.0.1 --no-upnp --api-port-http 41003 --api-port-admin-http 41005
  --api-port-grpc-external 41001 --api-port-grpc-internal 41002 --protocol-port 41000
  --discovery-port 41004`.

The own-latest record is the key `own-latest` in the `reset-marker` database of the `dagstorage`
LMDB environment under the data directory, in the node's own format `height:seq:hash`
(`casper/src/dag.rs::read_own_latest` / `write_own_latest`). The committed helper
`node/examples/own-latest-fixture.rs` reads and writes it for this drill.

## Procedure and observations

**Run A — original chain up to height 14.** Fresh data directory; the node produced blocks #1–#14
(`runA.node.log`; first log line 18:06:02.187Z, `Running` 18:06:08.611Z, block #14 18:06:34.469Z).
Stopped with SIGTERM. Its own-latest record read back `14:14:0c640954f9b9a96ef6ef5977303612acb90713645f27876665ca036d5a3e0812`.

**Run B — a fork copy produces a genuinely signed block the original does not have.** The stopped
data directory was copied to `data-fork`; the copy was started, produced *its* block #15 (seq 15,
hash `1fc46a5dbec46c39e3fe8dd08a64d6b2a71afbc72fe2f74bfdee4f27cd816226`, `runB.node.log`), and was
stopped. Its own-latest record is `15:15:1fc46a5dbec46c39e3fe8dd08a64d6b2a71afbc72fe2f74bfdee4f27cd816226`
(`fork_record.txt`). That block was signed by the validator's own key and exists only on the fork.

**Run C — restart over the missing signed block.** The record was written into the *original*
`data-signed` directory (which holds blocks only through #14, no block `1fc46a…`), so the original
now has a durable own record naming a block signed by its own validator that its DAG does not
contain — the state issue #788 describes. The node was restarted alone with the same flags
(`runC.node.log`):

| event | timestamp (UTC) | delta |
|---|---|---|
| node first log line (launch) | 18:07:22.625 | — |
| `Making a transition to Running state` | 18:07:22.683 | +0.058 s |
| first `propose waiting: the durable own record is ahead of the round snapshot (signed sequence 15 at height 15, snapshot Some(14))` | 18:07:22.709 | +0.084 s |
| `own record retired: sequence 15 (height 15, block 1fc46a… ) was asked of every answering peer for 30 attempts and none serves it` | 18:08:22.717 | **+60.034 s** |
| `proposed and added block #15 (seq 15)` (new hash `c179dd1055331b7bff3fad94e05af780a1569d466686141d99c7ab430ff47749`) | 18:08:23.784 | **+61.101 s** |

Elapsed from the launch command (wall clock): **62.0 s**. The node went on to propose
#16, #17, … (#21 reported by `GET /api/v1/shards` before shutdown). The retired fork block is not in
the original store: `GET /api/block/1fc46a5dbec46c39e3fe8dd08a64d6b2a71afbc72fe2f74bfdee4f27cd816226`
answered `400` / `"Failure to find block with hash: 1fc46a…"` (`absent_block_probe.txt`).

The proposer logged `propose waiting` every 2 s while the reconciler asked the (absent) peers 30
times at 2 s; the retirement woke it at the next 2 s retry and it proposed its own block at seq 15,
as the reconciler's retirement rule intends (the fork block was unreachable, the record protected
nothing).

## Non-claims

- One run, one host, a lone validator with no peers. Not a multi-validator or public network.
- The restarted node reached `Running` in 0.058 s, so the reconciler's 300 s `Running` wait path
  (HAZOP F-U28-07) was not exercised. A node that stays non-`Running` for minutes can still exceed
  a 120 s wall-clock budget; that bound is unchanged and remains a recorded hazard.
- The orphan record was injected through the committed drill helper after a fork run genuinely
  signed the block; it was not produced by crashing a node between the body write and the record
  write (the write-ordering guard of #800 makes that window structurally closed).
- The old CI failure on `7127bb54` is not reproduced; this qualifies the recovery behaviour of the
  current revision in the state that issue describes.

## Files

- `runA.node.log`, `runB.node.log`, `runC.node.log` — node log lines (jemalloc exit statistics
  omitted) for the three runs.
- `fork_record.txt` — the own-latest record of the fork run (the signed block hash).
- `absent_block_probe.txt` — the API probe after restart showing the fork block is absent.
- Helper: `node/examples/own-latest-fixture.rs` (`own-latest-fixture <data-dir> read`,
  `own-latest-fixture <data-dir> write <height> <seq> <hash>`).
