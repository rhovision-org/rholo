# a10-d8-succession-20261205

**Evidence locality.** `local-devnet`

## Scope

A10's remaining D8 subset (issue [#712](https://github.com/rhovision-org/rholo/issues/712)): prove
that a standalone node persists and restarts abruptly, that an unbonded observer verifies the
master's checkpoint certificate and follows a post-anchor block, and that on device loss the
observer's **own data directory** starts as the standalone with the same genesis descriptors and the
operator-held genesis-bonded key, produces and finalises a new block, and reconciles the pre-loss
deploy without duplicating its effect. Also witness the named refusals for a wrong pin, a corrupt
stored certificate, a disjoint foreign bond set and a key outside the genesis bonds.

One local loopback host, debug build, one process per refusal case. The exact commands are in
`raw/command.txt`; the assertion-to-log map is `raw/assertions.md`.

## Provenance

| | |
|---|---|
| gate | `D8-STANDALONE-SUCCESSION` |
| source | `48ac40f667129db754f1b97e1ec8a6c85148da4e` |
| binary | `0ba6b5d07f3ce7276a1fe60b4bfdd536d097e654412613718585fb0aa3219b07` |
| run | not a CI run; `tools/standalone-succession-drill.sh` on the recorded source |
| reference | none (local witness) |
| packaged | `2026-12-05T01:19:55+00:00` |
| verdict | **PASS** |

Every file listed in `manifest.json` is hashed in `SHA256SUMS.json`. **`execution_proven` is
false**: the digests prove the bytes are the bytes, not that the run happened or that its verdict is
sound.

## Result

- `succession_default.log` — `a_standalone_node_restarts_from_its_own_store` (same genesis,
  non-genesis stored checkpoint anchor, no height/anchor regression) and
  `an_observer_replicates_and_a_promoted_successor_extends_the_chain` (observer certificate at its
  own anchor, post-anchor block by hash, promotion, `syncPhase: running`, `proposer: true`, a new
  finalised anchor, deploy-id reconciliation, no duplicate balance, fresh successor transfer).
- `sigkill_durability.log` — a real `rnode` subprocess is `SIGKILL`ed after a finalised transfer; the
  restart keeps the genesis and captured anchor, the captured block is still at its height, the
  transfer is in exactly one block, and the balance is unchanged.
- `refusal_wrong_pin.log` — `restored genesis ... differs from pinned genesis ...; refusing to enter
  Running`.
- `refusal_corrupt_certificate.log` — `the stored checkpoint certificate failed re-verification at
  boot` after a stored head attestation byte is flipped.
- `refusal_foreign_bonds.log` — `the certificate is not quorate` for a disjoint foreign bond set.
- `unbonded_key.log` — a successor key outside the genesis bonds reports `proposer: true` and
  `syncPhase: running`, serves, and its stored checkpoint anchor does not advance over the window.

## Non-claims

- Local loopback, one host, debug build; not a multi-host, multi-validator or production-timing
  result.
- The observer may remain in `CatchingUp` behind a producing master; the succession property is the
  stored certificate anchor, not the observer's phase.
- A foreign bond **superset** that keeps the genesis signer quorate is not distinguished at boot.
  The sync path's bond-drift gate refuses it; the boot path does not. A boot-time check would also
  refuse a legitimate post-genesis bond transition on restart and needs the checkpoint-chain rule.
- No restore-to-device path, no online LMDB snapshot, no embedded node API, no versioned backup-file
  manifest, no automatic promotion, no zero-RPO claim.
- Pending **remote** operation reconciliation is A2/A6 integration; this record reconciles the local
  deploy effect by deploy id.
- The refusal cases are `#[ignore]` heavy witnesses run one process at a time; the default CI suite
  runs the durability and promotion tests.

## Reproduce

```sh
tools/standalone-succession-drill.sh
python3 tools/evidence-pack.py verify --record spec/audit/evidence/a10-d8-succession-20261205 --require-pins
```

The drill writes `target/a10-d8-succession/`, pins `git rev-parse HEAD` and
`sha256sum target/debug/rnode`, runs the default succession suite, each refusal case with
`--ignored --exact`, and the SIGKILL subprocess test.
