# D3 shard-isolation assertions

The test is `node/tests/shard_lifecycle.rs::two_partitions_finalise_independently_with_disjoint_membership`.
Each numbered assertion below corresponds to an `assert`/`wait_for_*` in that test.

1. **Create.** One genesis ceremony (A, the sorted-first bond on both lanes) creates `/root` and
   `/root/child`. A's `/root` genesis and the child genesis are distinct identities; A's `/root`
   bond is A 100, the child's bonds are A 1 and B 100.
2. **Retire and join.** A is restarted with `/root` only; its child directory remains on disk. B's
   child lane is seeded from A's stopped store, pins the child genesis hash, and runs as the only
   member of `/root/child`.
3. **Membership.** `GET /api/v1/shards` on A reports exactly one row, `/root`, primary, with A's
   genesis hash. B reports exactly one row, `/root/child`, primary, with the ceremony's child hash.
4. **Independent finality.** Each lane reaches a non-genesis block and serves a checkpoint
   certificate naming its own `shardId` with `anchorHeight >= 1`; the two `anchorPostState` values
   differ.
5. **Wrong-shard ingress.** A child-shard deploy submitted to A is refused; a root-shard deploy
   submitted to B is refused; a deploy naming `/root/other` is refused by both. Each refusal is the
   router's named "not a member" error, not a timeout.
6. **Restart and replay.** A and B are stopped. B alone restarts from its own store on fresh ports,
   reports the same child genesis, and reaches a height beyond its pre-shutdown height. A alone then
   restarts from its own store, reports the same root genesis, and reaches a height beyond its
   pre-shutdown height. Both restarts have a stored checkpoint before shutdown; the test waits for
   `checkpointAge` to be non-null on each lane.
7. **Pool isolation.** The stopped nodes' node-local deploy pools are cleared before the alone
   restarts: a future-dated autopropose dummy that was pooled but not included can withhold the first
   restarted block ("1 not valid yet"). That is a proposer liveness residual, not a shard fact; the
   test does not claim to fix it.

## Non-claims

- One local loopback run, one host, debug build. It is not a multi-validator, multi-host or
  production-timing measurement.
- The child lane is seeded from a **stopped** store; there is no live LMDB snapshot API. The
  certificate-anchored cold join from a peer is D-3's `shard_join.rs`, not this run.
- The restart clears the node-local deploy pool to isolate the replay assertion from the proposer's
  future-dummy stall. The pool is not consensus state; no deploy effect is discarded by the test.
- No claim about dynamic shard creation, protocol-level retirement, shard migration, or scale.
