# Standalone durability and succession (A10)

**Status: restart durability is regression-tested; observer succession is not yet implemented.** This
is the first slice of A10 in [#712](https://github.com/rhovision-org/rholo/issues/712). It does not
add a backup command, an embedded node API, or an automatic promotion path.

## What is proven

`node/tests/standalone_succession.rs` starts a standalone node with its own genesis, lets it produce
and finalise blocks, stops it gracefully, and starts a new process on the same data directory. The
second boot:

- keeps the first boot's genesis hash (it takes the populated-DAG path rather than creating a second
  genesis);
- does not lose chain height or the finalised anchor; and
- recovers its deploy domain from stored block 0, so `/api/v1/shards` reports the genesis and a deploy
  signature can be verified in the node's own domain.

The domain recovery is a node-local fix in `casper/src/engine/node_launch.rs`: a first boot records
the domain when it creates block 0, a pinned joiner records the operator's pin, and a restart with
neither now fills the runtime cell from the store.

## What is not yet proven

- **Observer replication and promotion.** An unbonded observer that syncs the chain and is later
  started as the standalone is the next slice. There is **no restore-to-device path**: on device loss
  the observer becomes the standalone.
- **Abrupt kill.** The test uses the graceful stop so the store is not held by a detached writer.
  A `SIGKILL` arm and its evidence follow.
- **A versioned backup manifest.** `rholo-standalone-backup-v1` and a recovery-point objective are
  later work; no backup file format is claimed here.

## Operator guidance

- Keep the whole data directory, the genesis descriptors (`bonds.txt`, `wallets.txt`) and the
  validator key under separate custody. Without the key a successor can serve and execute locally but
  cannot extend the chain.
- **Stop the node before copying its store.** There is no online LMDB snapshot API; a copy of a live
  store is not a checkpoint.
- An observer is not a validator or a bond. Succession does not make it one.

## Evidence

The current test is the regression; the D8 evidence record lands under
`spec/audit/evidence/a10-standalone-succession-YYYYMMDD/` when the observer and promotion arms run.
Until then this page claims only restart durability and domain recovery.
