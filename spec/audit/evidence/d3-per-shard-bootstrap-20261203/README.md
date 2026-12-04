# d3-per-shard-bootstrap-20261203

**Evidence locality.** `local-devnet`

## Scope

A local, loopback run of the D-3 regression:
`node/tests/shard_join.rs::a_wiped_child_shard_joins_from_the_bootstraps_child_certificate`.
It answers one question: can a wiped, unbonded member of a **non-primary** shard restore that shard
from the bootstrap's shard-pinned checkpoint certificate and reach the certificate's anchor?

The topology is two nodes. A is the genesis master and the sole bonded validator on `/root` and
`/root/child` (100 of 100 per lane) with `autopropose` and a dev dummy deployer key, so each lane
finalises on its own and its collector signs a 100-of-100 certificate. B has the same shard
descriptors (same genesis identities and one-bond trust anchor), no validator key, and a checkpoint
source pointing at A.

## Provenance

| | |
|---|---|
| gate | `D3-PER-SHARD-BOOTSTRAP` |
| source | `b0efe0812019fefd49dcf506cfd51d9a77780a5b` |
| binary | `f01bcadcd5f56364926905b9e989900bc705d872dba127bf13313357c9e560eb` |
| run | local loopback run; no GitHub Actions URL exists for this arm |
| reference | `spec/audit/runbooks/d3-per-shard-bootstrap-20261203.md` |
| packaged | `2026-12-03T23:41:12+00:00` |
| verdict | **PASS** |

Every file listed in `manifest.json` is hashed in `SHA256SUMS.json`. **`execution_proven` is
false**: the digests prove the bytes are the bytes, not that the run happened or that its verdict is
sound.

## Result

`assertions.md` enumerates the four assertions; `result.txt` is libtest's verdict. All four held:

1. `GET /api/v1/checkpoint?shardId=/root` and `?shardId=/root/child` each served a certificate with
   `checkpoint.anchorHeight >= 1` (a real finalized fringe, not genesis).
2. B's root lane reached height >= 1 after the restore.
3. B's child lane reached the child certificate's captured anchor height — the D-3 assertion. A
   genesis-only restore cannot move a lane past genesis, so this is the certificate-anchored join.
4. B reported the same per-shard `genesisHash` as A on both lanes.

`run.log` is the full `--nocapture` output; `cargo test` finished in 66.94 s.

## What this does not establish

- One local topology, one run: a sole bonded validator on a debug build, and an **unbonded**
  joiner. It does not measure a multi-validator network, a bonded cold validator (Law 108's N>=4
  boundary still applies there), or production timing.
- `execution_proven` is false, as above; the record is the bytes the run produced.
- It does not establish liveness under adversarial peers, nor that a non-cooperating bootstrap
  cannot stall a join (the walk still has its bounded give-up rule, Law 69).
- The three sync defects this run found are pinned by unit tests named in the runbook; this record
  is the end-to-end witness, not a proof that no other multi-shard fan-out path is unguarded.

## Reproduce

```sh
cargo test -p rchain-node --test shard_join -- --nocapture
```

At source `b0efe0812019fefd49dcf506cfd51d9a77780a5b`; the libtest binary hash is pinned above. The
test is part of `cargo test -p rchain-node --tests` (serialized by the heavyweight node lock) and is
also a Law 101 Rust witness.
