# Decision record: ERTP issuer ledgers in Rholang, with native REV settlement (#758)

**Status: decided for the fresh-genesis implementation in draft PR
[rhovision-org/rholo#762](https://github.com/rhovision-org/rholo/pull/762); pre-mainnet. The
compatibility choices and owners are recorded below.**
This record settles the storage and semantic boundary raised by #758 and the process anchor in
that issue. It supersedes the parts of [decision-record-735](decision-record-735.md) that placed
generic kit holdings in `PREFIX_ERTP` and disclaimed an aggregate supply invariant. The #735 public
surface remains available.

## Why this record exists

Every ERTP brand used to keep its purses and payments in one native table, `PREFIX_ERTP`, behind the
shared URN `rho:rchain:ertp:ledger`. The native table cannot express the required properties: a
generic issuer must be an ordinary Rholang object (so local and foreign issuers are the same to a
client), independent purse writes must not conflict on one shared cell, a nat kit must enforce its
own total mint bound, a set issuer must not reissue an element, and a public REV payment must be
split or redeemed without returning to its original purse.

This change is a **fresh-genesis change only**. An existing chain launched with the old genesis
retains its committed old ERTP contract source, whose factory calls the removed native `makeKit`;
changing the source for a new genesis does not update that chain. No in-place migration or
compatibility shim is provided or claimed here: supporting an old-genesis chain requires a
separate migration/versioning decision. No chain has populated `PREFIX_ERTP`.

## Compatibility record

- **Supported at genesis.** Fresh genesis carries the generic `nat`, `set` and `copyBag` kits
  through `rho:rchain:ertp`, the REV issuer/purse/payment lifecycle, and the native REV reserve
  boundary. An old-genesis chain is not migrated, upgraded or qualified by this record.
- **`getLedgerToken`.** The old native-ledger token from `PREFIX_ERTP` is not retained. A REV
  payment returns the Rholang payment object, and bearer `split`/`redeem` plus deposit-first are
  the supported way to move its value. Callers that require a native ledger token are an accepted
  fresh-genesis incompatibility. Owner: Patrick; Oros flow: deposit-first or bearer spend.
- **Invalid REV amounts.** Negative or non-integer `revFund`/`revRedeem` amounts reply
  `(false, reason)` as ordinary ERTP refusals instead of erroring the deploy. This is the accepted
  interface behaviour and is pinned by production tests.
- **Independent-invention exchange.** Owner: Patrick. The delivered fixture is an
  interface-portability experiment run with the production issuer and an independently implemented
  foreign issuer. Its disposition is evidence for the issuer-interface claim; it is not a bridge
  to another chain and creates no production transport obligation.
- **Authoritative amount replies.** `getAmountOf`, `getCurrentAmount`, successful deposit/credit,
  REV fund/redeem and `makeEmpty` answer branded amounts `(brand, value)` for Nat, Set and CopyBag.
  The old bare-Int Nat authoritative reply is removed. `amountMath.getValue` remains the kind's
  value accessor (an Int for Nat). This is a deliberate fresh-genesis interface break; an
  old-genesis chain is not migrated or qualified. Owner: Patrick.

## Decisions

1. **Generic issuers keep their ledgers in ordinary Rholang state.** Nat, set and copyBag kits are
   created and used at genesis. Their brands, purses, payments, balances, live/spent state and
   issuance capacity are Rholang objects and committed Rholang state. The object names, method sets,
   bundle boundaries and object method names of the current ERTP surface remain available except
   for the documented authoritative amount-shape break and the removal of public payment amount/
   liveness getters. All three kinds
   remain at genesis so no current #735 user loses an asset kind and the `rho:rchain:ertp` alias does
   not need future retargeting.
2. **An issuer-guarded record holds the value; a payment is a bearer identity.** The record owns
   `(live, brand, value)` and consumption authority. The issuer holds a private guard; a payment
   exposes no amount or liveness getter, and `issuer.getAmountOf`/`isLive` read the record only
   after the authenticity check. A purse deposit or burn takes the amount from the record, never
   from a quoted payment value. A consumed record cannot be consumed again, and a refusal restores
   the live record. Independent records and purses touch different cells. A spent amount query
   refuses rather than returning zero; a query can wait behind an in-flight operation, which is
   the documented availability property. This is the implemented sequential state model;
   receipts/durable operation records are not claimed.
3. **Issuance is bounded by an issuer capacity cell, not by a purse or payment cell.** Mint and burn
   are the only operations that touch it. Nat mint refuses a total above `i64::MAX`; set mint refuses
   an already-issued element and keeps the aggregate issued set within the canonical 256-element
   bound; copyBag mint keeps the aggregate label map within the canonical 256-label/representable
   count bounds. Burn returns capacity. Deposits, withdrawals and splits move existing value without
   touching capacity. Set overlap at deposit remains a defensive interface refusal; CopyBag
   overlap combines multiplicities subject to its bounds.
4. **Each asset kind owns its checked amount algebra.** Nat, Set and CopyBag are separate
   amountMath contracts with `makeEmpty`; the kit selects one algebra capability once and common
   payment/purse lifecycle code does not switch on `kind`. Supply and holdings use the same
   checked addition/subtraction rules: Nat overflow and Set overlap are refused, CopyBag
   multiplicities and bounds are enforced, and subtraction refuses a non-contained operand.
   The amount law is amended in place to a total algebra. `Rchain/Amount.lean` now contains the
   total cancellative, conical commutative monoid class (`AmountAlgebra`) with Nat and
   finitely-supported multiplicity instances and the fixed-brand fibre, alongside the public
   interface operations. Set is a representability predicate (counts ≤ 1) over multiplicity, and
   copyBag is the bounded-count predicate. The earlier `Value.add`/`subtract` functions are the
   total-amount interface, while `checkedValueAdd`/`checkedAmountAdd` are the checked interface
   (`checkedNatAdd` is the Nat boundary and the set-overlap refusal the set boundary). The interface/ledger supply, capacity,
   authority, refusal and REV-backing obligations are in Law 129 in the same register row.
5. **REV has a Rholang issuer and reserve settlement is the native boundary.** The REV issuer,
   purses, payments, balance, liveness, split and bearer redemption are the same Rholang lifecycle
   as a kit. Native code derives the read-only REV brand, grants the reserve capability during the
   genesis block, records REV's brand/payment authenticity in `PREFIX_ERTP_AUTH` and performs the
   two vault/reserve settlement transfers (`revReserveFund`, `revReserveRedeem`). The capability is minted into the ERTP contract's private
   scope; it is not exported, is not derivable from a public string, and a post-genesis grant is
   refused. The public REV issuer/purse/payment surface and no-mint property remain.
6. **The native generic ERTP dispatch is removed; only an authenticity registry remains.** 
   `rho:rchain:ertp:ledger` no longer exposes generic brand/holding operations (`makeKit`,
   `makePurse`, `balance`, `mint`, `withdraw`, `deposit`, `burn`, `getAssetKind`, `isLive`). The
   remaining generic native operations are the pure canonical set/copyBag value functions used at
   the interface boundary, plus the `PREFIX_ERTP_AUTH` authenticity registry (`registerBrand`,
   `registerPayment`, `isPayment`). That registry holds only a brand's authority name and the names
   of payment objects the authority registered — no balances, amounts or holdings — and is checked
   before a purse hands its credit capability to a caller-supplied payment object. A fabricated
   payment process is refused with `no such payment`. Generic and REV payment creation wait for the
   `registerPayment` success reply before exposing the payment; the refusal branches (unknown brand,
   wrong authority) are unreachable for a kit or REV payment because the brand is registered with
   the same private authority and the payment name is fresh, while a native-store failure errors the
   deploy. The native reserve capability and the legacy native issuer ledger are separate, and the
   latter and `PREFIX_ERTP` are removed.
7. **The law is stated once, in the register, and tied through production.** Law 129 is amended in
   place and marked `proved-tied` with the emitted `ertp` corpus (amount, interface, capacity,
   lifecycle, authority and REV rows). Rust consumers run the rows against the installed genesis
   contract, the ERTP integration suite and a real node deploy. The law is not treated as proved-tied
   until those consumers pass.

## Consequences

- `casper/src/genesis/resources/ERTP.rho` implements the public ERTP surface and all generic and REV
  lifecycle state over Rholang; native settlement is limited to the boundary above.
- `rholang/src/system_processes.rs` keeps the REV reserve/brand/grant, the authenticity-registry
  arms and the pure canonical value arms in the ERTP handler. `rholang/src/native_state.rs` keeps
  the pure `CanonicalSet` and `CanonicalBag` value helpers and the `PREFIX_ERTP_AUTH`
  brand/payment authenticity registry; the legacy native issuer ledger and `PREFIX_ERTP` are
  deleted.
- The authenticity registry is append-only: a brand authority leaf and each registered payment
  authenticity leaf are retained after the payment is spent; there is no retirement/GC operation.
  Retained keys and bytes grow with distinct brands and payments; a raw in-memory overlay subtotal
  measures them separately from operation phlo, and a committed-state test verifies that a spent
  payment's authenticity leaf remains readable.
- The canonical aggregate set/copyBag capacity has cardinality bounds in Lean and an additional
  16 KiB encoded-byte bound in the production canonicaliser; the byte bound is production-only.
  Contract boundary tests pin a 16,384-byte amount accepted and minted, a 16,385-byte amount refused
  before payment construction, and for both Set and CopyBag an aggregate mint whose combined
  canonical encoding is exactly 16,385 bytes refused with `got 16385` after a disjoint part below
  the bound was accepted. The accepted payment burns back to its exact original contents. For Set,
  re-minting the previously refused element after that burn also shows the refused element was not
  recorded; CopyBag counts are additive, so no such residual-count claim is made.
- The public API and object method names of #735 remain, except the authoritative amount replies
  are now branded for Nat as well as Set and CopyBag and a payment no longer exposes `getAmount`/
  `isLive`. Set and copyBag canonical ordering and
  bounds remain; `copySet`, `displayInfo`, notifiers, recovery sets and `recoverAll` keep their named
  refusals. One refusal string is a deliberate exception: `getAmountOf` on a genuine payment from
  another brand (generic and REV issuers) still refuses it, but with `no such payment` rather than
  the pre-#758 `no such holding`, because the native authenticity check runs before possession and
  does not distinguish a registered payment of another brand from an unknown object.
- Nat amounts remain `NonNegI64`-bounded per value and in aggregate at an issuer; there is no BigInt
  promotion.
- The genesis post-state and ERTP contract source change. This is a fresh-genesis implementation
  only: an old-genesis chain keeps its old committed contract and is not migrated by this change;
  supporting it needs a separate migration/versioning decision. No chain has run `PREFIX_ERTP`;
  the new `PREFIX_ERTP_AUTH` starts empty and is populated by kit creation and the REV genesis
  registration, so there is no migration and no pinned genesis post-state hash to preserve.
- REV vault semantics, PoS, fees and protobuf messages are unchanged. CapTP wire forms are unchanged.
- The law is `proved-tied` only after the emitted corpora and production node tests are green on the
  same commit; evidence is under `spec/audit/evidence/`.
- Branch merge is part of the law and the implementation. A merge keeps only pairwise-compatible
  branch footprints over versioned payment, purse and supply state; two branches that consume the
  same version conflict even when their successor values would be equal. A chain whose pre-state is
  older than the merge base is rejected when it reads a tuple-space datum the base has already
  changed, and rejection is whole-chain, so no partial credit, issuance or settlement
  remains. Independent deposits on untouched objects still merge. The Docker drill
  (`tools/ertp-docker-e2e.py`) exercises these paths on real containers; its partitioned
  four-validator arm rejects the second same-payment deposit and the second maximum mint while the
  independent deposits survive.
- The independent-invention exchange experiment is a consumer-level fixture: one exchange contract
  uses only issuer, amount-math, purse and payment operations, and is run with the production ERTP
  set issuer and a foreign issuer implemented with its own books and amount kind. It exercises a
  successful swap, an amount-mismatch refusal with both payments left live, and a foreign-brand
  refusal. It is an interface experiment, not a bridge to another chain.
