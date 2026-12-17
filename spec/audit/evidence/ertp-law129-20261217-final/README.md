# ertp-law129-20261217-final

**Evidence locality.** `local-devnet`

## Scope

The final ERTP implementation for issue #758 on source `f51f6e586c`. It covers the amended Law 129
amount algebra and lifecycle model, the production ERTP contracts and native REV settlement,
payment authenticity and capacity bounds, the emitted `ertp` corpus, the recorded compatibility
choices, and the branch-accounting drill. The Docker run uses the release image identified by the
packed image digest.

## Provenance

| | |
|---|---|
| gate | `ERTP-LAW129` |
| source | `f51f6e586c8643e0742e495d35f7d63e7ae51e2b` |
| binary | `b7c222b20be885aa514a7ab70664d8eda10c0011116c17262066b14a3b033816` (Docker image ID digest) |
| run | local run; no hosted run URL is claimed at packaging |
| reference | local `cargo test`, Lean emission, witness census, docs checks and the Docker accounting drill listed below |
| packaged | `2026-12-17T22:38:42+00:00` |
| verdict | **PASS** |

Every file listed in `manifest.json` is hashed in `SHA256SUMS.json`. **`execution_proven` is
false**: the digests prove the bytes are the bytes, not that the run happened or that its verdict is
sound.

## Result

- `raw/ertp_contract.log`: 38 passed, including the two compatibility tests
  (`get_ledger_token_is_the_callable_payment_object` and
  `invalid_rev_amounts_are_normal_refusals`), the corpus consumers (12 amount and 13 lifecycle
  rows, with brand and kind columns checked and a REV bearer split row), the actual-state sibling
  merge and stale-base tests, fabricated-payment and capacity-bound tests, and the phlo baselines.
- `raw/ertp_node.log`: 1 passed. The standalone validator deploy mints, splits and deposits through
  `rho:rchain:ertp`.
- `raw/system_processes.log`: 36 passed. `raw/native_state.log`: 110 passed. `raw/retention.log`:
  the raw overlay subtotal is `keys=3 bytes=104 brand_leaf=38 payment_leaf=33`.
- `raw/protocol_corpus.log`: 1 passed. `raw/rust_witnesses.log`: all 30 Law 129 witnesses ran and
  passed.
- `raw/laws_build.log`: the register is consistent at 129 laws, 189 entries and 2,193 named
  declarations. `raw/laws_emit.log` and `raw/corpus_emit.log`: the committed register and all
  emitted corpora match Lean. `raw/docs_check.log`: the documentation checks pass.
- `raw/phlo.log`: kit 72,680; mint 115,496; deposit 142,874; withdraw 184,652; REV fund 56,673;
  redeem 61,919; withdraw 81,907; split 129,725.
- `raw/docker-result.json`: the core profile passes (cross-brand refusals, phlo-abort rollback,
  same-block races, REV settlement and restart persistence). The consensus profile records the
  executing image digest and genesis, reaches an agreed finalized block before reading holdings,
  and passes the branch-accounting assertion: independent deposits both survive, the shared payment
  is credited at most once and spent, and the issuer cap is exhausted with one maximum payment per
  validator. The final agreed state is block
  `3c91446a182b63c7181ab9196249495f1b6b4f37a2483f9479b28d6cbbc8872b`,
  state root `4c1b984f4475a1527dae45bc6c9e77dd465196b9cf94aadd921d1804ac03fd97`,
  height 54. The recorded genesis is
  `e8f0a0e3de0232ead70a8404230431dad9ffb37fdd42978397803d3b10964dc1`.

## What this does not establish

A finite local run, not a universal safety theorem or a hosted release-gate run. The named CI job
`ertp-accounting` is defined for the hosted run; this pack records the local execution. The model's
refusal preservation is definitional (`observedState` returns the pre-state on an error), not a
proof of production rollback; the production abort and refusal paths are exercised by the tests
and Docker drill. The REV bearer corpus row is tied to the production path, while the abstract REV
reserve model remains a sequential accounting model. The independent-invention exchange is an
interface-portability experiment in one node, not a cross-chain bridge. The implementation is
fresh-genesis only; old-genesis chains are not migrated. The Lean register's Coq cross-check is an
environmental check outside this pack. No mainnet or fork claim is made.

## Reproduce

```sh
cargo test -p rchain-casper --test ertp
cargo test -p rchain-node --test ertp_node
cargo test -p rchain-rholang --lib system_processes::tests
cargo test -p rchain-rholang --lib native_state::
cargo test -p rchain-rholang --lib native_state::ertp_auth_tests -- --nocapture
cargo test -p rchain-rholang --test lean_protocol_corpus
cargo test -p rchain-casper --test ertp ertp_operation_phlo_costs_are_measured -- --nocapture
cd spec && lake build Rchain.LawsMain
cd .. && tools/emit-lean-laws.sh --check
tools/emit-lean-corpus.sh --check
tools/check-lean-conformance.sh --imports-only
tools/check-rust-witnesses.sh spec/audit/evidence/ertp-law129-20261217-final/raw/law129-witnesses.txt
make check-docs
tools/devnet.sh build
python3 tools/ertp-docker-e2e.py --profile all
```

The witness list is regenerated from the register with:

```sh
awk -F'\t' '$1==129 {print $14}' spec/laws.tsv | tr ',' '\n' \
  | sed 's/^ *//;s/ *$//' | grep -v '^$' \
  > /tmp/law129-witnesses.txt
```
