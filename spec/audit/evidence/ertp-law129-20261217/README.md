# ertp-law129-20261217

**Evidence locality.** `local-devnet`

## Scope

The complete ERTP delivery for issue #758 on the fresh-genesis contract: issuer-local
Rholang state for the generic nat/set/copyBag kits, the amended Law 129 total
amount algebra with the checked-interface bridge, payment authenticity and aggregate
capacity bounds (cardinality modelled, 16 KiB encoded-byte bound production-tested),
the emitted `ertp` conformance corpus (12 amount rows and 12 lifecycle rows), the
public REV bearer path, a sibling-block merge of independent purse deposits,
success-and-state-asserting phlo measurements, registry retention measurement and a
real-validator deploy that mints, splits and deposits through `rho:rchain:ertp`. The
question is whether the emitted corpus, the Lean register and the production-path
tests agree on the commit pinned below.

## Provenance

| | |
|---|---|
| gate | `ERTP-LAW129` |
| source | `1093514e4c6f78cc3a227b9a7fa977cd7a66f7d0` |
| binary | `bf87bc6947662f0a92c9d1fd4072df6569a14d86e82423135ea7abee66706f01` |
| run | local run; no CI run URL is claimed at packaging |
| reference | local `cargo test`, Lean emission, witness census and docs checks listed below |
| packaged | `2026-12-17T17:05:00+00:00` |
| verdict | **PASS** |

Every file listed in `manifest.json` is hashed in `SHA256SUMS.json`. **`execution_proven` is
false**: the digests prove the bytes are the bytes, not that the run happened or that its verdict is
sound.

## Result

- `raw/ertp_contract.log`: 30 passed, including the aggregate byte-bound refusal with prior
  issuance preserved (`an_issuer_capacity_refuses_the_aggregate_byte_bound_and_keeps_issuance`),
  both corpus consumers, fabricated-payment/REV-brand tests, aggregate cardinality and phlo
  baselines.
- `raw/ertp_node.log`: 1 passed. A real standalone validator boots the blessed genesis, accepts a
  signed deploy that reaches `rho:rchain:ertp`, mints 5, splits it into 2 and 3, deposits the
  2-child and observes balance 2; the node produces block 1.
- `raw/system_processes.log`: 36 passed. `raw/native_state.log`: 110 passed, including the
  authenticity and registry-retention tests.
- `raw/protocol_corpus.log`: 1 passed, including the protocol catalog row probing
  `rho:rchain:ertp:ledger` through `revBrand` with a `(bool, name)` reply.
- `raw/rust_witnesses.log`: all 22 Rust witnesses named by Law 129 ran and passed, with no
  zero-match witness (`raw/law129-witnesses.txt`).
- `raw/retention.log`: `ertp-auth-retention keys=3 bytes=104 brand_leaf=38 payment_leaf=33` for a
  brand + two registered payments, with an authenticity query and idempotent re-registration
  changing neither keys nor bytes. The registry is append-only; no retirement operation exists.
- `raw/phlo.log`: measured deploy costs (phlo) after asserting each operation's success reply and
  post-state: kit 72,663; mint 115,462; deposit 142,840; withdraw 184,601; REV fund 56,673;
  REV redeem 61,919; REV withdraw 81,890; REV split 129,674.
- `raw/laws_build.log`: `lake build Rchain.LawsMain` reports the register consistent at 129 laws
  and 189 entries, 2,163 declarations, 0 on `native_decide`.
- `raw/laws_emit.log` and `raw/corpus_emit.log`: the committed register and all emitted corpora,
  including `spec/conformance/ertp.tsv` (24 rows), match their Lean definitions.
  `raw/imports.log`: `Rchain.lean` imports the library modules. `raw/docs_check.log`:
  `make check-docs` passes. `raw/build_rnode.log` records the binary build pinned above.

## What this does not establish

A finite local witness, not a universal safety theorem or a multi-validator network claim. One
host, one debug build, no production timing. The model abstracts capability bytes, gas, reducer
dispatch, canonical `ParSet`/`ParMap` wire encodings and durable cross-block operation receipts;
the canonicaliser and production contract are exercised by the corpus and production tests, not by
a byte-level Lean proof. The 16 KiB encoded-byte aggregate bound is production-only and its
boundary test is against the contract, not a Lean witness. The phlo baseline is an operation-cost
and state-growth proxy, not a trie storage-node count; registry retention is measured separately
in `raw/retention.log`. The independent-invention exchange requested in #758 is not claimed by
this pack. The implementation is **fresh-genesis only**: an old-genesis chain retains its old
committed ERTP contract, and no migration/compatibility path is provided or claimed. The Lean
register's Coq cross-check is an environment check outside this pack; no mainnet or fork claim is
made. No chain has run the removed `PREFIX_ERTP` prefix.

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
tools/check-rust-witnesses.sh target/ertp-law129-final/law129-witnesses.txt
make check-docs
```
