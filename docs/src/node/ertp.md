# ERTP: brands, issuers, purses and payments

**Technical reference** for the native ledger. The how-to, with worked examples, is
[Tokens in Rholang: ERTP](../developer/ertp.md).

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

## Two halves: a native ledger and a Rholang API

Balances are **consensus state, held natively** under `PREFIX_ERTP = 0x0A`, and the contracts are the
API over it. That follows the same split as the registry, PoS and the REV vault: *"a payment is
consumed exactly once"* is an invariant of consensus, not of an interpreter's evaluation order, so the
spend rule belongs in the ledger.

- **`rho:rchain:ertp:ledger`** — the native ledger. Operations: `makeKit`, `makePurse`, `balance`,
  `mint`, `withdraw`, `deposit`, `getAssetKind`, `isLive`, `burn`, the canonical set algebra
  (`setCanonical`, `setUnion`, `setDifference`, `setSubset`, `setEqual`), the canonical copy-bag
  algebra (`bagCanonical`, `bagAdd`, `bagSubtract`, `bagSubset`, `bagEqual`), and the four REV
  operations below (`revBrand`, `revFund`, `revRedeem`, `revWithdraw`).
- **`rho:rchain:ertp`** — the object API, installed at genesis from
  `casper/src/genesis/resources/ERTP.rho`. It turns ledger operations into objects with arms.

The two names are deliberately different URIs so they cannot collide: the shorthand a consumer
hardcodes holds the object API, and the longer urn stays bound to the native channel.

## The ledger

The ledger holds two kinds of leaf, told apart by a tag byte in the value:

- a **brand** leaf: `blake2b256(brand) → tag ‖ kind ‖ u32_le(len(authority)) ‖ authority` — the kind
  is fixed at registration and is `nat`, `set` or `copyBag`;
- a **holding** leaf: `blake2b256(len(brand) ‖ brand ‖ holder)` →
  `tag ‖ u32_le(len(brand)) ‖ brand ‖ kind ‖ u32_le(len(payload)) ‖ payload ‖ live`. A `nat` payload
  is `i64_le(amount)`; a `set` payload is a canonical `ParSet` of ground values; a `copyBag` payload
  is a canonical `ParMap` from a bounded ground label to a positive count. The value carries its own
  brand length and payload length, because both are variable-width and a total over the prefix has to
  know where they end.

The brand is in the value as well as the key, which is not redundant — the key is a hash, so a REV
total over the prefix could not be taken without it, and that total is what the supply-conservation
check reads. A leaf read under a key whose brand it does not name is refused rather than read as data.

Identities — the unforgeable names a purse and a payment are keyed by — are **minted natively**, as the
vault does for its per-call handles. A Rholang contract cannot convert its own `new` name to bytes,
and no operation may be added that does: possessing the bytes *is* possessing the capability. The
ledger keys by the hash of the minted name, so the key leaks nothing.

## The authority model

- **A brand belongs to the name that registered it.** Registration is idempotent for the same
  authority and refused for a different one. A brand whose minter can be replaced is a brand whose
  scarcity is not a fact.
- **Only that name may mint or issue.** `mint` and `withdraw` check it.
- **`deposit` checks nothing.** A purse's own name *is* the capability to deposit into it.
- **A holding of one brand is not a holding of another.** An unknown payment is refused, not treated
  as zero — the two are different facts, and flattening them is how a foreign payment would look
  acceptable.

The deposit protocol is the part that does the work. A purse asks a payment for the payment's ledger
token, then calls the ledger with **its own brand and its own token**. It never trusts the payment's
claim: a payment of another brand names a token the ledger does not know under this brand, so the
refusal is structural rather than a check — and because the ledger refuses before consuming anything,
the refused payment stays live. A deposit that would make the purse's amount undefined (a set amount
that overlaps the balance, or a sum the ledger cannot hold) is likewise a `(false, reason)` refusal
before the payment is consumed.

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
  because a set cannot record that the element arrived twice. The informational total over live
  holdings (`ertp_total_set`) is the **plain** union; live holdings may overlap because mint imposes
  no global uniqueness, so that total answers and is a lower bound on what was minted.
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

The brand, the authority and the reserve address are all derived from named strings
(`blake2b256("rchain:rev:brand")`, `…:authority`, `…:ertp-reserve`), so anyone can recompute them. A
REV amount is a claim on a reserve that vault REV backs:

- `revBrand(ret)` registers the brand and answers with its **bytes, never the authority** — a caller who
  learned the authority could mint REV, which is the one thing this brand has no arm for;
- `revFund(funder, amount)` moves REV **from the funder's own vault** — derived from the presented
  `deployerId`, never a supplied address — into the reserve, then credits the purse;
- `revRedeem(amount, to)` checks the holding, pays the address out of the reserve, then debits;
- `revWithdraw(amount)` mints a payment out of a purse, so a REV purse is not a one-way door.

**The authority is derived in Rust** (`rev_authority()` = `blake2b256("rchain:rev:authority")`) **and is
never replied on any channel.** No Rholang term can
construct a `GPrivate`, so the authority can never be presented; a byte array of exactly its bytes is
not a name. The reserve address is derived from a name nobody can construct, so no deploy can spend
it. `REV_SUPPLY_IS_CONSERVED` is the instrument over both halves: the vault total is invariant, and the
float is backed — `Σ REV holdings ≤ the reserve`. Funded, redeemed and withdrawn REV is *moved*, never
created; the ERTP layer never makes vault REV.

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
that per-amount boundary (`checkedNatAdd`); it does not claim an aggregate mint-supply bound, because
the ledger keeps no mint counter and derives every total from live holdings. A `set` brand's value is
a canonical set of ground scalars; its algebra is disjoint union/difference/subset — an overlapping
add replies `(false, …)` — and it is bounded as above. A `copyBag` brand's value is a canonical map
from a bounded ground label to a positive `Int` count; its counts are bounded by `NonNegI64`, and a
count sum that would overflow is refused the same way.

## Reading a balance

A `nat` balance reader replies a **bare `Int`**, not an amount: `getCurrentAmount`, `getAmountOf` and
`deposit` all answer `(true, n)`. A `set` brand's readers answer `(true, (brand, set))` and a
`copyBag` brand's answer `(true, (brand, map))`, because the value is the set or the bag.
`issuer.getAssetKind` tells a client which shape to expect. The pair-shaped replies from `amountMath`'s
constructors and arithmetic (`make`, `add`, `subtract`) are `(true, (brand, value))` for every kind.
The bare-`Int` nat shape is a divergence from Agoric's ERTP; the full reply-shape table is in
[the API](../developer/ertp.md#the-api).

## See also

- [Tokens in Rholang: ERTP](../developer/ertp.md) — the API, with worked examples.
- [The ERTP amount law (Law 129)](../formal/laws.md) — the algebraic properties the ledger and
  `amountMath` must satisfy.
- [Decision record: ERTP interop, nat + set + copyBag asset kinds (#735)](../contributor/decision-record-735.md)
  — why the brand stays a name, why `displayInfo` is absent, and what is not claimed.
- [OCapN interoperability](ocapn.md) — how these capabilities cross to a foreign peer.
- [`spec/RUST-FIRST.md`](../../../spec/RUST-FIRST.md) — the native-state design this ledger follows.
- [`spec/GENESIS.md`](../../../spec/GENESIS.md) — what a blessed contract has to appear in.
