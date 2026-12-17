# ertp-law129-20261217

**Evidence locality.** `local-devnet`

## Scope

The complete ERTP delivery for issue #758: issuer-local Rholang state for the
generic nat/set/copyBag kits, the amended Law 129 total amount algebra, capacity,
authority, lifecycle, refusal, independent-cell merge and REV-backing model, the
emitted `ertp` conformance corpus (12 amount rows and 12 lifecycle rows), the
public REV bearer path, a sibling-block merge of independent purse deposits, the
phlo baseline of the main operations, and a real-validator deploy that mints,
splits and deposits through `rho:rchain:ertp`. The question is whether the
emitted corpus, the Lean register and the production-path tests agree on the
commit pinned below.

## Provenance

| | |
|---|---|
| gate | `ERTP-LAW129` |
| source | `6ab3f750a75e97cccd37f14d7349804e665eb441` |
| binary | `eb9b5ad70aba7678845bf51f8bb4111273acaa340f620733d2f5aff03ba57b1c` |
| run | local run; no CI run URL is claimed at packaging |
| reference | local `cargo test`, Lean emission, witness census and docs checks listed below |
| packaged | `2026-12-17T15:40:37+00:00` |
| verdict | **PASS** |

Every file listed in `manifest.json` is hashed in `SHA256SUMS.json`. **`execution_proven` is
false**: the digests prove the bytes are the bytes, not that the run happened or that its verdict is
sound.

## Result

- `raw/ertp_contract.log`: 25 passed. The complete ERTP integration suite, including
  `lean_ertp_amount_corpus_agrees` (12 emitted amount rows through the blessed genesis contract),
  `lean_ertp_lifecycle_corpus_agrees` (12 emitted lifecycle rows, including foreign issuer,
  refused-deposit retry and split-mismatch preservation),
  `sibling_independent_deposits_merge_and_both_balances_survive` (two sibling blocks deposit into
  independent purse cells; the merge keeps both chains and both balances), and
  `ertp_operation_phlo_costs_are_measured`.
- `raw/ertp_node.log`: 1 passed. A real standalone validator boots the blessed genesis, accepts a
  signed deploy that reaches `rho:rchain:ertp`, mints 5, splits it into 2 and 3, deposits the
  2-child and observes balance 2; the node produces block 1.
- `raw/system_processes.log`: 36 passed; the ERTP handler retains only the pure canonical
  set/copyBag helpers and the REV reserve boundary. `raw/native_state.log`: 76 passed; the legacy
  native issuer ledger and `PREFIX_ERTP` are gone.
- `raw/protocol_corpus.log`: 1 passed, including the protocol catalog row now probing
  `rho:rchain:ertp:ledger` through `revBrand` with a `(bool, name)` reply.
- `raw/rust_witnesses.log`: all 15 Rust witnesses named by Law 129 ran and passed, with no
  zero-match witness (`raw/law129-witnesses.txt`).
- `raw/phlo.log`: measured deploy costs (phlo) for the operation baselines:
  kit 69,916; mint 104,569; deposit 130,580; withdraw 164,644; REV fund 48,204;
  REV redeem 52,957; REV withdraw 64,734; REV split 95,201. The same numbers are asserted in
  `ertp_operation_phlo_costs_are_measured`.
- `raw/laws_build.log`: `lake build Rchain.LawsMain` reports the register consistent at 129 laws
  and 189 entries, 2,150 declarations, 0 on `native_decide`.
- `raw/laws_emit.log` and `raw/corpus_emit.log`: the committed register and all emitted corpora,
  including `spec/conformance/ertp.tsv` (24 rows) and `spec/conformance/protocol.tsv` (10 rows),
  match their Lean definitions. `raw/imports.log`: `Rchain.lean` imports all 136 library modules.
- `raw/docs_check.log`: `make check-docs` passes (104 pages, 1,116 links, 188 anchors; inventory
  and counts match the register). `raw/build_rnode.log` records the binary build pinned above.

## What this does not establish

A finite local witness, not a universal safety theorem or a multi-validator network claim. One
host, one debug build, no production timing. The model abstracts capability bytes, gas, reducer
dispatch, canonical `ParSet`/`ParMap` wire encodings and durable cross-block operation receipts;
the canonicaliser and production contract are exercised by the corpus and production tests, not by
a byte-level Lean proof. The phlo baseline is an operation-cost and committed-state-growth proxy,
not a count of trie storage nodes. The independent-invention exchange requested in #758 is not
claimed by this pack. The Lean register's Coq cross-check is an environment check outside this
pack (the harness Coq version differs from the repository pin); no mainnet or fork claim is made.
No chain has run the removed `PREFIX_ERTP` prefix.

## Reproduce

```sh
cargo test -p rchain-casper --test ertp
cargo test -p rchain-node --test ertp_node
cargo test -p rchain-rholang --lib system_processes::tests
cargo test -p rchain-rholang --lib native_state::tests
cargo test -p rchain-rholang --test lean_protocol_corpus
cargo test -p rchain-casper --test ertp ertp_operation_phlo_costs_are_measured -- --nocapture
cd spec && lake build Rchain.LawsMain
cd .. && tools/emit-lean-laws.sh --check
tools/emit-lean-corpus.sh --check
tools/check-lean-conformance.sh --imports-only
tools/check-rust-witnesses.sh target/ertp-law129-final/law129-witnesses.txt
make check-docs
```
