# ertp-law129-20261217

**Evidence locality.** `local-devnet`

## Scope

The complete ERTP delivery for issue #758 on the fresh-genesis contract: issuer-local
Rholang state for the generic nat/set/copyBag kits, the amended Law 129 total
amount algebra with the checked-interface bridge, payment authenticity and aggregate
capacity bounds (cardinality modelled; production-only 16 KiB encoded-byte bound tested at
the 16,384/16,385 amount and combined-aggregate boundaries, with Set residual absence and no
CopyBag residual-count claim), the emitted `ertp` conformance corpus
(12 amount rows and 12 lifecycle rows), the public REV bearer path, a sibling-block
merge of independent purse deposits, success-and-state-asserting phlo measurements,
an overlay retained-byte subtotal and a committed-state spent-payment authenticity
check, and a real-validator deploy that mints, splits and deposits through
`rho:rchain:ertp`. The question is whether the emitted corpus, the Lean register and
the production-path tests agree on the commit pinned below.

## Provenance

| | |
|---|---|
| gate | `ERTP-LAW129` |
| source | `537a5dfa3ace4761a0ea56dd6043e098ef2c114c` |
| binary | `110ca039f1487b1a6dfbcfc57a53a9e8323faf502c79871080d6ee1f903eb180` |
| run | local run; no CI run URL is claimed at packaging |
| reference | local `cargo test`, Lean emission, witness census and docs checks listed below |
| packaged | `2026-12-17T17:45:00+00:00` |
| verdict | **PASS** |

Every file listed in `manifest.json` is hashed in `SHA256SUMS.json`. **`execution_proven` is
false**: the digests prove the bytes are the bytes, not that the run happened or that its verdict is
sound.

## Result

- `raw/ertp_contract.log`: 31 passed, including `an_issuer_capacity_enforces_the_exact_aggregate_byte_bound`
  (16,384-byte Set/CopyBag accepted; 16,385-byte amounts refused before payment construction;
  exact 16,385-byte combined aggregates refused with `got 16385` for both Set and CopyBag after a
  disjoint part below the bound was accepted; the accepted payment burns back to its exact original
  labels/counts; the Set post-burn re-mint shows the refused element was not recorded; no CopyBag
  residual-count claim is made), `a_spent_payment_remains_authentic_in_committed_state`,
  both corpus consumers, fabricated-payment tests, cardinality tests and phlo baselines.
- `raw/ertp_node.log`: 1 passed. A real standalone validator boots the blessed genesis, accepts a
  signed deploy that reaches `rho:rchain:ertp`, mints 5, splits it into 2 and 3, deposits the
  2-child and observes balance 2; the node produces block 1.
- `raw/system_processes.log`: 36 passed. `raw/native_state.log`: 110 passed, including the
  authenticity and overlay-retention tests.
- `raw/protocol_corpus.log`: 1 passed, including the protocol catalog row probing
  `rho:rchain:ertp:ledger` through `revBrand` with a `(bool, name)` reply.
- `raw/rust_witnesses.log`: all 23 Rust witnesses named by Law 129 ran and passed, with no
  zero-match witness. The run used `spec/audit/evidence/ertp-law129-20261217/raw/law129-witnesses.txt`,
  which can be regenerated from `spec/laws.tsv` by the `awk` command in the runbook.
- `raw/retention.log`: `ertp-auth-retention-overlay keys=3 bytes=104 brand_leaf=38 payment_leaf=33`.
  This is a **raw in-memory overlay subtotal** (not a persisted-trie enumeration) for one brand and
  two payments; an authenticity query and idempotent re-registration change neither. The committed
  spent-payment test verifies that the payment is spent and its registry leaf remains readable from
  the runtime native store.
- `raw/phlo.log`: measured deploy costs (phlo) after asserting each operation's success reply and
  post-state: kit 72,680; mint 115,496; deposit 142,874; withdraw 184,652; REV fund 56,673;
  REV redeem 61,919; REV withdraw 81,907; REV split 129,725.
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
a byte-level Lean proof. The 16 KiB encoded-byte aggregate bound is production-only and pinned by a
contract boundary test, not a Lean witness; that test's CopyBag re-mint is not a residual-count
claim. The phlo baseline is an operation-cost and
state-growth proxy, not a trie storage-node count; registry retention is a raw in-memory overlay
subtotal, with a separate committed-state authenticity check. The independent-invention exchange
requested in #758 is not claimed by this pack. The implementation is **fresh-genesis only**: an
old-genesis chain retains its old committed ERTP contract, and no migration/compatibility path is
provided or claimed. The Lean register's Coq cross-check is an environment check outside this pack;
no mainnet or fork claim is made. No chain has run the removed `PREFIX_ERTP` prefix.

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
tools/check-rust-witnesses.sh spec/audit/evidence/ertp-law129-20261217/raw/law129-witnesses.txt
make check-docs
```

To regenerate the witness list from the pinned register:

```sh
awk -F'\t' '$1==129 {print $14}' spec/laws.tsv | tr ',' '\n' \
  | sed 's/^ *//;s/ *$//' | grep -v '^$' \
  > /tmp/law129-witnesses.txt
```
