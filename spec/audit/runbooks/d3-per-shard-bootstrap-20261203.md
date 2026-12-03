# D-3 reproduction — per-shard bootstrap (2026-12-03)

**Issue:** #689 D-3. **Test:** `node/tests/shard_join.rs::a_wiped_child_shard_joins_from_the_bootstraps_child_certificate`.

## Command

```sh
cargo test -p rchain-node --test shard_join -- --ignored --nocapture
```

The test starts a two-shard bootstrap (`/root`, `/root/child`), advances the child past genesis,
then starts a second node with the same shard descriptors, no validator key, and a checkpoint source
pointing at the bootstrap's client port.

## Observed failure

```text
thread 'a_wiped_child_shard_joins_from_the_bootstraps_child_certificate' panicked at
node/tests/common/mod.rs:567:14:
setup node program: "shard '/root' has no local chain and LFS sync is not shard-aware; start the
node with --standalone (genesis master) or give this shard existing state"
```

## Reading

The refusal is at `node/src/runtime/node_runtime.rs:2183`. It fires for every shard of a multi-shard
non-standalone node whose DAG is empty, **before** the checkpoint sync is attempted. It was written
when the fringe exchange was the only sync path and was shard-blind.

The checkpoint path already pins the shard: `Checkpoint.shard_id` is part of the signed statement,
`verify_genesis_rooted_certificate` checks it, and `node_launch.rs` refuses a certificate naming
another shard before it trusts the fringe. A certificate-anchored fringe request is therefore
shard-pinned at the point that matters.

A second blocker is expected behind it: `ShardRoutingBlockApi::checkpoint_certificate` and
`checkpoint_attestation` resolve to `primary_api()` (`node/src/api/shard_routing.rs:426-447,570`),
and the HTTP route has no shard argument. A child lane would fetch the primary's certificate and
refuse it.

## Decision

Close D-3 by fixing both, in this order:

1. Relax the refusal: allow a shard to attempt a certificate-anchored sync when a checkpoint source
   (or a bootstrap seed) exists; keep the refusal when the shard has no source and no local chain.
2. Make the checkpoint source and HTTP routes shard-aware (`?shardId=`), routing to the named member
   and refusing a no-shard request on a multi-shard node.

Do **not** add `shard_id` to `FinalizedFringe`. If the post-fix run still receives an ambiguous
fringe response, record that in this runbook and take the fringe change as a separate #51 category-B
decision.

## Evidence

- Pre-fix test output: the panic above; 42.48 s to the refusal.
- Post-fix: the same command must pass, with the root and child lanes both reaching height 2.
