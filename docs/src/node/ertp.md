# ERTP: brands, issuers, purses and payments

**Technical reference** for the Rholang issuer state and its native REV boundary. The how-to, with
worked examples, is [Tokens in Rholang: ERTP](../developer/ertp.md).

**ERTP** is the token standard Agoric's stack uses. A token is not a balance in a table — it is a set
of capabilities: a **brand** that identifies the asset, a **mint** that creates it, an **issuer** that
answers how much a holder contains, a **purse** that holds it, and a **payment** for moving it. An
**amount** is a `(brand, value)` pair.

RChain already had a mint (`MakeMint.rho`) whose brand is a private name and whose purses hold number
cells. What it had no notion of is an **issuer** — the balance lived in the purse, not in a ledger the
issuer owns — and so no `amount`, no `amountMath`, no payment distinct from a purse, and only one
token: REV, whose vault is native.

This page describes how ERTP is built into the node. To *use* it from Rholang, see
[Tokens in Rholang: ERTP](../developer/ertp.md).

**Fresh-genesis boundary.** The ERTP contract in this tree is installed at fresh genesis. A chain
launched with an older genesis retains its old committed ERTP contract source, which calls the
removed native operations; this change does not migrate or version that chain. Supporting an
old-genesis network requires a separate migration/versioning decision.

## Two halves: an issuer-local Rholang ledger and a native REV boundary

Generic kit state (nat, set and copyBag) is **ordinary Rholang state** in the genesis ERTP contract
(issue #758). An issuer-guarded record owns each payment's amount and live/spent state; a payment
is a bearer identity whose public facade has no amount or liveness getter. A purse owns one balance
cell, and an issuer's capacity cell is the only issuer-wide record. Operations on different purses
or records touch different cells, so independent deposits compose; a payment and its aliases meet
at the same record. The native
`rho:rchain:ertp:ledger` keeps the pure canonical set/copyBag value helpers and the reserve
settlement boundary; it no longer owns generic kit brands, holdings or REV lifecycle state.

- **`rho:rchain:ertp`** — the object API, installed at genesis from
  `casper/src/genesis/resources/ERTP.rho`. It turns the issuer-local state into brands, mints,
  issuers, purses, payments and amount-math objects.
- **`rho:rchain:ertp:ledger`** — the remaining native boundary: pure canonical set/copyBag value
  helpers, the authenticity registry (`registerBrand`, `registerPayment`, `isPayment`), the
  read-only REV brand, the genesis-only reserve grant, and the two reserve settlement transfers
  (`revReserveFund`, `revReserveRedeem`). REV purses, payments, balances and bearer split/redeem
  are Rholang state.

The two names remain different URIs so they cannot collide.

## The authority and ownership model

- **An issuer-guarded record is the payment's authority and value.** It is either live with an
  amount or spent; the issuer reads it with a private guard after authenticating the payment.
  Deposit, burn, split and REV redemption each claim the record; a second claimant is refused.
  A refusal restores the live record, so a payment refused by a foreign-brand purse or an
  overlapping set deposit survives. A spent amount query refuses rather than returning zero.
- **A purse owns one balance cell.** Deposit validates the record's brand and the selected kind's
  checked algebra before the record marks itself spent. Withdrawal subtracts the amount and
  creates a fresh live record. Purse operations on different purses do not share a cell.
- **Issuance capacity is separate.** Nat mint checks the aggregate `i64` bound on the issuer's
  capacity cell; set mint refuses an already-issued element (`setUnion` must be a disjoint union);
  copyBag mint sums label counts and refuses a count above the representable bound. The aggregate
  set and copyBag capacity cell uses the same canonical bounds (256 elements/labels), so the next
  element or label past the aggregate bound is refused; the production canonicaliser also enforces
  the 16 KiB encoded-byte bound on the full aggregate. Contract boundary tests pin a 16,384-byte
  amount accepted and minted, a 16,385-byte amount refused before payment construction, and for both
  Set and CopyBag an aggregate mint whose combined canonical encoding is exactly 16,385 bytes refused
  with `got 16385` after a disjoint part below the bound was accepted. The accepted payment burns
  back to its exact original contents; for Set, re-minting the refused element after that burn also
  shows it was not recorded (CopyBag counts are additive and no residual-count claim is made from a
  successful re-mint). Deposits, withdrawals and splits never touch the issuer's capacity cell.
- **Authorities are closures and unforgeable names.** A brand is a fresh name; minting is the mint
  object's arm; a purse's withdrawal is its own capability. The REV reserve capability is minted into
  the ERTP contract's private scope at genesis by `revGrant`, never exported, and checked on every
  reserve redemption.
- **A payment must be authentic before a purse delegates credit.** A kit registers its brand's
  authority once and registers every payment object it creates in the native `PREFIX_ERTP_AUTH`
  registry (`registerBrand`, `registerPayment`, `isPayment`). A purse checks the registry before
  asking a caller-supplied payment to deposit; a fabricated payment is refused with
  `no such payment`, and the purse's credit capability never reaches it. The registry holds only
  authority/payment names, not balances, amounts or holdings. It is **append-only**: a brand leaf
  and every registered payment authenticity leaf are retained even after the payment is spent;
  there is no retirement operation, so retained keys/bytes grow with distinct brands and payments.
  A raw in-memory overlay subtotal measures retained keys/bytes separately from operation phlo,
  and a committed-state test spends a payment and then reads its authenticity leaf back from the
  runtime native store.
- **Refusal-string exception.** A genuine payment from another brand is still refused by
  `getAmountOf` for both generic and REV issuers, but the reason is `no such payment`, not the
  pre-#758 `no such holding`: the native authenticity check runs before possession and deliberately
  does not distinguish a registered payment of another brand from an unknown object. Other named
  refusals keep their strings.

## Asset kinds and the Agoric-shaped surface

Issue #735 added `set` and then `copyBag`, plus the accessors an Agoric client expects. The algebra
is proved once in [`Rchain/Amount.lean`](../../../spec/Rchain/Amount.lean) (Law 129): `isEqual` is an
equivalence; `isGTE` is a partial order with the empty amount as minimum; `add` is commutative and
associative, has `empty` as identity, is monotone, and is partial where a kind's values cannot be
combined; `subtract` is the order's partial inverse; a set's addition is a **disjoint union** — an
overlap is refused, and on the disjoint domain `(x + y) - y = x`; a copy-bag's addition adds counts
and satisfies the same identity; and `min`/`max` refuse two incomparable amounts.

- **`nat`** is the original `NonNegI64` value; **`set`** is a canonical `ParSet` of ground scalars
  (`Int`, `String`, `Boolean`, `ByteArray`). Names, URIs and nested collections are not amount
  values. A set holding is bounded at 256 elements, 1 KiB per element and 16 KiB total, and a leaf
  whose set is not canonical is refused rather than read. A set's `add` is disjoint union: adding a
  set that shares an element with the amount is refused (Agoric's `set` kind behaves the same way),
  because a set cannot record that the element arrived twice. The issuer capacity cell also refuses
  re-minting an element that is already in the issued set.
- **`copyBag`** is a canonical `ParMap` from a label to a positive count: `add` sums counts,
  `subtract` requires every count, `isGTE` is the pointwise order, and `min`/`max` answer only when
  one bag dominates the other. A label may be a ground scalar or a nested list, tuple, set or map of
  them, bounded at 256 labels, 1 KiB per label, depth 64 and 16 KiB total; names, URIs, capabilities
  and processes are refused. Counts are `Int`s, zero entries are normalised away, and a sum or product
  is bounded by `NonNegI64`. The map is the representation Agoric's `copyBag` translates to; its
  `[label, count]` wire form is not reproduced.
- **`makeIssuerKit`** has three forms: the legacy no-argument form (nat, no name), `(name)` (nat), and
  `(name, kind)`. Success is still `(brand, mint, issuer)`; the new forms reply `(false, reason)` for
  a refused kind or a non-string name. `kind` is `"nat"`, `"set"` or `"copyBag"`; `copySet` and any
  other spelling are refused by name.
- **The accessors:** the issuer answers `getAllegedName`, `getAssetKind`, `isLive` and `burn` (and
  `burn(payment, expected)`); the mint answers `getIssuer`; the purse answers `getAllegedBrand`; the
  deposit facet answers `receive` as an alias of `deposit`. `getCurrentAmountNotifier`,
  `getRecoverySet` and `recoverAll` reply a named unsupported refusal rather than stalling.
- **The brand stays a bare name.** Metadata lives on the issuer, not the brand: a brand facet would
  change the amount's value domain, the `aBrand == brand` check, the `GPrivate` gate and the kit
  arity the CapTP bridge exports. `displayInfo` is deliberately not stored anywhere on chain — it is
  an off-chain/UI concern, and Agoric is retiring it.
- **Set amounts do not cross CapTP.** `ocapn/src/par_value.rs` refuses `ESet` because Syrup has no
  set; nat amounts and every accessor call cross unchanged. Set amounts are HTTP/Rholang-only until a
  tagged `rho:set` counterpart and its law/corpus exist.
- **No typed copy-bag wire form is claimed either.** A `copyBag` value is a Rholang map, so a bag
  whose labels are all strings crosses as an ordinary Syrup `Struct` under the existing map rule; a
  bag with any non-string label is refused as `"a map with a non-string key"`. The peer learns the
  kind from `issuer.getAssetKind` and translates the map itself. The bridge cannot infer a bag from a
  map, because it cannot see the brand kind.

## REV is an ERTP brand

REV's supply is fixed at genesis and it lives in vaults (`PREFIX_VAULT`), so the ERTP layer presents
REV as a brand whose **issuer has no mint arm**. `getRevIssuer` replies a `(brand, issuer)` pair — a
two-tuple, so the absence of a mint is visible in the shape before any check.

The brand and the reserve address are derived from named strings
(`blake2b256("rchain:rev:brand")`, `…:ertp-reserve`), so anyone can recompute them. A REV amount is a
claim on a reserve that vault REV backs:

- `revBrand(ret)` answers the read-only brand bytes; it registers nothing and never replies an
  authority;
- `revGrant(ret)` is genesis-only (`blockNumber == 0`): it mints the reserve capability, records it as
  the vault authority for the reserve address, and returns it to the ERTP contract, where it stays in
  the private `revCap` cell;
- `revReserveFund(deployerId, amount, ret)` moves REV **from the funder's own vault** — derived from
  the presented `deployerId`, never a supplied address — into the reserve;
- `revReserveRedeem(cap, amount, to, ret)` checks that `cap` is the authority recorded for the reserve
  address and pays `to` out of the reserve;
- the REV purse is Rholang state: `revFund(funder, amount)` calls `revReserveFund` and credits the
  purse; `revRedeem(amount, to)` checks the holding, calls `revReserveRedeem`, and debits; `withdraw`
  creates a Rholang payment;
- a public REV payment is a bearer capability: its holder can call `split(left, right)` and
  `redeem(amount, to)` directly, without the original purse or funder. Rholang updates the payment
  and calls the native reserve settlement; the reserve pays the named vault address and native
  refusal restores the live payment. A REV payment's `split` takes bare integer amounts; a generic
  kit payment's `split` takes two `(brand, value)` amounts. A zero-amount REV redemption is a
  successful no-op that leaves a non-empty live payment live and spends a zero-valued payment.

**The reserve capability is never exported.** No Rholang term can construct a `GPrivate`, and the
contract hands the capability only to its own private scope; a post-genesis `revGrant` is refused.
The reserve address is derived from a name nobody can construct, so no deploy can spend it directly.
The integration tests read vault and reserve balances directly, so funded, redeemed and withdrawn REV
is *moved*, never created; the ERTP layer never makes vault REV.

`revVault` is untouched. Its reply shapes are pinned by wallet and rgov vectors, and its `deposit`
stays refused. REV's ERTP path is new operations, not a branch inside the old ones.

**REV's identity is the genesis, not the brand bytes.** `rev_brand()` is deliberately the same on
every chain. An accounting system that sees the same brand or token id on two domains must key on
`(genesis identity, token id)`; an identical token id on another domain is a different asset. No token
other than REV is issued at genesis — Token 1 and Token 2 in #688 are placeholders for local and
community accounting, not protocol assets. See [the decision
record](../contributor/decision-record-688.md#d-5--token-domains-are-accounting-identity-not-a-genesis-asset).

## Amounts are bounded, and the value follows the kind

An amount is `(brand, value)`. A `nat` brand's value is an **`Int`** and the ledger holds a
`NonNegI64`; `amountMath` therefore **refuses** a value the ledger could not hold rather than letting
one exist that cannot be deposited: `i64::MAX + 1` promotes to a `BigInt`, and a `BigInt` is refused —
never truncated, never wrapped. This is a deliberate cut against ERTP's arbitrary-precision `NAT`,
and it is visible: an `add` whose sum would overflow replies `(false, …)`. The Lean model now states
that per-amount boundary (`checkedNatAdd`) and the issuer's nat capacity cell enforces the aggregate
mint bound (`i64::MAX`). A `set` brand's value is
a canonical set of ground scalars; its algebra is disjoint union/difference/subset — an overlapping
add replies `(false, …)` — and it is bounded as above. A `copyBag` brand's value is a canonical map
from a bounded ground label to a positive `Int` count; its counts are bounded by `NonNegI64`, and a
count sum that would overflow is refused the same way.

## Reading a balance

Every authoritative amount reader answers `(true, (brand, value))`: a `nat` balance is
`(brand, n)`, a `set` balance `(brand, set)`, and a `copyBag` balance `(brand, map)`. The same
shape is used by `getAmountOf`, `getCurrentAmount`, successful deposit/credit and `makeEmpty`.
`amountMath.getValue` is different on purpose: it returns the kind's value form (an Int for
`nat`). A payment has no public `getAmount` or `isLive`; the issuer reads its guarded record after
authenticating the payment. A spent payment's amount query refuses rather than returning zero. The
full reply-shape table is in [the API](../developer/ertp.md#the-api).

## Docker end-to-end drill

`python3 tools/ertp-docker-e2e.py --profile core|consensus|all` drives real `rnode` containers
through [`tools/devnet.sh`](../../../tools/devnet.sh). Build the image from the current tree first
(`tools/devnet.sh build`, or point `RNODE_IMAGE` at an image carrying the same binary).

The `core` profile is green and covers the production edges the finite Law 129 model abstracts:
cross-brand amounts refused at mint/withdraw/split/burn without consuming the payment or capacity;
phlo-exhausted deploys rolled back atomically after the operation replied (deposit, burn, split,
mint); two same-block deploys spending one payment or filling the issuer capacity (one wins, the
other is refused); concurrent REV bearer redemption paying the native reserve once, plus
over-balance/zero/partial cases; and balance, liveness, issuer capacity and the spent-payment
authenticity leaf surviving a bootstrap restart.

The `consensus` profile's `fresh-validator-sync` arm rebuilds the ERTP state and authenticity
registry after a validator store is discarded. The branch-accounting arm cuts one validator off
after shared setup, runs two independent deposits on the surviving branch and conflicting deposit
and capacity attempts on the isolated branch, rejoins, and then waits for every validator to
report the same finalized block hash and state root. Only after that agreement are balances,
payment liveness and the issuer capacity read, pinned to that block. The accounting assertions are
that both independent deposits survive, the shared payment is credited at most once and spent, the
one maximum payment is live on every validator, and a further mint is refused because the issuer
cap is exhausted. The named hosted job `ertp-accounting` runs this drill and records the candidate,
image digest, genesis and result JSON. A merge rejects a base-stale chain as a whole, while a
base-conflicting block stays out of a finalizing fringe and is resolved by the later conflict/fork
merge.

## Independent-invention exchange

`casper/tests/fixtures/ertp-exchange/exchange.rho` holds one exchange contract written only
against the issuer, amount-math, purse and payment interface. The same contract is run with two
issuers that share no code: the production ERTP set issuer and a foreign issuer whose books and
amount kind are implemented separately in the fixture. The success case swaps a set payment for a
foreign payment and checks both recipient balances through each issuer's amount math. An amount
mismatch is refused before either deposit, leaving both payments live; a payment from the wrong
issuer is refused and also left live. This is an interface-portability experiment. It is not a
bridge to Agoric, IBC, an IC canister or another ledger, and it does not claim that the foreign
issuer meets the whole Law 129 interface.

## See also

- [Tokens in Rholang: ERTP](../developer/ertp.md) — the API, with worked examples.
- [The ERTP amount law (Law 129)](../formal/laws.md) — the algebraic properties the ledger and
  `amountMath` must satisfy.
- [Decision record: ERTP interop, nat + set + copyBag asset kinds (#735)](../contributor/decision-record-735.md)
  — why the brand stays a name, why `displayInfo` is absent, and what is not claimed.
- [OCapN interoperability](ocapn.md) — how these capabilities cross to a foreign peer.
- [`spec/RUST-FIRST.md`](../../../spec/RUST-FIRST.md) — the native-state design this ledger follows.
- [`spec/GENESIS.md`](../../../spec/GENESIS.md) — what a blessed contract has to appear in.
