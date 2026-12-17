# ertp-law129-20261217

**Evidence locality.** `local-devnet`

## Scope

The complete ERTP delivery for issue #758 on the fresh-genesis contract: issuer-local
Rholang state for the generic nat/set/copyBag kits, the amended Law 129 total
amount algebra with the checked-interface bridge, payment authenticity and aggregate
capacity bounds, the emitted `ertp` conformance corpus (12 amount rows and 12
lifecycle rows), the public REV bearer path, a sibling-block merge of independent
purse deposits, success-and-state-asserting phlo measurements, and a real-validator
deploy that mints, splits and deposits through `rho:rchain:ertp`. The question is
whether the emitted corpus, the Lean register and the production-path tests agree on
the commit pinned below.

## Provenance

| | |
|---|---|
| gate | `ERTP-LAW129` |
| source | `3e9f3b16a30e9a9a4f49312f7b93dd8ab66b8f13` |
| binary | `b3d8aefcecd8bf8f40b267a25e884a0ba42a25ff7795bd91fa884b544f214e75` |
| run | local run; no CI run URL is claimed at packaging |
| reference | local `cargo test`, Lean emission, witness census and docs checks listed below |
| packaged | `2026-12-17T16:25:00+00:00` |
| verdict | **PASS** |

Every file listed in `manifest.json` is hashed in `SHA256SUMS.json`. **`execution_proven` is
false**: the digests prove the bytes are the bytes, not that the run happened or that its verdict is
sound.

## Result

- `raw/ertp_contract.log`: 29 passed. The complete ERTP integration suite, including
  `lean_ertp_amount_corpus_agrees` (12 emitted amount rows), `lean_ertp_lifecycle_corpus_agrees`
  (12 emitted lifecycle rows with refusal/liveness observations ordered after the asserted event,
  including duplicate-set mint preservation and refused-deposit retry),
  `sibling_independent_deposits_merge_and_both_balances_survive`,
  `a_fabricated_payment_cannot_credit_a_purse`, `a_fabricated_rev_payment_cannot_credit_a_rev_purse`,
  `a_deploy_cannot_claim_the_public_rev_brand`,
  `an_issuer_capacity_refuses_the_element_past_the_aggregate_bound`, and
  `ertp_operation_phlo_costs_are_measured`.
- `raw/ertp_node.log`: 1 passed. A real standalone validator boots the blessed genesis, accepts a
  signed deploy that reaches `rho:rchain:ertp`, mints 5, splits it into 2 and 3, deposits the
  2-child and observes balance 2; the node produces block 1.
- `raw/system_processes.log`: 36 passed; the ERTP handler retains the pure canonical set/copyBag
  helpers, the authenticity registry and the REV reserve boundary. `raw/native_state.log`: 109
  passed, including the `PREFIX_ERTP_AUTH` registry test; the legacy native issuer ledger and
  `PREFIX_ERTP` are gone.
- `raw/protocol_corpus.log`: 1 passed, including the protocol catalog row probing
  `rho:rchain:ertp:ledger` through `revBrand` with a `(bool, name)` reply.
- `raw/rust_witnesses.log`: all 19 Rust witnesses named by Law 129 ran and passed, with no
  zero-match witness (`raw/law129-witnesses.txt`).
- `raw/phlo.log`: measured deploy costs (phlo) after asserting each operation's success reply and
  post-state: kit 72,663; mint 115,462; deposit 142,840; withdraw 184,601; REV fund 56,673;
  REV redeem 61,919; REV withdraw 81,890; REV split 129,674. The same numbers are asserted in
  `ertp_operation_phlo_costs_are_measured`.
- `raw/laws_build.log`: `lake build Rchain.LawsMain` reports the register consistent at 129 laws
  and 189 entries, 2,163 declarations, 0 on `native_decide`.
- `raw/laws_emit.log` and `raw/corpus_emit.log`: the committed register and all emitted corpora,
  including `spec/conformance/ertp.tsv` (24 rows) and `spec/conformance/protocol.tsv` (10 rows),
  match their Lean definitions. `raw/imports.log`: `Rchain.lean` imports the library modules.
- `raw/docs_check.log`: `make check-docs` passes. `raw/build_rnode.log` records the binary build
  pinned above.

## What this does not establish

A finite local witness, not a universal safety theorem or a multi-validator network claim. One
host, one debug build, no production timing. The model abstracts capability bytes, gas, reducer
dispatch, canonical `ParSet`/`ParMap` wire encodings and durable cross-block operation receipts;
the canonicaliser and production contract are exercised by the corpus and production tests, not by
a byte-level Lean proof. The phlo baseline is an operation-cost and state-growth proxy, not a
count of trie storage nodes. The independent-invention exchange requested in #758 is not claimed
by this pack. The implementation is **fresh-genesis only**: an old-genesis chain retains its old
committed ERTP contract, and no migration/compatibility path is provided or claimed. The Lean
register's Coq cross-check is an environment check outside this pack; no mainnet or fork claim is
made. No chain has run the removed `PREFIX_ERTP` prefix.

## Reproduce

```sh
cargo test -p rchain-casper --test ertp
cargo test -p rchain-node --test ertp_node
cargo test -p rchain-rholang --lib system_processes::tests
cargo test -p rchain-rholang --lib native_state::
cargo test -p rchain-rholang --test lean_protocol_corpus
cargo test -p rchain-casper --test ertp ertp_operation_phlo_costs_are_measured -- --nocapture
cd spec && lake build Rchain.LawsMain
cd .. && tools/emit-lean-laws.sh --check
tools/emit-lean-corpus.sh --check
tools/check-lean-conformance.sh --imports-only
tools/check-rust-witnesses.sh target/ertp-law129-final/law129-witnesses.txt
make check-docs
```
