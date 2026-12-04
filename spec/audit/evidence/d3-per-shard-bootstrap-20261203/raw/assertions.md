# What the run asserted

The test is `node/tests/shard_join.rs::a_wiped_child_shard_joins_from_the_bootstraps_child_certificate`.

Topology: A is the genesis master and the sole bonded validator on `/root` and `/root/child`
(100 of 100 per lane) with `autopropose = true` and a dev dummy deployer key, so each lane produces
and finalises and its checkpoint collector signs a 100-of-100 certificate. B is a wiped, unbonded
joiner with the same shard descriptors and a checkpoint source pointing at A.

Assertions, in order:

1. Both lanes' shard-aware route `GET /api/v1/checkpoint?shardId=…` serves a certificate whose
   `checkpoint.anchorHeight >= 1` (a real finalized fringe, not genesis).
2. B's `/root` lane reaches height >= 1 after the restore.
3. B's `/root/child` lane reaches **at least the child certificate's captured anchor height** —
   the assertion the reproduction exists for. A genesis-only restore can never move a lane past
   genesis, so this is the certificate-anchored cold join.
4. B reports the same per-shard `genesisHash` as A for both lanes (`/api/v1/shards`), i.e. the
   restored chain identities are the bootstrap's.

The test fails if any certificate is absent within its deadline, if the child lane falls short of
the anchor, or if either genesis identity differs.
