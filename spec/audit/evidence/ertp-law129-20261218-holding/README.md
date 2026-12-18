# ertp-law129-20261218-holding

**Evidence locality.** `local-devnet`

## Scope

The ERTP implementation for issue #758 on source `a19b3f6ad2`: one holding cell with payment and
purse facets, pure-Rholang guard-keyed payment proof and responder identity checks, no native
authenticity registry, the amended Law 129 holding/keyed-proof model, the emitted `ertp` corpus,
and the Docker core and consensus accounting drills. The binary is the local Docker image digest
built from this tree.

## Provenance

| | |
|---|---|
| gate | `ERTP-LAW129` |
| source | `a19b3f6ad2bbf77f381b615516d1c4b256a279b2` |
| binary | `0ba680a60e65656fcbfe273beb7482557411089ea78132d5d4b0241902450110` |
| run | local run on this source tree; no hosted run URL is claimed by this pack |
| reference | the commands in `raw/command.txt` and the raw logs listed in `manifest.json` |
| packaged | `2026-12-18T21:48:14+00:00` |
| verdict | **PASS** |

Every file listed in `manifest.json` is hashed in `SHA256SUMS.json`. **`execution_proven` is
false**: the digests prove the bytes are the bytes, not that the run happened or that its verdict is
sound.

## Result

- `raw/ertp_contract.log`: 41 ERTP integration tests passed, including the two emitted corpus
  consumers (15 amount and 13 lifecycle rows), sibling-block merge and stale-base tests,
  fabricated/relay/fake-payment tests, holding-facet and spent-payment tests, a REV bearer split
  test, the exact 16,384/16,385-byte aggregate boundary tests and the phlo baselines.
- `raw/ertp_node.log`: 1 passed. A real validator deploy mints, splits and deposits through
  `rho:rchain:ertp`.
- `raw/system_processes.log`: 36 passed. `raw/native_state.log`: 108 passed. The removed native
  authenticity-registry tests are gone with the registry; there is no retained per-payment leaf.
- `raw/compound_name_channel.log`: 3 passed. `raw/protocol_corpus.log`: 1 passed.
- `raw/rust_witnesses.log`: all 34 Law 129 Rust witnesses ran and passed.
- `raw/laws_build.log`: the register is consistent at 129 laws, 189 entries and 2,274 named
  declarations, with no `native_decide` dependency in the named declarations.
  `raw/laws_emit.log` and `raw/corpus_emit.log`: the committed register and emitted ERTP corpus
  match Lean. `raw/imports.log` and `raw/docs_check.log`: Lean import completeness and the
  documentation checks pass.
- `raw/phlo.log`: kit 88,607; mint 153,511; deposit 216,286; withdraw 281,008; REV fund 75,708;
  REV redeem 81,862; REV withdraw 115,393; REV split 193,264.
- `raw/docker-result.json`: image `sha256:0ba680a60e65656fcbfe273beb7482557411089ea78132d5d4b0241902450110`,
  genesis `ffbd10de1f5c8f5551c9eb5baf2b5c253daf717f87343f047702797f9158cc82`. The core profile
  passes cross-brand refusals, phlo-abort rollback, same-block races, REV settlement, restart
  persistence and the state probe (now using the issuer's guarded liveness proof, not a native
  authenticity leaf). The consensus profile passes fresh-validator sync and the partition arms;
  the agreed finalized state is height 54, block
  `93eaeebf2f3efed13062cd5d080d215f7693887c4010bf49e572bab15bdf27c3`, state root
  `01cbce4b6684dc1063725f4920a79fc2042705d71c3e66722b60d413f1c11af5`. Independent deposits both
  survive, the shared payment is credited at most once and spent, the issuer cap is exhausted, and
  four maximum payments survive.

## What this does not establish

A finite local witness, not a universal safety theorem or multi-validator network claim. The Lean
model proves the abstract holding-facet, one-shot payment, reusable purse, keyless-fake and relayed
proof/identity obligations; it does not mechanize Namespace Logic, SLMC, a full pi-calculus
firewall, or Rholang's name-freshness and compound-channel equality laws. Those rest on Rholang
runtime semantics and are pinned by the ERTP and `compound_name_channel` tests. The model's refusal
result is definitional (`observedState` returns the pre-state on an error), not a proof of
production rollback; production rollback and combined operations are exercised by the ERTP and
Docker tests. Canonical `ParSet`/`ParMap` encoding, gas, reducer dispatch, `copySet`, `displayInfo`
and the 32-byte brand identity are outside the model; the 16 KiB aggregate byte bound is
production-only and contract-tested; CopyBag post-burn re-mint is not a residual-count claim. The
merge base check covers tuple-space reads, not a stale native reserve/vault conflict. The
independent-invention exchange is an interface-portability experiment, not a bridge to another
chain. The implementation is fresh-genesis only; old-genesis chains are not migrated. The Lean
register's Coq cross-check is environmental (installed Coq 8.20.1 vs pinned 8.18.0) outside this
pack. No hosted CI run or mainnet/fork claim is made by this local pack.

## Reproduce

```sh
cargo test -p rchain-casper --test ertp
cargo test -p rchain-node --test ertp_node
cargo test -p rchain-rholang --lib system_processes::tests
cargo test -p rchain-rholang --lib native_state::
cargo test -p rchain-rholang --test compound_name_channel
cargo test -p rchain-rholang --test lean_protocol_corpus
cargo test -p rchain-casper --test ertp ertp_operation_phlo_costs_are_measured -- --nocapture
cd spec && lake build Rchain.LawsMain
cd .. && tools/emit-lean-laws.sh --check
tools/emit-lean-corpus.sh --check
tools/check-lean-conformance.sh --imports-only
tools/check-rust-witnesses.sh spec/audit/evidence/ertp-law129-20261218-holding/raw/law129-witnesses.txt
make check-docs
tools/devnet.sh build
python3 tools/ertp-docker-e2e.py --profile all
```
