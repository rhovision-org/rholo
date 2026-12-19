# Decision record: ERTP interop, nat + set + copyBag asset kinds (#735)

**Status: implemented on `feat/735-ertp-surface` (`682bd5f0`), extended with `copyBag` on
`feat/735-ertp-copybag`, and amended (set addition) on `fix/735-set-disjoint-union`; the
consensus-visible parts are pre-mainnet.** This record answers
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

1. **The first slice added `nat` and `set`; `copySet` and the other Agoric kinds were refused by
   name.** A brand's kind is fixed at registration and stored in the native `PREFIX_ERTP` brand leaf
   (`0x01 ‖ kind ‖ len ‖ authority`). A second registration with a different kind is refused. The
   `copyBag` follow-up below adds the third kind; `copySet` remains refused at the object API and the
   ledger with a named reason, never silently treated as another kind.
2. **A set amount is a canonical `ParSet` of ground scalars.** Elements are `Int`, `String`, `Boolean`
   or `ByteArray`; names, deployIds, bundles, URIs and nested collections are refused. `par_set`
   supplies the only canonical order, the bounds are 256 elements / 1 KiB each / 16 KiB payload, and
   a holding leaf whose set is not canonical is refused rather than read. A set's `add` is **disjoint
   union** (an overlap is refused; amended 2026-12-07, decision 12 below), `subtract` is a subset
   difference, `isGTE` is the subset order, and `min`/`max` refuse two incomparable sets.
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
   replied; a `set` balance is `(brand, set)` and a `copyBag` balance is `(brand, map)`.
   `issuer.getAssetKind` tells a client which to expect. This keeps every existing nat caller and
   the CapTP nat path unchanged.
6. **`makeIssuerKit` has three forms:** the legacy no-argument form (nat, no name), `(name)` (nat),
   and `(name, kind)`. Success is the existing `(brand, mint, issuer)` tuple; the new forms may fail
   with `(false, reason)` for a refused kind or a non-string name. The legacy form cannot fail.
7. **`makePurse` now requires a registered brand.** The brand's kind is what says whether the empty
   amount is `0`, `{}` or the empty map; a purse of an unknown brand has no algebra to belong to.
   Every real purse comes from a registered kit or REV, and REV's `revBrand` registers before a
   purse is made.
8. **REV is unchanged:** nat, no mint, no burn, its authority stays native-only, and
   `revFund`/`revRedeem`/`revWithdraw` are untouched.

## Follow-up: `copyBag` (2026-12-06)

dckc noted on #735 that set amounts do not obey the full `AmountMath` properties — set union loses
information, so `(x + y) - y = x` does not hold — and that `copyBag` is the best-practice non-nat
kind, with a Rholang map from Passable to Nat as a fine representation. Law 129 was already honest
about this (`set_subtract_add` is `(x ∪ y) \ y = x \ y`, and the note attributed the arbitrary-case
identity to copyBag), so this is an addition, not a proof repair.

9. **`copyBag` is the third asset kind; its value is a canonical map from a bounded ground label to
   a positive count.** `makeIssuerKit(name, "copyBag")` registers kind tag `2`; an amount is a
   Rholang map and is canonicalised with `par_map`. Labels are ground data — scalars or nested lists,
   tuples, sets and maps of them — bounded at 256 labels / 1 KiB per label / depth 64 / 16 KiB
   total; `GUri`, unforgeables, bundles, processes and remainders are refused, because an
   authority-bearing label is not an amount value. Counts are `Int`s, zero entries are normalised
   away, negative and non-`Int` counts are refused, and sums are `NonNegI64`-bounded.
10. **The bag algebra is the multiset algebra.** `add` sums counts, `subtract` requires every count
    and produces the difference, `isGTE` is the pointwise order, and `min`/`max` answer only when
    one bag dominates the other (two incomparable bags refuse rather than inventing a pointwise
    meet). Law 129 gains `copyBag_subtract_add` — the `(x + y) - y = x` identity Agoric's
    `amountProperties.test.js` exercises — and `copyBag_add_not_idempotent`, the witness that a bag
    adds multiplicities. `set` remains the membership kind and `copyBag` the counting kind; the set's
    addition was subsequently amended to disjoint union (decision 12).
11. **No typed copy-bag wire form is claimed.** A copy-bag is a map, so the CapTP bridge encodes a
    string-labelled bag as an ordinary Syrup `Struct` and refuses a non-string label under the
    existing map rule. The bridge cannot infer a bag from a map because it cannot see the brand kind;
    the peer learns the kind from `getAssetKind`. A tagged copyBag wire shape is a separate change.

## Follow-up: set addition is a disjoint union (2026-12-07)

dckc's [PR #752](https://github.com/rhovision-org/rholo/pull/752) argued that the `AmountMath`
properties should be independent of the value type and demonstrated two divergences. The set one was
real: plain union is not an Agoric `AmountMath` kind, because `(x + y) - y = x` fails and a set
cannot record that an element arrived twice. The fix stays inside the bounded surface:

12. **`setUnion` is disjoint union.** The native op, which the contract's set `add` already calls,
    refuses two sets that share an element with `(false, "the sets overlap: adding set amounts is a
    disjoint union")`. A deposit that would overlap the purse's balance is refused before the payment
    is consumed, so the payment stays live. Plain union remains only in `ertp_total_set`, the
    informational total over live holdings, which can be a lower bound on minted elements.
    `ERTP.rho` is unchanged — it already routed `add` to `setUnion` — so there is no genesis content
    change.
13. **Law 129 is amended in place.** `Value.add`'s set arm is guarded by `Disjoint`; set idempotence
    is replaced by `set_add_eq_some_union_iff_disjoint`, `set_add_overlap_refused`,
    `set_subtract_add_of_disjoint` and `set_add_self_eq_some_iff_empty`. The generic `AmountMath`
    class and 543-row corpus in #752 are declined as a second authority: the register stays the one
    home, and the status remains `provedModel` with rustWitness tests.
14. **Nat stays `NonNegI64`.** `checkedNatAdd` models the per-amount boundary — the sum fits `i64`
    or it is refused. There is no BigInt promotion and no aggregate mint-supply counter; the ledger
    does not claim that the sum of live holdings fits an `i64`, because every total is derived from
    live holdings.
15. **The element and label domains are unchanged.** Set elements and copyBag labels remain bounded
    ground data. Unforgeable or remotable elements (Zoe invitation amounts depend on them) are an
    explicit non-claim, not a silent gap.

## Consequences

- **Consensus-visible but pre-mainnet.** The `PREFIX_ERTP` brand and holding leaf formats change and
  the genesis ERTP contract content changes. No chain has run `PREFIX_ERTP` and no genesis post-state
  hash is pinned, so there is no migration; the format is recorded in `spec/GENESIS.md` and here.
- **Set amounts do not cross the CapTP bridge.** `ocapn/src/par_value.rs` refuses `ESet` because
  Syrup has no set and a list would lose order-insensitivity. Nat amounts and every new accessor
  call cross unchanged. Set amounts are HTTP/Rholang-only until a tagged `rho:set` counterpart and
  its law/corpus are added; that is a separate change and is not claimed.
- **Copy-bag amounts cross only as ordinary maps.** A string-labelled bag is a Syrup `Struct` under
  the map rule; a non-string label is refused. No tagged copyBag wire shape is claimed, and the
  bridge does not guess a kind it cannot see.
- **Amounts remain `NonNegI64`-bounded.** This is still a deliberate cut against arbitrary-precision
  `NAT`; `amountMath` refuses a sum the ledger could not hold. `checkedNatAdd` models the per-amount
  boundary in Lean; the aggregate supply bound is not modelled or enforced because the ledger has no
  mint counter.
- **The law is `provedModel`, not `provedTied`.** `Rchain/Amount.lean` proves the algebra over a
  model; the tie is the `rustWitness` map (the nat/set/copyBag algebra, deposit/withdraw/burn and
  the incomparable-minimum refusal in `casper/tests/ertp.rs`, and the native ledger's set and bag
  tests), not a conformance corpus. The note lists what the model does not reach.
- **What is not delivered:** `copySet`, arbitrary-precision NAT, brand facets, `displayInfo`,
  notifiers, recovery sets, `recoverAll`, subscription/join, child-grant delegation, owner rotation,
  CapTP set amounts, and a typed CapTP copyBag wire form.

## Follow-up: client-side interop close-out (2026-12-19)

The on-chain half of #735 is resolved by PR #762 (merged at
`e36203ab3130b887ed2133bd06a68c2c1069946c`): the generic issuer ledgers and the nat/set/copyBag
lifecycle live in Rholang state, native REV reserve settlement remains, and Law 129 is tied to the
emitted corpus. This follow-up changes no ERTP contract, state leaf, consensus rule or law.

16. **The deploy response default stays the legacy string.** `POST /deploy` still answers with the
    JSON string `"Success!\nDeployId is: <hex>"`. `?response=structured` is opt-in and returns
    `{ "deployId", "message" }`; `message` is the same text, and `deployId` is the submitted
    signature id, not a parsed substring. This is a bounded transport convenience for the named
    client in #735, not a new deploy-result protocol.
17. **`deploy-status?wait` is a bounded HTTP read.** The parameter waits up to 30 seconds, polls the
    same read-only status query and returns early on a processed variant; a timeout returns the
    latest status (`NotProcessed` is still a status, not an error). It does not make inclusion
    happen, hold a lock or change consensus timing.
18. **The OpenAPI document follows the wire.** `DeployExecStatus` is documented as the externally
    tagged `ProcessedWithSuccess` / `ProcessedWithError` / `NotProcessed` objects the server
    serialises. This corrects a hand-written schema; the runtime wire was already tagged and is
    unchanged.
19. **The compatibility matrix is a bounded shape test.** `docs/src/developer/ertp-compatibility.md`
    and `node/tests/ertp_client_compat.rs` record the remaining translations an Agoric-shaped client
    makes: kit and amount tuples to records, `(true, value)` / `(false, reason)` to resolved values
    and throws, and the on-chain accessors. It is not a claim that `@agoric/ertp` runs unchanged.
    `displayInfo`, notifiers, recovery, arbitrary-precision `BigInt`, unforgeable amount values,
    CapTP set amounts and a typed copyBag wire form remain outside the surface.
20. **No new Lean law.** No formal semantics changed; the amount and lifecycle obligations remain
    Law 129 and its corpus tie from #762. The HTTP shapes and translations are pinned by Rust tests
    and the served OpenAPI document instead of a second formal home.
