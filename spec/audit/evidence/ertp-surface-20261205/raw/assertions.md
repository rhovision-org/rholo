# Assertions — ERTP surface, 2026-12-05

Each row names the claim, the test that asserts it, and the raw log it is read from. A row with no
log reference is **not** claimed by this pack. The evidence locality is `local-devnet`; one host,
one debug build.

## Native ledger (source `87103a28f17…`)

| Claim | Test | Log |
|---|---|---|
| A brand records its asset kind; a different kind is refused | `a_brand_records_its_asset_kind_and_an_incompatible_kind_is_refused` | `ledger_unit.log` |
| A brand's authority is the one that registered it; a second authority is refused | `a_brand_belongs_to_the_issuer_that_registered_it` | `ledger_unit.log` |
| A set amount refuses a name/URI/nested collection and the element bound | `a_set_amount_refuses_a_name_or_a_nested_collection` | `ledger_unit.log` |
| A set deposit is union; a withdraw requires a subset; a missing element is refused | `a_set_deposit_unions_and_a_withdraw_requires_a_subset` | `ledger_unit.log` |
| An unknown brand is refused by `makePurse`; a set purse is empty | `a_set_purse_is_empty_and_an_unknown_brand_is_refused` | `ledger_unit.log` |
| Burn consumes a payment; the live total drops; authority is required | `a_burn_consumes_a_payment_and_drops_the_live_total` | `ledger_unit.log` |
| A set brand's total is the union of live holdings; the nat total refuses it | `the_set_total_is_the_union_of_live_holdings` | `ledger_unit.log` |
| The nat and REV tests are unchanged | the 9 pre-existing `ertp_tests` rows, including `rev_supply_is_conserved_and_the_float_is_backed` | `ledger_unit.log` |

## Dispatcher (source `87103a28f17…`)

| Claim | Test | Log |
|---|---|---|
| `makeKit` accepts a kind; set mint/deposit/burn/`isLive` and `setUnion`/`setSubset` work | `the_ertp_ledger_round_trips_a_set_brand_through_its_algebra` | `ledger_unit.log` |
| An unsupported kind is a named refusal before a name is drawn | `the_ertp_ledger_refuses_an_unsupported_asset_kind` | `ledger_unit.log` |
| A set write is priced by its payload, not the nat-era flat 512 | `the_ertp_ledger_prices_a_set_write_by_its_payload` | `ledger_unit.log` |
| The pre-existing kit/purse/mint/deposit/charge/name tests are unchanged | `the_ertp_ledger_mints_a_kit_and_consumes_a_payment_exactly_once`, `the_ertp_ledger_charges_the_leaf_it_writes`, `the_ertp_ledger_refuses_bytes_where_a_name_is_expected` | `ledger_unit.log` |

## Object API (source `87103a28f17…`)

| Claim | Test | Log |
|---|---|---|
| `makeIssuerKit(name, kind)` works; `getAllegedName`/`getAssetKind` answer; `getIssuer` is the kit's issuer; `getAllegedBrand` is the kit's brand; the facet's `receive` deposits | `a_named_kit_answers_its_name_kind_issuer_brand_and_receive_facet` | `ertp_contract.log` |
| `copyBag` is refused by name | `an_unsupported_asset_kind_is_refused_by_name` | `ertp_contract.log` |
| Set `add` is union/idempotent, `subtract` a subset difference, `isGTE` the subset order, `min` refuses incomparable sets | `a_set_kit_adds_subtracts_compares_and_refuses_an_incomparable_minimum` | `ertp_contract.log` |
| A set purse deposits/withdraws; `isLive` follows the ledger; balances are `(brand, set)` | `a_set_purse_deposits_withdraws_and_reports_a_consumed_payment` | `ertp_contract.log` |
| Burn checks an optional expected amount, consumes, and a second burn is refused | `an_issuer_burns_a_payment_and_is_live_follows_the_ledger` | `ertp_contract.log` |
| The twelve pre-existing nat/REV contract tests are unchanged | `a_kit_makes_a_brand_a_mint_and_an_issuer` … `rev_vault_deposit_is_still_refused_with_the_same_message` | `ertp_contract.log` |

## CapTP regression (source `87103a28f17…`)

| Claim | Test | Log |
|---|---|---|
| The nat path still crosses: a peer holds an issuer and calls it, passes a capability back, and sends an amount | `a_captp_peer_holds_an_ertp_issuer_and_calls_it`, `a_captp_peer_passes_a_capability_back_as_an_argument`, `a_captp_peer_sends_an_amount_and_the_contract_reads_it` | `ocapn_nat_regression.log` |
| The rest of the listener suite is unchanged (12 passed) | the other nine tests in `node/tests/ocapn_listener.rs` | `ocapn_nat_regression.log` |

## Not in this pack

- The Lean amount law (Law 129) is built and checked by the Lean gate, not by this drill; it is
  `provedModel`, and its `rustWitness` entries are the tests above.
- Set amounts over CapTP are not claimed: `ocapn/src/par_value.rs` refuses `ESet`.
- No multi-host, production-timing, TLS, mainnet or fork claim.
