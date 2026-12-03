# D-3 reproduction — per-shard bootstrap (2026-12-03)

**Issue:** #689 D-3. **Test:** `node/tests/shard_join.rs::a_wiped_child_shard_joins_from_the_bootstraps_child_certificate`.

## Command

```sh
cargo test -p rchain-node --test shard_join -- --nocapture
```

The test starts a two-node network. **A** is the genesis master and the *sole* bonded validator on
both shards (100 of 100), with `autopropose` on and a dev dummy deployer key: that is the
configuration in which a lone validator produces and finalises (Law 14a's strict supermajority is
100 of 100; the collector counts the node's own attestation), so each lane's certificate exists
deterministically. **B** has the same shard descriptors, no validator key, and a checkpoint source
pointing at A's client port. An earlier three-node shape with two 100-stake validators made the
certificate a liveness race (neither lane reliably collected both attestations on a moving tip);
the bond set is now part of the test, not a hope.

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

## Post-fix status (2026-12-03)

Landed:

- the refusal is relaxed when a checkpoint source or bootstrap seed exists;
- the checkpoint source appends `?shardId=` to the head and anchor routes;
- `ShardRoutingBlockApi` routes `checkpoint_certificate_for`, `checkpoint_certificate_at_anchor_for`
  and `checkpoint_attestation_for` to the named member, and refuses a shardless request on a
  multi-shard node;
- the collector asks each peer for this lane's shard attestation.

Covered by unit tests: the router's named-member routing and shardless refusal, and the source's
head/anchor URLs.

**The live test is enabled and green.** The earlier "a single validator never attests its own block"
reading was true only of the propose-on-deploy configuration; with `autopropose` the tap proposes on
every validated block, each new block carries the `seen` set that finalises the previous fringe, and
the collector signs a 100/100 certificate per lane. The live run found four defects beyond the
original guard and routing fixes:

1. **A non-owning shard answered a state-sync request with an empty page.** `StoreItemsMessageRequest`
   is hash-keyed and fanned out to every member; an exporter asked for a root it does not hold
   returns a 0-item page, which the requester validates as the end of the walk and marks done — so
   the owning shard's real page lost the race and nothing was imported. The server now declines a
   request for a root whose node it does not hold (`RSpaceExporter::is_known_root` reads the history
   store), and the requester ignores an empty page whose root it does not hold locally (Law 101e/f).
2. **An empty `last_path` was added as a walk key**, so the walk re-requested the empty path for
   ever and never completed (Law 101g). Only non-empty continuations are added.
3. **The certificate's validation window and join-input roots committed the empty state** (the
   genesis pre-state), which has no trie to hydrate. Once a non-owning shard stopped answering that
   root with an empty page, the join stalled on a page nobody could serve. The empty state is now
   filtered at the commitment's source (`EMPTY_STATE_HASH` in `models`; Law 117's note and witness).
4. The joiner records its deploy domain from the verified genesis when no operator pin was
   configured (D-1) — without it the first validated block failed closed.

## Evidence

- Live run (two nodes, both lanes, cold B): `cargo test -p rchain-node --test shard_join --
  --nocapture`; the committed record is
  `spec/audit/evidence/d3-per-shard-bootstrap-20261203/` (run output, the served child certificate,
  and the restored heights).
- Pre-fix test output: the panic above; 42.48 s to the refusal.
- Unit tests: `checkpoint_surfaces_route_to_the_named_shard`,
  `a_multi_shard_router_refuses_a_checkpoint_request_without_a_shard`,
  `a_one_member_router_keeps_the_shardless_checkpoint_default`,
  `a_shard_selector_is_appended_to_every_certificate_route`,
  `a_single_shard_source_keeps_the_unqualified_url`,
  `an_unknown_root_is_not_answered_with_an_empty_page`,
  `an_empty_page_without_a_local_root_does_not_finish_the_walk`,
  `is_known_root_requires_the_root_node_not_a_recorded_root`,
  `the_validation_window_excludes_the_empty_state`.
