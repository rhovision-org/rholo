# ERTP copyBag surface witness (2026-12-06)

**Issue:** [#735](https://github.com/rhovision-org/rholo/issues/735), the follow-up to PR #738.
**Gate:** `ERTP-COPYBAG-SUBSET`.
**Evidence:** `spec/audit/evidence/ertp-copybag-20261206/`.
**Source:** `0fd203ea9942510e3831e39853f9544f90d68cba`; binary `target/debug/rnode`
`090220a2fddf0fbe735f2ace81750a0a037f0b8e82401e757c1fe0e0da46b8b8`.

## Run

Local, one host, debug build, one test process at a time. Reproduce with
`tools/ertp-copybag-drill.sh`; it writes `target/ertp-copybag/` and exits non-zero on any arm
failure.

```sh
cargo test -p rchain-rholang --lib ertp -- --test-threads=1 --nocapture
cargo test -p rchain-casper --test ertp -- --test-threads=1 --nocapture
cargo test -p rchain-ocapn par_value -- --test-threads=1 --nocapture
cargo test -p rchain-node --test ocapn_listener -- --test-threads=1 --nocapture
```

The Lean law is built separately: `cd spec && lake build Rchain.LawsMain` (129 laws, 189 entries on
this source, with `copyBag_subtract_add` and `copyBag_add_not_idempotent` in the register). The full
`make check-lean-spec` is delegated to CI for the PR; this pack does not re-run it.

## Topology

The ledger and object-API arms are **in-process**: `rchain-rholang`'s unit tests drive
`NativeSystemState` and the dispatcher directly, `casper/tests/ertp.rs` plays the contract through
`compute_genesis`/`compute_state` and reads every observation out of the block path, and the
`ocapn/src/par_value.rs` unit test is a pure value translation. No node is started for those.

The CapTP regression boots real nodes through the shared heavyweight harness, one test process at a
time; it exists to prove the nat path (and the legacy no-argument kit) still crosses after the kind
was added, and to pin the map-shape non-claim for a copy-bag value.

## What was run

| Clause | Test |
| --- | --- |
| `copyBag` is a registered kind (tag 2); a different kind is refused | `native_state::ertp_tests::a_brand_records_its_asset_kind_and_an_incompatible_kind_is_refused`, `a_copybag_deposit_adds_counts_and_a_withdraw_requires_them` |
| A bag is a canonical map; a non-canonical leaf is refused | `a_copybag_leaf_round_trips_and_a_non_canonical_leaf_is_refused` |
| Two raw keys that canonicalise to one label are refused | `a_copybag_with_duplicate_canonical_labels_is_refused` |
| Bad labels/counts and the label/size bounds are refused; zero is normalised away | `a_copybag_amount_refuses_a_bad_label_a_bad_count_and_the_bounds` |
| Counts add on deposit; withdraw requires every count and a refusal writes nothing | `a_copybag_deposit_adds_counts_and_a_withdraw_requires_them` |
| The live total is the pointwise sum; a bag brand refuses the nat total | `the_copybag_total_is_the_sum_of_live_holdings` |
| Count overflow is refused | `a_copybag_count_overflow_is_refused` |
| The dispatcher round-trips the bag algebra | `system_processes::tests::the_ertp_ledger_round_trips_a_copybag_brand_through_its_algebra` |
| A malformed bag is a named refusal | `the_ertp_ledger_refuses_a_bad_copybag_amount` |
| A bag write is priced by its payload | `the_ertp_ledger_prices_a_copybag_write_by_its_payload` |
| `copySet` is still refused by name | `the_ertp_ledger_refuses_an_unsupported_asset_kind`; `casper/tests/ertp.rs::an_unsupported_asset_kind_is_refused_by_name` |
| `makeIssuerKit(name, "copyBag")` answers kind, name and math | `casper/tests/ertp.rs::a_copybag_kit_answers_its_kind_name_and_math` |
| Counts add (not idempotently); subtraction inverts addition; comparable min/max; incomparable refusal | `a_copybag_kit_adds_counts_subtracts_and_refuses_an_incomparable_minimum` |
| Bag purse deposit/withdraw and `isLive`; balance is `(brand, map)` | `a_copybag_purse_deposits_withdraws_and_reports_a_consumed_payment` |
| A string-labelled bag-shaped map crosses as a `Struct`, not a tagged record; non-string keys are refused | `par_value::tests::a_copybag_shaped_map_crosses_as_a_struct_not_a_tagged_record`, `a_non_string_map_key_is_refused` |
| The nat path over CapTP is unchanged | `node/tests/ocapn_listener.rs` (all 12) |

## Findings while building the witness

1. **An amount binding captures the whole amount, not its value.** A test that matched
   `(true, s)` on an `add` reply and then passed `(brand, s)` built `(brand, (brand, map))`; the
   ledger refused it as `"ertp expects a map amount"`. The operand is `s` itself. This is a client
   shape hazard, not a ledger defect, and the fixed test is the witness.
2. **A malformed bag is a deploy error, like a malformed set.** `bagCanonical`/`bagAdd` and the
   ledger's amount parser canonicalise through `ertp_bag`, which errors; only the algebra's own
   refusals (an insufficient count, an incomparable pair) are `(false, reason)` values. The
   boundary was chosen to match the set kind rather than inventing a second contract semantics.
3. **Canonical-map ingress needs a duplicate check after sorting.** `par_map` deduplicates raw keys
   last-write-wins, but two keys that canonicalise to one label (for example a set written in two
   orders) survive it. Construction sorts by canonical key and refuses adjacent equal labels; a
   stored leaf is byte-identical to its canonical re-encoding.
4. **Zero counts are normalised away at ingress and refused at decode.** A stored zero would be a
   second representation of the empty bag, so the leaf format admits only positive counts.
5. **Finsupp definitions in Lean need `noncomputable` here.** `Value.add`/`Value.subtract` (and the
   `Amount` operations over them) generated IR references to `Finsupp.instAdd`/`Finsupp.tsub` that
   this build could not resolve; marking the specification functions `noncomputable` is honest for
   a model that is not an executable.
6. **A local theorem shadows the order lemma.** Inside `namespace Amount`, `le_antisymm`,
   `le_trans`, `add_comm` and `add_assoc` name the law's own theorems; the Finsupp proofs must use
   `_root_.le_antisymm`, `_root_.le_trans`, `_root_.add_comm` and `_root_.add_assoc`.
7. **The CapTP value map has no typed copy-bag shape.** A string-labelled bag is an ordinary Syrup
   `Struct`; a non-string label is refused. The bridge cannot infer a bag from a map because it
   cannot see the brand kind, so the peer learns the kind from `getAssetKind` and translates. The
   unit test pins the `Struct` and the module doc states the non-claim.
8. **One drill attempt hit `genesis never appeared` in the CapTP arm.** The same test passed alone
   at the same source and the full rerun passed; classified as an environment/startup flake, not a
   FAIL (a fail is a contradiction). The packed run is the green rerun.

## Non-claims

One host, one debug build, one run. No production timing, multi-host, TLS or public-testnet claim.
No typed copyBag wire form crosses CapTP; string labels cross as ordinary maps and non-string labels
are refused. Set amounts still do not cross; `copySet`, arbitrary-precision NAT, brand facets,
`displayInfo`, notifiers, recovery sets and `recoverAll` are not delivered. The Lean law (129) is
`provedModel`, not `provedTied`; the pack does not re-run the Lean gate. The `PREFIX_ERTP` kind tag
and the genesis ERTP content are consensus-visible but pre-mainnet, recorded in `spec/GENESIS.md`
and `docs/src/contributor/decision-record-735.md`; this run makes no mainnet or fork claim.
