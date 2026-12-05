# D8 standalone succession witness (2026-12-05)

**Issue:** [#712](https://github.com/rhovision-org/rholo/issues/712) (A10, parent #688).
**Gate:** `D8-STANDALONE-SUCCESSION`.
**Evidence:** `spec/audit/evidence/a10-d8-succession-20261205/`.
**Source:** `48ac40f667129db754f1b97e1ec8a6c85148da4e`; binary
`target/debug/rnode` `0ba6b5d07f3ce7276a1fe60b4bfdd536d097e654412613718585fb0aa3219b07`.

## Run

Local loopback, one host, debug build, one process per refusal case. Reproduce with
`tools/standalone-succession-drill.sh`; it writes `target/a10-d8-succession/` and exits non-zero on
any arm failure. The raw logs and the assertion map are in the evidence record.

## Topology

A single-shard, single-validator chain keeps the certificate deterministic:

| Node | Config | Role |
| --- | --- | --- |
| A | `deploy_conf`, autopropose, dev deployer key, `VALIDATOR_PRIV_HEX` | standalone master, sole genesis bond; produces and finalises |
| B | `joiner_conf`, same `bonds.txt`/`wallets.txt`, explicit checkpoint source, no validator key | unbonded observer; verifies and follows |
| P | `successor_conf` over **B's own dir**, same genesis files, genesis pin, `VALIDATOR_PRIV_HEX`, autopropose, no bootstrap | promoted successor |

The master's `bonds.txt`/`wallets.txt` are copied into `<observer>/genesis/` while A is alive. The
successor must use those exact bytes: `genesis_descriptors_from_config` reads them to install the
native genesis state, and a regenerated wallets file is a different genesis.

## What was run

```sh
cargo test -p rchain-node --test standalone_succession -- --test-threads=1
cargo test -p rchain-node --test standalone_succession a_successor_refuses_a_wrong_genesis_pin -- --ignored --exact
cargo test -p rchain-node --test standalone_succession a_successor_refuses_a_corrupt_checkpoint_certificate -- --ignored --exact
cargo test -p rchain-node --test standalone_succession a_successor_refuses_a_foreign_bond_set -- --ignored --exact
cargo test -p rchain-node --test standalone_succession a_key_outside_the_genesis_bonds_cannot_extend_the_chain -- --ignored --exact
cargo test -p rchain-node --test standalone_kill -- --test-threads=1
```

| Clause | Test |
| --- | --- |
| Standalone persists and restarts from its own store | `a_standalone_node_restarts_from_its_own_store` |
| Abrupt SIGKILL preserves finalised state, no duplicate effect | `standalone_kill.rs::a_sigkilled_standalone_keeps_finalised_state_without_duplicating_an_effect` |
| Observer verifies the certificate, follows a post-anchor block | `an_observer_replicates_and_a_promoted_successor_extends_the_chain` |
| Observer's own dir starts standalone, same genesis, proposes/finalises | same test |
| Wrong-genesis pin refused with a named reason | `a_successor_refuses_a_wrong_genesis_pin` |
| Corrupt stored certificate refused with a named reason | `a_successor_refuses_a_corrupt_checkpoint_certificate` |
| Disjoint foreign bond set refused with a named reason | `a_successor_refuses_a_foreign_bond_set` |
| Unbonded key can serve but cannot extend the chain | `a_key_outside_the_genesis_bonds_cannot_extend_the_chain` |
| Reconcile the pre-loss deploy without repeating it | deploy-status and balance in the promotion test |

## Findings while building the witness

1. **The checkpoint anchor is the succession surface, not `/api/last-finalized-block`.** The latter
   reads the DAG's latest-message fringe; on a lone proposer's own chain it answers `Finalized
   fringe is not available.` The stored certificate anchor (`/api/status.checkpoint.anchorHeight`)
   is what a successor boots from and what the tests compare.
2. **An empty autopropose block has no merge base.** Without a dev deployer key the proposer's
   empty blocks leave `fringe_state_hash` at zero and the collector refuses to sign an anchor; a
   `Nil`-deploy chain also needs three blocks before the anchor's fringe is non-empty. The tests use
   autopropose with the dev deployer key (dummy deploy), as the devnet does.
3. **A producing master can keep a fresh observer in `CatchingUp`.** That is a liveness state, not
   the succession property: the observer still stores the certificate at its own anchor. The
   successor starts from that anchor, and the test asserts the observer's tip-minus-anchor gap is
   within `MAX_PROPOSAL_FINALITY_LAG` (32) before promotion.
4. **A synced store can hold bodies with no DAG entry at shutdown.** The helper waits for a
   non-genesis height and a short persistence grace before stopping the observer; without it the
   successor takes the empty-DAG path.
5. **The `checkpoint-*` stores are named DBs in one `dagstorage` LMDB environment.** The corrupt
   arm flips one attestation byte through `CheckpointCertificateCodec` in the `checkpoint-head` row;
   deleting files would take the DAG with it.
6. **A foreign bond set that keeps the genesis signer quorate is not refused at boot.** The sync
   path's `check_bond_set_unchanged` refuses it; the boot path re-verifies the certificate's quorum
   only. A boot-time pool check would also refuse a legitimate post-genesis bond set on restart,
   which needs the checkpoint-chain rule. Recorded as a D8 non-claim.
7. **Process-global proposer latches leak between in-process nodes.** The proposal-isolation latch
   is cleared at the start of each heavy test (the operator resume the admin route performs); the
   refusal cases are also `#[ignore]` and run one process at a time so a 32-height isolation from
   one master cannot halt the next test's proposer.
8. **The explicit `POST /api/v1/propose` refusal for an unbonded key can be masked by the host
   resource guard** (`Proposal withheld: resource pressure`). The functional witness is the stored
   anchor not advancing while `proposer: true`; on a bonded key autopropose grows it.

## Evidence

`spec/audit/evidence/a10-d8-succession-20261205/` (gate `D8-STANDALONE-SUCCESSION`, locality
`local-devnet`): `raw/assertions.md`, `raw/command.txt`, `raw/result.txt`, the six arm logs,
`raw/source-sha.txt`, `raw/binary-sha256.txt`, `raw/test-binaries.txt`. Packed with
`tools/evidence-pack.py` and verified with `--require-pins`; `execution_proven` is false.

## Non-claims

- One local loopback run, one host, debug build; not multi-host, multi-validator or
  production-timing.
- The observer may remain `CatchingUp` behind a producing master.
- A foreign bond **superset** that keeps the genesis signer quorate is not distinguished at boot.
- No restore-to-device path, no online LMDB snapshot, no embedded node API, no versioned backup-file
  manifest, no automatic promotion, no zero-RPO claim.
- Pending remote-operation reconciliation is A2/A6 integration; the local deploy effect is
  reconciled by deploy id.
- No new consensus, block, genesis or checkpoint statement format; no RC arm and no D7 change.
