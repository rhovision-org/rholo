# Tokens in Rholang: ERTP

**How-to.** The ledger layout, authority model and Int bound are in
[the ERTP technical reference](../node/ertp.md).

How to make and use a token from Rholang. ERTP is a set of capabilities — a brand, a mint, an issuer,
purses and payments — and this page is the API over them. For the ledger and the authority model
underneath, see [ERTP](../node/ertp.md).

## Reach the contract

The ERTP object API is installed at genesis and reached by its registry shorthand,
`rho:rchain:ertp`. Look it up and bind the name:

```rholang
new rl(`rho:registry:lookup`), ch, ret in {
  rl!(`rho:rchain:ertp`, *ch) |
  for (@(_, ERTP) <- ch) {
    ERTP!("makeIssuerKit", *ret)
  }
}
```

The lookup is per deploy. Contracts cannot hold a name across deploys, so every deploy that needs
ERTP looks it up again.

## A worked example

Make a kit, mint ten units, put them in a purse, read the balance.

```rholang
new rl(`rho:registry:lookup`), ERTPCh, kitCh, amCh, amtCh, payCh, purseCh, ret in {
  rl!(`rho:rchain:ertp`, *ERTPCh) |
  for (@(_, ERTP) <- ERTPCh) {
    ERTP!("makeIssuerKit", *kitCh) |
    for (@(brand, mint, issuer) <- kitCh) {
      // An amount is made by the brand's own amountMath.
      issuer!("getAmountMath", *amCh) |
      for (@(true, amountMath) <- amCh) {
        amountMath!("make", brand, 10, *amtCh) |
        for (@(true, amount) <- amtCh) {
          // The mint creates a payment out of nothing.
          mint!("mintPayment", amount, *payCh) |
          for (@(true, payment) <- payCh) {
            issuer!("makeEmptyPurse", *purseCh) |
            for (@(true, purse) <- purseCh) {
              purse!("deposit", payment, *ret)
            }
          }
        }
      }
    }
  }
}
```

The reply on `ret` is `(true, (brand, 10))` — a deposit answers the purse's new balance as a branded amount.

A payment is **consumed by its first deposit**. Depositing the same payment twice refuses with
`"that payment has already been deposited"` and moves nothing. And a purse refuses a payment of
another brand without burning it: the guard-keyed challenge gets the foreign payment's explicit
`(false, "no such payment")`, the payment is not invoked, and it stays live for deposit into its own
brand's purse. `issuer.getAmountOf` on a genuine payment from another brand answers the same refusal.
A fabricated object that cannot prove the guard gets no credit and no success reply.

## The API

`makeIssuerKit` has three forms: the legacy no-argument form (a `nat` brand with no alleged name),
`makeIssuerKit(name)` (a `nat` brand with a name) and `makeIssuerKit(name, kind)` (`"nat"`, `"set"`
or `"copyBag"`).
Success is a **three-tuple** `(brand, mint, issuer)`; the new forms reply `(false, reason)` for a
non-string name or an unsupported kind. `getRevIssuer` replies a **two-tuple** `(brand, issuer)` — no
mint. Every other operation replies `(true, value)` or `(false, reason)`, so a caller has one shape to
match.

| Object | Arms |
|---|---|
| contract | `makeIssuerKit`, `makeIssuerKit(name)`, `makeIssuerKit(name, kind)` → `(brand, mint, issuer)`; `getRevIssuer` → `(brand, issuer)` |
| issuer | `getBrand`, `getAllegedName`, `getAssetKind`, `getAmountMath`, `makeEmptyPurse`, `getAmountOf(payment)`, `isLive(payment)`, `burn(payment[, expected])` |
| mint | `mintPayment(amount)`, `getIssuer` |
| amountMath | `make(brand, value)`, `makeEmpty`, `add`, `subtract`, `getValue`, `getBrand`, `isEqual`, `isEmpty`, `isGTE`, `min`, `max` |
| purse | `deposit(payment)`, `withdraw(amount)`, `getCurrentAmount`, `getDepositFacet`, `getAllegedBrand` |
| deposit facet | `deposit(payment)` and its Agoric spelling `receive(payment)` |
| payment | `getAllegedBrand`, `getLedgerToken`, `split(left, right)` — the payment carries no public amount/liveness getter; `getLedgerToken` returns this Rholang payment identity (not the pre-#758 native holding token); splitting consumes the payment and creates two children; holding the payment is the authority to deposit or split it |
| REV payment | the payment arms plus `redeem(amount, to)` and `split(leftAmount, rightAmount)`; a bearer note needs no original purse |
| REV purse | the purse arms, plus `revFund(funder, amount)` and `revRedeem(amount, to)`; no burn |

Reply shapes worth pinning:

| Call | Replies |
|---|---|
| `purse!("getCurrentAmount", *ret)` | `(true, (brand, value))` for every kind: `(brand, 10)`, `(brand, set)` or `(brand, map)` |
| `purse!("deposit", payment, *ret)` | `(true, newBalance)` |
| `purse!("withdraw", amount, *ret)` | `(true, payment)` |
| `mint!("mintPayment", amount, *ret)` | `(true, payment)` |
| `issuer!("getAmountOf", payment, *ret)` | `(true, (brand, value))` for every kind; the issuer reads its authoritative holding cell after the guard-keyed payment proof, never a payment-reported amount |
| `amountMath!("make", brand, 10, *ret)` | `(true, (brand, 10))` |
| `amountMath!("makeEmpty", *ret)` | `(true, (brand, 0))` for `nat`, `(brand, Set())` for `set`, `(brand, {})` for `copyBag` |
| `amountMath!("add", a, b, *ret)` | `(true, (brand, n))` — a set brand returns `(true, (brand, disjointUnion))` or `(false, "the sets overlap: …")`, a copy-bag brand `(true, (brand, summedMap))` |
| `amountMath!("isGTE", a, b, *ret)` | `(true, bool)`; `min`/`max` are `(true, (brand, value))` or refuse incomparable amounts |
| `issuer!("getAllegedName", *ret)` / `getAssetKind` | `(true, name)` / `(true, "nat" \| "set" \| "copyBag")` |
| `issuer!("isLive", payment, *ret)` | `(true, bool)` |
| `issuer!("burn", payment[, expected], *ret)` | `(true, (brand, burnedValue))` or a refusal |
| `issuer!("getAssetKind", *ret)` | `(true, kind)` |
| `issuer!("getAmountMath", *ret)` | `(true, amountMath)` |
| `issuer!("makeEmptyPurse", *ret)` | `(true, purse)` |

All authoritative amount replies are branded `(brand, value)`; `amountMath.getValue` returns the
kind's value form (an Int for `nat`). A `nat` brand's values are bounded by the ledger's `NonNegI64`; a
`set` brand's values are canonical sets of ground scalars (`Int`, `String`, `Boolean`, `ByteArray`;
at most 256 elements, 1 KiB each, 16 KiB total) and its `add` is disjoint union — an overlapping add
is `(false, "the sets overlap: …")`; a `copyBag` brand's value is a canonical map from a bounded
ground label to a positive `Int` count (at most 256 labels, 1 KiB per label, depth 64, 16 KiB total;
zero counts are normalised away). `copySet` is refused by name. The exact replies and the overflow
rule are in
[the reference](../node/ertp.md#amounts-are-bounded-and-the-value-follows-the-kind). `displayInfo` is
not stored on the brand — the alleged name and the asset kind are the only metadata on chain.

## Depositing into your own purse

A purse's own name is the authority to deposit into it, so a purse you created is one you can be paid
into. To let someone else deposit without letting them withdraw, hand them the **deposit facet**:

```rholang
purse!("getDepositFacet", *ret)   // -> (true, facet)
```

The facet forwards `deposit` and nothing else. Its holder never sees the purse's ledger token and
cannot withdraw.

## REV

REV is a standard brand whose issuer has no mint and whose lifecycle is Rholang state over a native
reserve. Get it with `getRevIssuer`, which answers a `(brand, issuer)` pair — the missing mint is
visible in the shape.

```rholang
new rl(`rho:registry:lookup`), deployerId(`rho:rchain:deployerId`),
    ch, issCh, amCh, amtCh, purseCh, ret in {
  rl!(`rho:rchain:ertp`, *ch) |
  for (@(_, ERTP) <- ch) {
    ERTP!("getRevIssuer", *issCh) |
    for (@(revBrand, issuer) <- issCh) {
      issuer!("getAmountMath", *amCh) |
      for (@(true, amountMath) <- amCh) {
        amountMath!("make", revBrand, 100, *amtCh) |
        for (@(true, amount) <- amtCh) {
          issuer!("makeEmptyPurse", *purseCh) |
          for (@(true, purse) <- purseCh) {
            // Fund it from the deployer's own vault; the address is derived, not passed.
            purse!("revFund", deployerId, amount, *ret)
          }
        }
      }
    }
  }
}
```

`revFund` moves REV **from the funder's own vault** into the ERTP reserve and credits the purse;
`revRedeem` pays an address out of the reserve and debits; negative or non-integer amounts in either
arm reply `(false, reason)` as ordinary ERTP refusals; `withdraw` creates a Rholang payment out
of the purse. A public REV payment is a bearer capability: `payment!("split", 2, 4, *ret)` creates
two live children and `payment!("redeem", amount, to, *ret)` pays the reserve to a vault address and
reduces or consumes the payment. A generic kit payment's `split` takes two `(brand, value)` amounts;
the REV bearer `split` takes bare integer amounts. A zero-amount REV redemption succeeds without
changing a non-empty live payment (and spends a zero-valued payment). The reserve capability is
minted into the ERTP genesis contract's private scope; no Rholang caller receives it.
A kit's purse has **no** `revFund` or `revRedeem` arm at all — those ops arrive as a capability the REV
issuer passes, so their absence on an ordinary purse is structural, not a brand check.

The funder's address is derived from the presented `deployerId`, never from an address argument, so
`revFund` cannot be pointed at someone else's vault.

**REV is identified by the genesis, not by the brand bytes.** The brand is deliberately the same on
every chain, so cross-domain accounting must key on `(genesis identity, token id)`. An identical
token id on another domain is a different asset. No token other than REV is issued at genesis; Token
1 and Token 2 in #688 are placeholders for local and community accounting. See [the decision
record](../contributor/decision-record-688.md#d-5--token-domains-are-accounting-identity-not-a-genesis-asset).

## Gotchas

- **An unmatched `for` in Rholang is silent.** A call that reaches nothing looks like success. During
  development, report each observation on its own `@"tag"` channel and check the tags arrived — a
  missing tag is a failed assertion with a name, which is the only thing that makes a passing test
  mean anything.
- **Reply-shape drift is silent too.** `for (@(true, x) <- ch)` on a refusal does not fire and does
  not error. Match on the shape you expect and let the other case report.
- **Every lookup is per deploy.** Bind the contract inside each deploy that uses it.
- **A kit's purse is not a REV purse.** The REV-only arms are the difference, and it is deliberate.
- **A set amount is not a list.** The ledger canonicalises a set with `par_set`; compare set amounts
  through `amountMath.isEqual` (or the ledger's `setEqual`), never with `==` on an `ESet`.
- **Adding overlapping sets is refused.** A set's `add` is a disjoint union, matching Agoric's `set`
  kind: `(x + y) - y = x` must recover `x`, and union would lose the overlap. Mint or withdraw
  disjoint sets instead. A deposit whose payment overlaps the purse's balance is refused before the
  payment is consumed, so the payment stays live and can go to a purse that does not hold those
  elements.
- **A copy-bag amount is a canonical map.** The ledger canonicalises it with `par_map`; compare bags
  through `amountMath.isEqual` (or `bagEqual`), not with `==` on an `EMap`. Counts are positive:
  a zero entry is dropped, not stored, and two raw keys that canonicalise to one label are refused.
- **Set amounts do not cross the CapTP bridge.** Syrup has no set and a list would lose
  order-insensitivity, so `ocapn/src/par_value.rs` refuses `ESet`; nat amounts and every accessor
  call cross unchanged. Use the HTTP/Rholang path for set amounts.
- **No typed copy-bag wire form is claimed.** A copy-bag is a map, so a string-labelled bag crosses
  as an ordinary Syrup `Struct`; a non-string label is refused. The peer learns the kind from
  `getAssetKind` and translates the map.
- **The new `makeIssuerKit` forms can fail.** `makeIssuerKit(name, kind)` replies
  `(false, reason)` for a non-string name or an unsupported kind; the legacy no-argument form cannot.

## See also

- [ERTP](../node/ertp.md) — the ledger, the authority model, and REV's reserve.
- [ERTP client compatibility matrix](ertp-compatibility.md) — the translations an Agoric-shaped
  client still makes, and the bounded limits.
- [The ERTP amount law (Law 129)](../formal/laws.md) — the algebra the ledger and `amountMath` must
  satisfy.
- [Decision record: ERTP interop (#735)](../contributor/decision-record-735.md) — the design choices
  and the non-claims.
- [Building applications on the local devnet](building-apps.md) — how to deploy and read back a term.
- [Talking to a node from another implementation](ocapn.md) — using ERTP from outside Rholang.
