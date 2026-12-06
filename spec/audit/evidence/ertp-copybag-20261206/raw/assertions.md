# ERTP copyBag — assertion map

Gate `ERTP-COPYBAG-SUBSET`; source `0fd203ea9942510e3831e39853f9544f90d68cba`; binary
`090220a2fddf0fbe735f2ace81750a0a037f0b8e82401e757c1fe0e0da46b8b8`.

| Claim | Witness |
|---|---|
| `copyBag` is a registered kind (tag 2) and a different kind is refused | `ledger_unit.log`: `a_brand_records_its_asset_kind_and_an_incompatible_kind_is_refused`, `a_copybag_deposit_adds_counts_and_a_withdraw_requires_them` |
| A bag is a canonical map; zero counts are normalised away; a non-canonical leaf and duplicate canonical labels are refused | `ledger_unit.log`: `a_copybag_leaf_round_trips_and_a_non_canonical_leaf_is_refused`, `a_copybag_with_duplicate_canonical_labels_is_refused`, `a_copybag_amount_refuses_a_bad_label_a_bad_count_and_the_bounds` |
| Deposit adds counts, withdraw requires every count, and a refused withdraw writes nothing | `ledger_unit.log`: `a_copybag_deposit_adds_counts_and_a_withdraw_requires_them` |
| The live total is the pointwise sum; `ertp_total_value` refuses a bag brand | `ledger_unit.log`: `the_copybag_total_is_the_sum_of_live_holdings` |
| Count overflow is refused | `ledger_unit.log`: `a_copybag_count_overflow_is_refused` |
| The dispatcher round-trips the bag algebra and prices a bag write by its payload; a malformed bag is a named refusal | `ledger_unit.log`: `the_ertp_ledger_round_trips_a_copybag_brand_through_its_algebra`, `the_ertp_ledger_prices_a_copybag_write_by_its_payload`, `the_ertp_ledger_refuses_a_bad_copybag_amount` |
| `copySet` is still refused by name | `ledger_unit.log`: `the_ertp_ledger_refuses_an_unsupported_asset_kind`; `ertp_contract.log`: `an_unsupported_asset_kind_is_refused_by_name` |
| `makeIssuerKit(name, "copyBag")` answers kind, name and a math capability | `ertp_contract.log`: `a_copybag_kit_answers_its_kind_name_and_math` |
| Counts add (not idempotently), subtraction requires every count and inverts addition (`(x + y) - y = x`), `isGTE` is pointwise, comparable `min`/`max` agree, incomparable bags refuse | `ertp_contract.log`: `a_copybag_kit_adds_counts_subtracts_and_refuses_an_incomparable_minimum` |
| A bag purse deposits and withdraws counts, a consumed payment is not live, and the balance is `(brand, map)` | `ertp_contract.log`: `a_copybag_purse_deposits_withdraws_and_reports_a_consumed_payment` |
| A string-labelled bag-shaped map crosses CapTP as a Syrup `Struct`, not a tagged record; a non-string map key is refused | `ocapn_value_map.log`: `a_copybag_shaped_map_crosses_as_a_struct_not_a_tagged_record`, `a_non_string_map_key_is_refused` |
| The nat path over the CapTP bridge is unchanged | `ocapn_nat_regression.log`: all 12 tests |
| Every arm passed in one run | `result.txt` = `PASS`; `run.log` has `PASS` for all four arms |
