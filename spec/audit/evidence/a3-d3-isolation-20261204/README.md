# a3-d3-isolation-20261204

**Evidence locality.** `local-devnet`

## Scope

A local, loopback run of `node/tests/shard_lifecycle.rs::
two_partitions_finalise_independently_with_disjoint_membership`. It answers one question: can two
authoritative shard partitions, each created by its own genesis ceremony and validated by a disjoint
member, refuse wrong-shard ingress, finalise independently, and each restart alone from its own
stopped store?

Two nodes: A creates and validates `/root` (bond A 100); B creates and validates `/root/child`
(bond B 100). The child's parent id `/root` is naming, not authority. Both are stopped, then each is
restarted alone on fresh ports with the other lane absent.

## Provenance

| | |
|---|---|
| gate | `D3-SHARD-ISOLATION` |
| source | `01bad3f8ae435bd0d714ce0521940d5ca8fdd443` |
| binary | `7bc77343c6069604d495f00e51d912bec68592d577951d4b382eab1a4e4e67c2` |
| run | local loopback run; no GitHub Actions URL exists for this arm |
| reference | `spec/audit/runbooks/a3-d3-isolation-20261204.md` |
| packaged | `2026-12-04T19:45:19+00:00` |
| verdict | **PASS** |

Every file listed in `manifest.json` is hashed in `SHA256SUMS.json`. **`execution_proven` is
false**: the digests prove the bytes are the bytes, not that the run happened or that its verdict is
sound.

## Result

`raw/assertions.md` enumerates the six assertions; `raw/result.txt` is libtest's verdict. All held:

1. Two shard ceremonies created `/root` and `/root/child`, with distinct genesis identities.
2. A reported only `/root`; B reported only `/root/child`, each primary with its own genesis hash.
3. Each lane reached a non-genesis block and served a certificate naming its own `shardId` with a
   distinct `anchorPostState`.
4. Child→A, root→B and `/root/other`→both were refused with the router's named "not a member" error.
5. B alone restarted and exceeded its pre-shutdown height; A alone then did the same. Both had a
   stored checkpoint before shutdown.
6. The node-local deploy pool was cleared before the alone restarts to isolate the replay assertion
   from a future-dated autopropose dummy (the "1 not valid yet" proposer residual).

`raw/run.log` is the full `--nocapture` output; `cargo test` finished in 60.00 s in this run (the
test has also passed at 101.48 s and 71.73 s on the same source).

## What this does not establish

- One local topology, one host, one debug build. It does not measure a multi-validator network,
  production timing, or behaviour under adversarial peers.
- The two partitions come from **two ceremonies**. This run does not demonstrate a single ceremony
  carrying two validator sets: issue #456 requires the ceremony key to be the sorted-first bond on
  the lane it creates, and an absent bonded validator in the other lane's round stalled the
  own-record reconciler in the attempted hand-off.
- It does not demonstrate joining a lane from a peer certificate; that is D-3's `shard_join.rs`
  (`spec/audit/evidence/d3-per-shard-bootstrap-20261203/`).
- The restart clears the node-local deploy pool. The pool is not consensus state and no deploy effect
  is discarded by the test, but this run does not establish a restart with a persisted future-dated
  dummy; that proposer liveness residual is recorded, not fixed.
- It does not establish dynamic shard creation, protocol-level retirement, shard migration, cross-host
  isolation, or measured scale.
- `execution_proven` is false, as above; the record is the bytes the run produced.

## Reproduce

```sh
cargo test -p rchain-node --test shard_lifecycle -- --nocapture
```

At source `01bad3f8ae435bd0d714ce0521940d5ca8fdd443`; the libtest binary hash is pinned above.
The test starts several in-process nodes and takes the heavyweight node lock; allow several minutes.
