# a3-d3-isolation-20261204

**Evidence locality.** `local-devnet`

## Scope

A local, loopback run of `node/tests/shard_lifecycle.rs::
two_partitions_finalise_independently_with_disjoint_membership`. It answers one question: can two
authoritative shard partitions from one genesis ceremony run with **disjoint membership**, refuse
wrong-shard ingress, finalise independently, and each restart alone from its own stopped store?

The topology is two nodes. A is the genesis master and the sorted-first bond on both lanes; it keeps
`/root` (bond A 100) and retires `/root/child`. The child's genesis bonds A 1 and B 100, so B — after
recovering A's stopped child store — is a strict supermajority on that lane and finalises alone. A
and B are stopped, then each is restarted alone on fresh ports with the other lane absent.

## Provenance

| | |
|---|---|
| gate | `D3-SHARD-ISOLATION` |
| source | `8baee55fd090bdb8c3e39a0a5dc640e8c70b3b8c` |
| binary | `6b302874e53ecfe4384d70078159af8513ec7e4e2766232c7a640650a03da82f` |
| run | local loopback run; no GitHub Actions URL exists for this arm |
| reference | `spec/audit/runbooks/a3-d3-isolation-20261204.md` |
| packaged | `2026-12-04T19:15:20+00:00` |
| verdict | **PASS** |

Every file listed in `manifest.json` is hashed in `SHA256SUMS.json`. **`execution_proven` is
false**: the digests prove the bytes are the bytes, not that the run happened or that its verdict is
sound.

## Result

`raw/assertions.md` enumerates the seven assertions; `raw/result.txt` is libtest's verdict. All held:

1. One ceremony created `/root` and `/root/child`, with distinct genesis identities.
2. A retired the child membership and retained the child directory; B recovered the stopped child
   store, pinned its genesis hash, and ran as that lane's only member.
3. A reported only `/root`; B reported only `/root/child`, each primary with its own genesis hash.
4. Each lane reached a non-genesis block and served a certificate naming its own `shardId` with a
   distinct `anchorPostState`.
5. Child→A, root→B and `/root/other`→both were refused with the router's named "not a member" error.
6. B alone restarted and exceeded its pre-shutdown height; A alone then did the same. Both had a
   stored checkpoint before shutdown.
7. The node-local deploy pool was cleared before the alone restarts to isolate the replay assertion
   from a future-dated autopropose dummy (the "1 not valid yet" proposer residual).

`raw/run.log` is the full `--nocapture` output; `cargo test` finished in 121.27 s in this run (the
test has also passed at 196 s and 130 s on the same source).

## What this does not establish

- One local topology, one host, one debug build. It does not measure a multi-validator network,
  production timing, or behaviour under adversarial peers.
- The child lane is seeded from a **stopped** store; there is no live LMDB snapshot API. The
  certificate-anchored cold join from a peer is D-3's `shard_join.rs`
  (`spec/audit/evidence/d3-per-shard-bootstrap-20261203/`), not this run.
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

At source `8baee55fd090bdb8c3e39a0a5dc640e8c70b3b8c`; the libtest binary hash is pinned above.
The test starts several in-process nodes and takes the heavyweight node lock; allow several minutes.
