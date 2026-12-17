# ertp-law129-20261217

**Evidence locality.** `local-devnet`

## Scope

The complete ERTP delivery for issue #758: issuer-local Rholang state for the
generic nat/set/copyBag kits, the Law 129+ surface and lifecycle model, the
emitted `ertp` conformance corpus, the direct bearer split/redeem of a public
REV payment, and a node-level deploy that mints, splits and deposits through
`rho:rchain:ertp`. The question is whether the emitted corpus and the
production-path tests agree on the commit pinned below.

## Provenance

| | |
|---|---|
| gate | `ERTP-LAW129` |
| source | `cf2cae734547b2ba2394b250d66b4d39b5efc768` |
| binary | `9d2f3bfdd460b63bbabba4531e4095782b8cea34082dda7e5013462328135a19` |
| run | local run; no CI run URL is claimed at packaging |
| reference | local `cargo test` and Lean emission checks below |
| packaged | `2026-12-17T13:51:47+00:00` |
| verdict | **PASS** |

Every file listed in `manifest.json` is hashed in `SHA256SUMS.json`. **`execution_proven` is
false**: the digests prove the bytes are the bytes, not that the run happened or that its verdict is
sound.

## Result

- `raw/ertp_contract.log`: 24 passed. The complete ERTP integration suite, including
  `lean_ertp_amount_corpus_agrees` (all 12 emitted amount rows through the blessed genesis
  contract), `lean_ertp_lifecycle_corpus_agrees` (all 8 emitted lifecycle rows), and
  `a_public_rev_payment_splits_and_redeems_without_its_purse`.
- `raw/ertp_node.log`: 1 passed. A real standalone validator boots the blessed genesis, accepts a
  signed deploy that reaches `rho:rchain:ertp`, mints 5, splits it into 2 and 3, deposits the
  2-child and observes balance 2; the node produces block 1.
- `raw/laws_build.log`: `lake build Rchain.LawsMain` reports the register consistent at 129 laws and
  189 entries with the amended Law 129 row.
- `raw/laws_emit.log` and `raw/corpus_emit.log`: the checked-in register and `spec/conformance/ertp.tsv`
  match their Lean definitions.
- `raw/imports.log`: `Rchain.lean` imports every library module.

## What this does not establish

A finite local witness, not a universal safety theorem or a multi-validator network claim. One host,
one debug build, no production timing. The model abstracts capability bytes, gas and canonical wire
encoding; the canonicaliser and production contract are exercised by the corpus and the native
tests, not by a byte-level Lean proof. The Lean register's Coq cross-check is an environment check
outside this pack (the harness Coq version is recorded separately in the gate log). No mainnet or
fork claim is made; `PREFIX_ERTP` has not been populated on a chain.

## Reproduce

```sh
cargo test -p rchain-casper --test ertp
cargo test -p rchain-node --test ertp_node
cd spec && lake build Rchain.LawsMain
cd .. && tools/emit-lean-laws.sh --check
tools/emit-lean-corpus.sh --check
tools/check-lean-conformance.sh --imports-only
```
