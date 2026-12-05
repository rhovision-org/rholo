# Decision record: ERTP interop, nat + set asset kinds (#735)

**Status: implemented on the `feat/735-ertp-surface` branch; the consensus-visible parts are
pre-mainnet.** This record answers
[rhovision-org/rholo#735](https://github.com/rhovision-org/rholo/issues/735), dckc's ERTP interop
request split from #249/#713. It records the decisions issue #735 made necessary; it does not claim
Agoric parity, and it does not tick any Part B criterion.

## Why this record exists

The #249 ERTP implementation held one asset kind (`nat`, a `NonNegI64`) and one amount value shape.
#735's gist documents a working JS client that adapted `rho:rchain:ertp` to `@agoric/ertp` and the
places it had to translate or could not: `makeIssuerKit` took no name or kind, the brand was a bare
name, the issuer/mint/purse lacked the Agoric accessors, set/copySet/copyBag were unsupported, and
`displayInfo` had no home. The request also says `displayInfo` on the brand is a design wart not to
perpetuate (Agoric #10235). This record fixes the choices the implementation made in response.

## Decisions

1. **Two asset kinds, `nat` and `set`; everything else is refused by name.** A brand's kind is fixed
   at registration and stored in the native `PREFIX_ERTP` brand leaf (`0x01 ‖ kind ‖ len ‖
   authority`). A second registration with a different kind is refused. `copySet` and `copyBag` are
   refused at the object API and the ledger with a named reason, not silently treated as `nat` or
   `set`.
2. **A set amount is a canonical `ParSet` of ground scalars.** Elements are `Int`, `String`, `Boolean`
   or `ByteArray`; names, deployIds, bundles, URIs and nested collections are refused. `par_set`
   supplies the only canonical order, the bounds are 256 elements / 1 KiB each / 16 KiB payload, and
   a holding leaf whose set is not canonical is refused rather than read. A set's `add` is union,
   `subtract` is a subset difference, `isGTE` is the subset order, and `min`/`max` refuse two
   incomparable sets.
3. **The brand stays a bare unforgeable name; metadata lives on the issuer.** A brand facet would
   turn `(brand, value)` into a capability-carrying pair, break the `aBrand == brand` check that
   `internalValue` and the amount algebra depend on, break `ertp_name`'s `GPrivate` gate, and change
   the kit arity the CapTP bridge exports. The issuer answers `getAllegedName`, `getAssetKind`,
   `isLive` and `burn`; the mint answers `getIssuer`; the purse answers `getAllegedBrand`. An
   Agoric-shaped client synthesizes the `Brand` wrapper from the name plus the issuer.
4. **`displayInfo` is not stored, returned, or accepted as brand state.** The alleged name and the
   asset kind are the only metadata on chain. Display metadata is an off-chain/UI concern, and the
   brand is structurally incapable of carrying it.
5. **Balance shapes follow the kind.** A `nat` balance remains the bare `Int` the original API
   replied; a `set` balance is `(brand, set)`. `issuer.getAssetKind` tells a client which to expect.
   This keeps every existing nat caller and the CapTP nat path unchanged.
6. **`makeIssuerKit` has three forms:** the legacy no-argument form (nat, no name), `(name)` (nat),
   and `(name, kind)`. Success is the existing `(brand, mint, issuer)` tuple; the new forms may fail
   with `(false, reason)` for a refused kind or a non-string name. The legacy form cannot fail.
7. **`makePurse` now requires a registered brand.** The brand's kind is what says whether the empty
   amount is `0` or `{}`; a purse of an unknown brand has no algebra to belong to. Every real purse
   comes from a registered kit or REV, and REV's `revBrand` registers before a purse is made.
8. **REV is unchanged:** nat, no mint, no burn, its authority stays native-only, and
   `revFund`/`revRedeem`/`revWithdraw` are untouched.

## Consequences

- **Consensus-visible but pre-mainnet.** The `PREFIX_ERTP` brand and holding leaf formats change and
  the genesis ERTP contract content changes. No chain has run `PREFIX_ERTP` and no genesis post-state
  hash is pinned, so there is no migration; the format is recorded in `spec/GENESIS.md` and here.
- **Set amounts do not cross the CapTP bridge.** `ocapn/src/par_value.rs` refuses `ESet` because
  Syrup has no set and a list would lose order-insensitivity. Nat amounts and every new accessor
  call cross unchanged. Set amounts are HTTP/Rholang-only until a tagged `rho:set` counterpart and
  its law/corpus are added; that is a separate change and is not claimed.
- **Amounts remain `NonNegI64`-bounded.** This is still a deliberate cut against arbitrary-precision
  `NAT`; `amountMath` refuses a sum the ledger could not hold. The Lean law models unbounded `Nat`
  and says the bound is Rust-only.
- **The law is `provedModel`, not `provedTied`.** `Rchain/Amount.lean` proves the algebra over a
  model; the tie is the `rustWitness` map (the set algebra, deposit/withdraw/burn and the
  incomparable-minimum refusal in `casper/tests/ertp.rs`, and the native ledger's set tests), not a
  conformance corpus. The note lists what the model does not reach.
- **What is not delivered:** `copySet`/`copyBag`, arbitrary-precision NAT, brand facets,
  `displayInfo`, notifiers, recovery sets, `recoverAll`, subscription/join, child-grant delegation,
  owner rotation, and CapTP set amounts.
