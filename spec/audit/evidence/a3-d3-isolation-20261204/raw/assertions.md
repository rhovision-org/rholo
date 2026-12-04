# D3 shard-isolation assertions

The test is `node/tests/shard_lifecycle.rs::two_partitions_finalise_independently_with_disjoint_membership`.
Each numbered assertion below corresponds to an `assert`/`wait_for_*` in that test.

1. **Create.** Two shard genesis ceremonies: A creates and validates `/root` (bond A 100); B creates
   and validates `/root/child` (bond B 100). The child's parent id `/root` is naming, not authority.
   The two genesis identities are distinct.
2. **Membership.** `GET /api/v1/shards` on A reports exactly one row, `/root`, primary, with A's
   genesis hash. B reports exactly one row, `/root/child`, primary, with the child ceremony's hash.
3. **Independent finality.** Each lane reaches a non-genesis block and serves a checkpoint
   certificate naming its own `shardId` with `anchorHeight >= 1`; the two `anchorPostState` values
   differ.
4. **Wrong-shard ingress.** A child-shard deploy submitted to A is refused; a root-shard deploy
   submitted to B is refused; a deploy naming `/root/other` is refused by both. Each refusal is the
   router's named "not a member" error, not a timeout.
5. **Restart and replay.** A and B are stopped. B alone restarts from its own store on fresh ports,
   reports the same child genesis, and reaches a height beyond its pre-shutdown height. A alone then
   restarts from its own store, reports the same root genesis, and reaches a height beyond its
   pre-shutdown height. Both restarts have a stored checkpoint before shutdown; the test waits for
   `checkpointAge` to be non-null on each lane.
6. **Pool isolation.** The stopped nodes' node-local deploy pools are cleared before the alone
   restarts: a future-dated autopropose dummy that was pooled but not included can withhold the first
   restarted block ("1 not valid yet"). That is a proposer liveness residual, not a shard fact; the
   test does not claim to fix it.

## Non-claims

- One local loopback run, one host, debug build. It is not a multi-validator, multi-host or
  production-timing measurement.
- The two partitions come from **two ceremonies**; this run does not demonstrate a single ceremony
  carrying two validator sets (issue #456 requires the ceremony key to be the sorted-first bond on
  the lane it creates, and an absent bonded validator in the other lane's round stalled the
  own-record reconciler in the attempted hand-off).
- This run does not demonstrate joining a lane from a peer certificate; that is D-3's
  `shard_join.rs` and `spec/audit/evidence/d3-per-shard-bootstrap-20261203/`.
- The restart clears the node-local deploy pool to isolate the replay assertion from the proposer's
  future-dummy stall. The pool is not consensus state; no deploy effect is discarded by the test.
- No claim about dynamic shard creation, protocol-level retirement, shard migration, or scale.
