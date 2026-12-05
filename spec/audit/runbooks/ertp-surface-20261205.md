# ERTP nat + set surface witness (2026-12-05)

**Issue:** [#735](https://github.com/rhovision-org/rholo/issues/735).
**Gate:** `ERTP-SURFACE-SUBSET`.
**Evidence:** `spec/audit/evidence/ertp-surface-20261205/`.
**Source:** `87103a28f174ec5a235b933a8f277caf210a5286`; binary `target/debug/rnode`
`1dbd45bd57f5323ffc87af06a1f64b9402749d57a450a1ea4081e1197232679b`.

## Run

Local, one host, debug build, one test process at a time. Reproduce with
`tools/ertp-surface-drill.sh`; it writes `target/ertp-surface/` and exits non-zero on any arm
failure.

```sh
cargo test -p rchain-rholang --lib ertp -- --test-threads=1 --nocapture
cargo test -p rchain-casper --test ertp -- --test-threads=1 --nocapture
cargo test -p rchain-node --test ocapn_listener -- --test-threads=1 --nocapture
```

The Lean law is built separately: `cd spec && lake build Rchain.LawsMain` (129 laws, 189 entries on
this source). The full `make check-lean-spec` is delegated to CI for the PR, as the author requested;
this pack does not re-run it.

## Topology

The ledger and object-API arms are **in-process**: `rchain-rholang`'s unit tests drive
`NativeSystemState` and the dispatcher directly, and `casper/tests/ertp.rs` plays the contract
through `compute_genesis`/`compute_state` and reads every observation out of the block path. No node
is started.

The CapTP regression boots real nodes through the shared heavyweight harness, one test process at a
time; it exists to prove the nat path (and the legacy no-argument kit) still crosses after the
surface changed. Set amounts do not cross, so that path has no bridge arm.

## What was run

| Clause | Test |
| --- | --- |
| A brand records its kind; a different kind is refused | `native_state::ertp_tests::a_brand_records_its_asset_kind_and_an_incompatible_kind_is_refused` |
| A set amount is canonical; names/nested collections and the element bound are refused | `a_set_amount_refuses_a_name_or_a_nested_collection` |
| Set deposit is union; withdraw requires a subset; a missing element is refused | `a_set_deposit_unions_and_a_withdraw_requires_a_subset` |
| An unknown brand is refused by `makePurse`; a set purse is empty | `a_set_purse_is_empty_and_an_unknown_brand_is_refused` |
| Burn consumes a payment, drops the live total and requires the authority | `a_burn_consumes_a_payment_and_drops_the_live_total` |
| A set total is the union of live holdings; the nat total refuses it | `the_set_total_is_the_union_of_live_holdings` |
| `makeKit(kind, ret)` and the set algebra through the dispatcher | `system_processes::tests::the_ertp_ledger_round_trips_a_set_brand_through_its_algebra` |
| An unsupported kind is a named refusal before a name is drawn | `the_ertp_ledger_refuses_an_unsupported_asset_kind` |
| A set write is priced by its payload | `the_ertp_ledger_prices_a_set_write_by_its_payload` |
| `makeIssuerKit(name, kind)`, the accessors, `getIssuer` identity and `receive` | `casper/tests/ertp.rs::a_named_kit_answers_its_name_kind_issuer_brand_and_receive_facet` |
| `copyBag` is refused by name | `an_unsupported_asset_kind_is_refused_by_name` |
| Set add/subtract/isGTE/min, including incomparable sets | `a_set_kit_adds_subtracts_compares_and_refuses_an_incomparable_minimum` |
| Set purse deposit/withdraw and `isLive` | `a_set_purse_deposits_withdraws_and_reports_a_consumed_payment` |
| Burn with a wrong and a right expected amount; second burn refused | `an_issuer_burns_a_payment_and_is_live_follows_the_ledger` |
| The twelve pre-existing nat/REV tests are unchanged | `casper/tests/ertp.rs` (all) |
| The nat path over CapTP is unchanged | `node/tests/ocapn_listener.rs` (all 12) |

## Findings while building the witness

1. **Contract value parameters need `@` in the helper contracts too.** `internalKit(name, kind,
   ret)` bound `kind` as a name; the normalizer refused the term with "Name variable: kind ... used
   in process context". The contract is `internalKit(@name, @kind, ret)`.
2. **`mint.getIssuer` initially answered a second handle.** `bundle+{*kitIssuer}` is the contract
   *name*, not the issuer's `bundle+{*this}` that the kit returns. The kit now builds the issuer
   first and passes its bundle into the mint, so `getIssuer` answers identity.
3. **A set is not comparable with `==`.** `ParSet` order is not canonical on its own; every ingress,
   store comparison and `isEqual` goes through `par_set`/`setEqual`, and a non-canonical leaf is
   refused. The amount tests that compare sets use the contract's `isEqual`, not structural equality.
4. **`makePurse` needs a registered brand.** The kind decides whether the empty amount is `0` or
   `{}`; an unknown brand now gets `(false, "unknown brand")` instead of a zero holding. Every real
   purse comes from a registered kit or REV, and REV registers before a purse is made.
5. **`Holding` is no longer `Copy`.** The amount is an enum with a set payload; the native tests and
   the deposit/withdraw paths were updated to clone the amount where it is reused.
6. **A flat 512 undercharged a set write.** The dispatcher now prices `mint`/`withdraw`/`burn` by the
   encoded amount argument and a set `deposit` by the set bound (the amount is in the payment's
   holding, not the arguments). `the_ertp_ledger_prices_a_set_write_by_its_payload` measures the
   difference; the C301 leaf-charge test still passes.
7. **`burn`'s expected amount is a raw value, not an `(brand, value)` tuple.** The contract reads it
   through the kind-aware `internalValue` and passes the value; the ledger parses it per kind.

## Non-claims

One host, one debug build, one run. No production timing, multi-host, TLS or public-testnet claim.
Set amounts do not cross CapTP; `copySet`/`copyBag`, arbitrary-precision NAT, brand facets,
`displayInfo`, notifiers, recovery sets and `recoverAll` are not delivered. The Lean law (129) is
`provedModel`, not `provedTied`; the pack does not re-run the Lean gate. The `PREFIX_ERTP` leaf
format and the genesis ERTP content are consensus-visible but pre-mainnet, recorded in
`spec/GENESIS.md` and `docs/src/contributor/decision-record-735.md`; this run makes no mainnet or
fork claim.
