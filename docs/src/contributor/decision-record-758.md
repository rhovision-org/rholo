# Decision record: ERTP issuer ledgers in Rholang, with native REV settlement (#758)

**Status: proposed in the draft implementation PR for
[rhovision-org/rholo#758](https://github.com/rhovision-org/rholo/issues/758); pre-mainnet.**
This record settles the storage and semantic boundary raised by #758 and the
process anchor in that issue. It supersedes the parts of
[decision-record-735](decision-record-735.md) that placed every brand's holdings
in `PREFIX_ERTP` and disclaimed an aggregate supply invariant. It preserves the
#735 public surface.

## Why this record exists

Every ERTP brand currently keeps its purses and payments in one native table,
`PREFIX_ERTP`, behind the shared URN `rho:rchain:ertp:ledger`. The native table
cannot express two properties the ERTP law needs: an operation on two
independent purses must not conflict merely because both tried to update one
shared cell, and a holder of a public REV payment must be able to split or
redeem that payment without returning to the purse that created it.

No chain has populated `PREFIX_ERTP`. The genesis ERTP contract, its aliases,
and the `PREFIX_ERTP` state format are therefore pre-genesis choices, with no
migration.

## Decisions

1. **Generic issuers keep their ledgers in ordinary Rholang state.** Nat, set
   and copyBag kits are created and used at genesis. Their brands, purses,
   payments, balances, live/spent state and issuance capacity are Rholang
   objects and committed Rholang state, not leaves of `PREFIX_ERTP`. The object
   names, method sets, bundle boundaries and reply shapes of the current ERTP
   surface remain available.
2. **Value is owned in parcels, not in one mutable account per issuer.** A
   parcel is an immutable canonical amount with an owner: a purse, a live
   payment, or a committed in-transit handoff. A purse's balance is the sum of
   the parcels it owns; a deposit assigns ownership instead of rewriting a
   purse-wide balance cell. A payment has one consumption record, so claiming
   it for deposit, burn, split or redemption excludes every other claim.
   Operations commit through durable records and receipts, so a committed effect
   does not depend on its reply being observed and a retry does not repeat it.
3. **Issuance is bounded by capacity, not by a purse or payment cell.** Mint
   authority consumes capacity: a nat quantity, unique set-element identities,
   or copyBag label counts within the canonical bounds. Burn returns capacity
   where policy permits. Moving, depositing, withdrawing and splitting value do
   not touch capacity or the issuer. Concurrent operations on disjoint purses
   and payments therefore have no shared record to serialise on; operations on
   one payment or one parcel conflict, and at most one commits.
4. **REV remains native over the existing vaults and reserve, and its public
   surface follows the same law.** A REV payment is a bearer note: the reserve
   backs it, and its holder can split it or redeem it directly to a vault
   address without the original purse or funder. Native settlement alone
   creates, splits or destroys a note and its backing. Rholang receives only
   the facades needed to present an authorised note and an output; the reserve
   authority never enters Rholang. The existing REV issuer and purse methods
   remain.
5. **The law is stated once, in the register.** Law 129 is amended in place to
   state the complete issuer, amount, surface, lifecycle, supply, authority and
   REV boundary law for all three kinds. Supporting law rows state only
   mechanisms that need their own falsifier and corpus (payment consumption and
   recovery, REV backing, concurrency/merge and genesis capability closure).
   The generic `AmountMath` layer from #752 is not a second home: its total
   algebra and its failed-instance results are part of Law 129.
6. **A law reaches the code through emitted corpora and production-path tests.**
   Conformance rows are emitted from the Lean model and run by Rust consumers
   against the installed genesis contracts, real deploys, block application and
   the node's merge path. Fixture-only contracts, hand-written witnesses and
   model-only tests do not establish a tie. The law is `proved-tied` only when
   those consumers pass.
7. **Genesis delivers every capability deterministically and privately.**
   Object and operation identities derive from genesis seeds and purpose.
   Mint capacity and reserve authority are given only to the objects that need
   them; no public identifier or serialised channel name yields them later.
   Replay and restart produce the same identities and outcomes.

## Consequences

- `casper/src/genesis/resources/ERTP.rho` becomes the implementation of the
  public ERTP surface over Rholang state. The native generic brand/holding
  store is retired. The native ledger keeps the canonical value operations the
  contract uses and the REV note/reserve operations.
- `rholang/src/system_processes.rs` and `rholang/src/native_state.rs` replace
  the generic ERTP entries with native REV note, backing, reserve and operation
  records. `rspace/src/native_store.rs` merges at the identity of records
  consumed and produced, so disjoint writes compose and two consumers of one
  payment or note conflict.
- The public API and balance/reply shapes of #735 remain. Set and copyBag
  canonical ordering and bounds remain. Unsupported names (`copySet`,
  `displayInfo`, notifiers, recovery sets and `recoverAll`) keep their named
  refusals.
- The nat amount remains bounded by `NonNegI64` per amount, with checked
  addition and aggregate issuance bounded by the issuer's capacity. There is no
  BigInt promotion.
- The genesis post-state and the ERTP contract source change. No chain has run
  `PREFIX_ERTP`, so there is no migration and no pinned genesis post-state hash
  to preserve.
- REV vault semantics, PoS, fees and protobuf messages are unchanged.
- CapTP wire forms are unchanged: nat and map-shaped copyBag values cross as
  before; set amounts remain Rholang/HTTP-only; no typed copyBag wire form is
  added.
- The law is `proved-tied` only after the emitted corpora and the production
  node tests are green on the same commit. Evidence is recorded under
  `spec/audit/evidence/`.
