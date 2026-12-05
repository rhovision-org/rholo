# Standalone durability and succession (A10)

**Status: restart durability, observer replication, promotion to standalone, the named refusals and
an abrupt-kill witness are regression-tested locally.** This is the pre-Mainnet A10 subset in
[#712](https://github.com/rhovision-org/rholo/issues/712). It adds no embedded node API, no backup
file format and no restore-to-device path.

## What is proven

### Restart durability

`node/tests/standalone_succession.rs::a_standalone_node_restarts_from_its_own_store` starts a
standalone node with its own genesis, lets it produce and finalise blocks, stops it gracefully, and
starts a new process on the same data directory. The second boot keeps the first boot's genesis
identity, does not lose chain height or the **stored checkpoint anchor**, and recovers its deploy
domain from stored block 0.

### Observer replication and promotion

`an_observer_replicates_and_a_promoted_successor_extends_the_chain` runs a standalone master and an
unbonded observer on the same genesis descriptors:

- the observer joins with `--bootstrap`, verifies the master's checkpoint certificate against the
  **genesis bonded pool**, and stores the certificate for its own anchor;
- it follows a **post-anchor block** by hash — replication is not only the certificate;
- the master is then stopped (device loss, never reopened) and the observer's **own data directory**
  is started as the standalone with `standalone = true`, the same `bonds.txt`/`wallets.txt`, the
  operator's genesis pin and the operator-held validator key;
- the successor keeps the genesis identity, runs (`syncPhase: running`), reports `proposer: true`,
  proposes above the observer's chain, and **finalises a new checkpoint anchor**;
- the pre-loss transfer is still resolved by deploy id at the block the master gave it, and the
  recipient's finalised balance is unchanged (no duplicate effect); a fresh transfer on the
  successor executes and finalises.

An observer behind a producing master can remain in `CatchingUp`; that is a liveness state, not the
succession property. The successor starts from the observer's **checkpoint anchor**, and the test
asserts the observer's tip-minus-anchor gap is inside `MAX_PROPOSAL_FINALITY_LAG` (32) before
promotion.

### Abrupt kill

`node/tests/standalone_kill.rs` spawns the shipped `rnode` binary, produces and finalises a REV
transfer, sends the process `SIGKILL`, and restarts on the same data directory. The genesis and the
stored checkpoint anchor survive, the captured finalised block is still the block at its height, the
transfer is still in exactly one block, and the recipient's balance is unchanged.

### Named refusals

The refusal arms are heavyweight and run explicitly (`--ignored`) on a quiet host:

| Replica | Refusal |
| --- | --- |
| Wrong genesis pin | `restored genesis ... differs from pinned genesis ...; refusing to enter Running` |
| Corrupt stored checkpoint head (one attestation byte flipped through `CheckpointCertificateCodec`) | `the stored checkpoint certificate failed re-verification at boot` |
| Disjoint foreign bond set (the genesis signer is not in the set) | `the certificate is not quorate` |
| Validator key outside the genesis bonds | the node serves and executes, but its finalised anchor never advances (the active-set check refuses its proposals) |

**A superset foreign bond set that keeps the genesis signer quorate is not distinguished at boot.**
The sync path's bond-drift gate refuses it, but the boot path re-verifies only the certificate's
quorum against the configured bonds; adding the pool comparison at boot would also refuse a
legitimate post-genesis bond set on restart, which needs the checkpoint-chain rule. This is a D8
non-claim, not a silent pass.

## Promotion procedure

1. Keep the observer a synced full node with the **same genesis descriptors** as the standalone. An
   observer is a node with no validator key; it is not a checkpoint file and not a backup archive.
2. Keep the **operator-held validator key** under separate custody. Without a key that is a genesis
   bond the observer can serve and locally execute but cannot extend the chain.
3. Before the loss, confirm the observer has followed the lost device's last signed block and its
   checkpoint anchor is within 32 heights of its tip. Promote only after the observer is caught up;
   a lagging observer can make the successor re-sign a sequence the lost device used.
4. Stop the observer so it owns its store. **Never run the lost device and its successor with the
   same key** — two writers equivocate.
5. Start the observer's data directory as the standalone:

   ```sh
   rnode run -s --dev-mode ... \
     --data-dir <observer data dir> \
     --bonds-file <the same bonds.txt> --wallets-file <the same wallets.txt> \
     --expected-genesis-hash <the master's genesis> \
     --validator-private-key-path <the operator-held key> \
     --autopropose --no-upnp --host <successor host> ...
   ```

   Do not pass `--bootstrap` and do not configure a checkpoint source: a standalone node clears its
   seeds, takes the populated-DAG branch, re-verifies the stored certificate and recovers its deploy
   domain from stored block 0.
6. Confirm `/api/v1/status` reports the same `shardId`, the expected `checkpoint.anchorHeight`, and
   `proposer: true`; wait for the next anchor to advance.

## Recovery point

The recovery point is the **stored checkpoint anchor**, not the tip:

- `GET /api/v1/status` → `checkpoint.digest`, `checkpoint.anchor`, `checkpoint.anchorHeight`,
  `checkpoint.ageBlocks`, `latestBlockNumber` (`latestBlockNumber` is one past the tip);
- `GET /api/last-finalized-block` is a DAG latest-message read; on a lone proposer's own chain it can
  be unavailable, so the certificate anchor is the succession surface.

The difference between the observer's tip and its anchor is work **above** the recovery point. There
is no zero-RPO claim; the observer's anchor is what the successor is guaranteed to carry.

## Limits and non-claims

- No reverse path: you cannot restore a backup onto the lost device; the observer becomes the
  standalone.
- No online LMDB snapshot; stop a node before copying its store.
- No automatic promotion, no observer bond or validator status, no migration to a community or
  Mainnet.
- The thin reducer/RSpace embedding boundary and public embedded node API, and a versioned backup
  manifest (`rholo-standalone-backup-v1`), are not delivered.
- No cross-host, multi-region or measured-scale claim.
- A superset foreign bond set is not refused at boot (see above).
- Pending **remote** operation reconciliation is A2/A6 integration; this slice reconciles the local
  deploy effect by deploy id.

## Evidence

The local witnesses are `node/tests/standalone_succession.rs` (two default tests and four
`#[ignore]` refusal tests) and `node/tests/standalone_kill.rs`. The D8 evidence record is packed
under `spec/audit/evidence/a10-d8-succession-20261205/` (gate `D8-STANDALONE-SUCCESSION`) with the
runbook `spec/audit/runbooks/a10-d8-succession-20261205.md`. `execution_proven` is false: the digest
chain proves the bytes, not the verdict.
