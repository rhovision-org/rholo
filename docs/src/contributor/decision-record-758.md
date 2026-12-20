# Decision record: ERTP issuer ledgers in Rholang, with native REV settlement (#758)

**Status: decided for the fresh-genesis implementation in merged PR
[rhovision-org/rholo#762](https://github.com/rhovision-org/rholo/pull/762) (`e36203ab31`);
pre-mainnet. The compatibility choices and owners are recorded below.**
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
2. **A payment and a purse are two facets of one holding cell.** A holding owns one
   `(live, brand, value)` cell, one selected checked algebra and the kit's private unforgeable
   `guard` (for REV the genesis reserve `cap`). The payment facet is one-shot (deposit, burn,
   split, REV redeem/split), has no public amount or liveness getter and never accepts a quoted
   value; the purse facet is reusable (deposit, withdraw, current amount, deposit facet). Both
   facets use the same cell shape and algebra, and a purse capability is not accepted where a
   payment is expected. A payment proves possession of `guard` by answering a fresh challenge on
   the compound channel `(guard, nonce)` with the genuine payment facet's own identity; a keyless
   fake cannot construct the channel, and a forwarding proxy's relayed proof fails the responder
   identity check. The purse delegates credit only after that proof and only to the responder
   identity; the issuer reads amount/liveness and delegates burn the same way. A foreign-brand
   genuine payment answers `(false, "no such payment")` on the ordinary reply channel; a fake
   that cannot prove gets no credit and no success reply. A consumed payment cannot be consumed
   again, and a refusal restores the live cell. A spent amount query refuses rather than returning
   zero; a query can wait behind an in-flight operation, which is the documented availability
   property. This is the implemented sequential state model; receipts/durable operation records
   are not claimed.
   **Why the purse changed too (dckc/Aria thread).** Aria suggested keeping the purse implementation
   unchanged and only clarifying that the issuer verifies the payment and reads its amount from the
   authoritative record. After dckc's clarification — a payment and a purse are almost the same
   thing, and "we rely on a purse just as much as we rely on the issuer whence it came" — the
   asymmetric split is not defensible:
   - *ERTP like-for-like purity.* In ERTP a payment is the restricted one-shot facet of the same
     value-holding concept as a purse; a purse is the reusable facet. Keeping a separate payment
     record plus a separate purse balance cell would give two implementations of one ERTP holding,
     with different authority, algebra and liveness paths. One holding type with two capability
     views and the same checked algebra is the faithful translation of the ERTP model; it is not a
     new abstraction.
   - *Inherent safety.* A single holding cell makes safety structural rather than a pair of
     conventions: payment and purse use the same guard-keyed proof and responder-identity check,
     the same `(live, brand, value)` state and the same checked algebra; the purse cannot be passed
     where a payment is expected, the payment facet cannot be reused, and the purse facet stays
     live. Leaving the purse on its own cell would keep a second credit path outside the shared
     guard proof (and, before this change, outside the native authenticity table's replacement).
     The Lean `holding_statement` records these obligations (`payment_deposit_spends_facet`,
     `purse_deposit_reusable`, `payment_facet_rejects_purse`, `purse_facet_rejects_payment`,
     `keyless_fake_rejected`, `relay_reply_rejected`).
   - *The clarify point is recorded too.* The issuer verifies the payment with the guard-keyed
     proof and reads the authoritative holding cell; the purse reports its balance from that same
     cell. Both rely on the same issuer-held/keyed state, as dckc observed.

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
   genesis block and performs the two vault/reserve settlement transfers (`revReserveFund`,
   `revReserveRedeem`). The capability is minted into the ERTP contract's private scope; it is not
   exported, is not derivable from a public string, and a post-genesis grant is refused. It is also
   the private guard for REV's holding proofs. The public REV issuer/purse/payment surface and
   no-mint property remain.
6. **The native generic ERTP dispatch and authenticity registry are removed.**
   `rho:rchain:ertp:ledger` no longer exposes generic brand/holding operations (`makeKit`,
   `makePurse`, `balance`, `mint`, `withdraw`, `deposit`, `burn`, `getAssetKind`, `isLive`) or any
   per-payment authenticity table. Its remaining arms are the pure canonical set/copyBag value
   functions, the read-only REV brand, the genesis-only reserve grant and the two reserve
   settlement transfers. Authentication is pure Rholang rights amplification: the kit's private
   `guard` (or REV `cap`) keys the compound challenge channel, the payment proves the guard by
   answering on `(guard, nonce)` with its own identity, and the verifier checks that responder
   identity before delegating credit or burn. No native store entry is written per payment, and a
   spent payment retains no native authenticity leaf. The legacy native issuer ledger,
   `PREFIX_ERTP`, and the former `PREFIX_ERTP_AUTH` registry are removed.
7. **The law is stated once, in the register, and tied through production.** Law 129 is amended in
   place and marked `proved-tied` with the emitted `ertp` corpus (amount, interface, capacity,
   lifecycle, authority and REV rows). Rust consumers run the rows against the installed genesis
   contract, the ERTP integration suite and a real node deploy. The law is not treated as proved-tied
   until those consumers pass.

## Consequences

- `casper/src/genesis/resources/ERTP.rho` implements the public ERTP surface and all generic and REV
  lifecycle state over Rholang; native settlement is limited to the boundary above.
- `rholang/src/system_processes.rs` keeps only the REV reserve/brand/grant and the pure canonical
  value arms in the ERTP handler. `rholang/src/native_state.rs` keeps the pure `CanonicalSet` and
  `CanonicalBag` value helpers; the legacy native issuer ledger, `PREFIX_ERTP`, and the former
  `PREFIX_ERTP_AUTH` registry are deleted.
- Authenticity is capability possession, not a registry: the private unforgeable guard and fresh
  payment identity are ordinary Rholang names, and no native per-payment authenticity state is
  written or retained. The relay/proxy and keyless-fake behavior is pinned by the ERTP tests and
  the compound-channel runtime regression; Lean's `holding_statement` models the keyed proof and
  identity check.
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
  refusals. `getAmountOf` on a genuine payment from another brand answers `(false, "no such
  payment")`: the guard-keyed challenge names the expected brand, so a genuine foreign payment
  answers refusal on the reply channel, while a fake that cannot prove on the guard channel is
  refused as `no such payment` or produces no success reply.
- Nat amounts remain `NonNegI64`-bounded per value and in aggregate at an issuer; there is no BigInt
  promotion.
- The genesis post-state and ERTP contract source change. This is a fresh-genesis implementation
  only: an old-genesis chain keeps its old committed contract and is not migrated by this change;
  supporting it needs a separate migration/versioning decision. No chain has run `PREFIX_ERTP`;
  no native authenticity table exists to migrate, so there is no pinned genesis post-state hash to
  preserve.
- REV vault semantics, PoS, fees and protobuf messages are unchanged. CapTP wire forms are
  unchanged except that a successful branded Nat balance/amount read now preserves the full
  `(true, (brand, value))` tagged reply (with the brand export in the amount) instead of flattening
  the reply to the brand descriptor; both CapTP suites check the full reply.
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
