import Rchain.Amount

/-!
# The ERTP issuer, surface and lifecycle law (Law 129+)

This module is the complete ERTP surface law requested by issue #758. It keeps
`Rchain.Amount` as the amount-algebra half and states the issuer, purse,
payment, supply, authority, refusal, lifecycle and REV-backing obligations over
a finite model.

The model is deliberately about *issuer-owned records*, not balances stored in
one global table and not amounts carried by a payment:

* a purse owns one amount;
* an issuer record owns the amount, live/spent/staged state and consumption
  authority; a payment is a bearer claim (identity plus untrusted data) whose
  claimed value is never read by an operation;
* only the issuer's record supplies an amount to a purse credit, burn, split or
  amount query; a query is read-only and a spent query refuses rather than
  returning zero;
* the issuer's supply is the sum of the live record and purse masses for a
  brand;
* an issuer's aggregate set/copyBag capacity stays within the canonical
  cardinality limits; the production canonicaliser's 16 KiB encoded-byte
  bound is a production-only boundary, checked against the contract;
* an operation either changes the affected records or is refused with the state
  unchanged;
* a deposit or withdrawal preserves the issuer supply, mint creates exactly the
  amount minted, and burn removes exactly the amount burned;
* branch merge keeps only pairwise-compatible footprints over versioned
  payment/purse/supply objects, and rejects a branch that reads a version the
  merge base has already consumed, even when the successor value would match;
* a split creates child payments whose masses add to the consumed payment;
* capability fields are checked before any record changes;
* the REV reserve accounting categories are disjoint and `R >= S + F + P` is
  preserved by funding, crediting, reserving and settlement.

The model abstracts identities, canonical encodings and gas; the production tie
is the emitted conformance corpus and the Rust/node tests named in the register
row. The mutant and falsifier for this row are the wrong-purse/extra-credit and
double-consumption transitions below.
-/

set_option autoImplicit false

namespace Rchain
namespace ERTP
open Rchain.Amount

noncomputable section

/-! ## Amount mass and the value-operation identities -/

/-- The finite mass of a value: a nat's number, a set's cardinality, or the sum
of a copy-bag's counts. This is the quantity supply conservation counts. -/
def mass : Value → Nat
  | .nat n => n
  | .set s => s.card
  | .copyBag m => m.sum (fun _ c => c)

lemma mass_add_some {a b c : Value} (h : Value.add a b = some c) :
    mass c = mass a + mass b := by
  cases a <;> cases b <;> simp [Value.add] at h
  · rename_i x y
    subst h
    rfl
  · rename_i s t
    by_cases hdisj : Disjoint s t
    · simp [Value.add, hdisj] at h
      subst h
      simp [mass, Finset.card_union_of_disjoint hdisj]
    · simp [Value.add, hdisj] at h
  · rename_i x y
    subst h
    simp [mass, Finsupp.sum_add_index']

lemma value_subtract_add {a b c : Value} (h : Value.subtract a b = some c) :
    Value.add c b = some a := by
  cases a <;> cases b <;> simp [Value.subtract] at h
  · rename_i x y
    by_cases hyx : y ≤ x
    · simp [hyx] at h
      subst h
      simp [Value.add, Nat.sub_add_cancel hyx]
    · simp [hyx] at h
  · rename_i s t
    by_cases hts : t ⊆ s
    · simp [hts] at h
      subst h
      simp [Value.add, Finset.sdiff_disjoint, Finset.sdiff_union_of_subset hts]
    · simp [hts] at h
  · rename_i x y
    by_cases hyx : y ≤ x
    · simp [hyx] at h
      subst h
      simp [Value.add, tsub_add_cancel_of_le hyx]
    · simp [hyx] at h

lemma mass_sub_some {a b c : Value} (h : Value.subtract a b = some c) :
    mass c = mass a - mass b := by
  have hadd := value_subtract_add h
  have hm := mass_add_some hadd
  omega

/-! ## Legacy sequential fixture (retained for capacity/merge proofs; not the authority model) -/

inductive Refusal where
  | notLive
  | slotOccupied
  | wrongBrand
  | kindMismatch
  | unauthenticated
  | badAuthority
  | algebraRefusal
  | invalidAmount
  | insufficient
  | reusedIdentity
  | busy
  | notStaged
  | wrongFacet
  deriving DecidableEq

structure Purse where
  id : Nat
  brand : Brand
  value : Value
  debit : Nat
  credit : Nat
  deriving DecidableEq

structure Payment where
  id : Nat
  brand : Brand
  value : Value
  consume : Nat
  deriving DecidableEq

inductive Slot where
  | vacant
  | live (p : Payment)
  | spent (id : Nat)
  deriving DecidableEq

structure Focus where
  purse : Purse
  payment : Slot
  otherPurses : List Purse
  otherPayments : List Slot
  deriving DecidableEq

def liveMass (b : Brand) : Slot → Nat
  | .live p => if p.brand = b then mass p.value else 0
  | .vacant => 0
  | .spent _ => 0

def purseMass (b : Brand) (p : Purse) : Nat :=
  if p.brand = b then mass p.value else 0

def supply (b : Brand) (s : Focus) : Nat :=
  purseMass b s.purse + liveMass b s.payment +
    (s.otherPurses.map (purseMass b)).sum +
    (s.otherPayments.map (liveMass b)).sum

def slotIdentity : Slot → Option Nat
  | .vacant => none
  | .live p => some p.id
  | .spent id => some id

def fresh (s : Focus) (id : Nat) : Bool :=
  !(id == s.purse.id ||
    s.otherPurses.any (fun p => p.id == id) ||
    (slotIdentity s.payment == some id) ||
    s.otherPayments.any (fun sl => slotIdentity sl == some id))

/-- A nat amount is representable when it fits the node's `i64` boundary; set and
copyBag values are representable in the abstract model (their canonical bounds
are checked by the native canonicaliser and the corpus). -/
def representable : Value → Bool
  | .nat n => n ≤ 9223372036854775807
  | .set _ => true
  | .copyBag _ => true

/-- A set's deposit is refused when the two live sets overlap; the amount
algebra's `Value.add` already returns none for that case. -/
def deposit (s : Focus) (credit consume : Nat) : Except Refusal Focus :=
  match s.payment with
  | .vacant | .spent _ => .error .notLive
  | .live p =>
    if p.brand ≠ s.purse.brand then .error .wrongBrand
    else if p.value.kind ≠ s.purse.brand.kind then .error .kindMismatch
    else if credit ≠ s.purse.credit ∨ consume ≠ p.consume then .error .badAuthority
    else match Value.add s.purse.value p.value with
      | none => .error .algebraRefusal
      | some combined =>
        if representable combined then
          .ok { s with
            purse := { s.purse with value := combined }
            payment := .spent p.id }
        else .error .invalidAmount

/-- A deposit from a live payment into a purse of another brand or with a bad
capability is refused and leaves every record unchanged. -/
def withdraw (s : Focus) (debit : Nat) (amount : Value) (id : Nat)
    (consume : Nat) : Except Refusal Focus :=
  match s.payment with
  | .live _ | .spent _ => .error .slotOccupied
  | .vacant =>
    if debit ≠ s.purse.debit then .error .badAuthority
    else if amount.kind ≠ s.purse.brand.kind then .error .kindMismatch
    else if !representable amount then .error .invalidAmount
    else match Value.subtract s.purse.value amount with
      | none => .error .insufficient
      | some left =>
        if fresh s id then
          .ok { s with
            purse := { s.purse with value := left }
            payment := .live ⟨id, s.purse.brand, amount, consume⟩ }
        else .error .reusedIdentity

/-- An issuer binding obtained from the registry, not from amount data. -/
structure IssuerBinding where
  issuer : Nat
  brand : Brand
  mintAuthority : Nat
  kind : AssetKind

def mint (s : Focus) (registry : IssuerBinding) (auth : Nat)
    (amount : Value) (id : Nat) (consume : Nat) : Except Refusal Focus :=
  match s.payment with
  | .live _ | .spent _ => .error .slotOccupied
  | .vacant =>
    if amount.kind ≠ registry.kind ∨ registry.kind ≠ s.purse.brand.kind then
      .error .kindMismatch
    else if auth ≠ registry.mintAuthority then .error .badAuthority
    else if !representable amount then .error .invalidAmount
    else if fresh s id then
      .ok { s with
        payment := .live ⟨id, registry.brand, amount, consume⟩ }
    else .error .reusedIdentity

def burn (s : Focus) (issuer : Nat) (brand : Brand) (consume : Nat) :
    Except Refusal Focus :=
  match s.payment with
  | .vacant | .spent _ => .error .notLive
  | .live p =>
    if p.brand ≠ brand then .error .wrongBrand
    else if consume ≠ p.consume then .error .badAuthority
    else .ok { s with payment := .spent p.id }

/-- A payment is split into two children whose values add to the original. The
split consumes the original payment in the same transition. -/
def split (s : Focus) (left right : Value) (leftId rightId : Nat)
    (leftConsume rightConsume : Nat) : Except Refusal Focus :=
  match s.payment with
  | .vacant | .spent _ => .error .notLive
  | .live p =>
    if left.kind ≠ p.value.kind ∨ right.kind ≠ p.value.kind then .error .kindMismatch
    else match Value.add left right with
      | none => .error .algebraRefusal
      | some total =>
        if total ≠ p.value then .error .algebraRefusal
        else if !(representable left && representable right) then .error .invalidAmount
        else if leftId = rightId || leftId = p.id || rightId = p.id ||
            !(fresh s leftId) || !(fresh s rightId) then .error .reusedIdentity
        else
          .ok { s with
            payment := .live ⟨leftId, p.brand, left, leftConsume⟩
            otherPayments := .live ⟨rightId, p.brand, right, rightConsume⟩ :: s.otherPayments }

/-- Two independent purse/payment cell pairs, as the Rholang contract has for
each purse and payment. An operation on one pair touches only that pair's
fields, so the two operations commute and a merge of their results is the
sequential composition of the two branches. -/
structure CellPair where
  left : Focus
  right : Focus
  deriving DecidableEq

def cellSupply (b : Brand) (p : CellPair) : Nat :=
  supply b p.left + supply b p.right

def depositLeft (p : CellPair) (credit consume : Nat) : Except Refusal CellPair :=
  match deposit p.left credit consume with
  | .error r => .error r
  | .ok left' => .ok { p with left := left' }

def depositRight (p : CellPair) (credit consume : Nat) : Except Refusal CellPair :=
  match deposit p.right credit consume with
  | .error r => .error r
  | .ok right' => .ok { p with right := right' }

/-- The model's refusal preservation is definitional: `observedState` returns
the pre-state on `.error`. It says what the model means by a refused step; it
is not an observation of production rollback, which is tested on the contract
and deploy paths separately. -/
def observedState (s : Focus) : Except Refusal Focus → Focus
  | .error _ => s
  | .ok t => t

/-! ## The surface theorems -/

theorem refusal_preserves_state (s : Focus) (why : Refusal) :
    observedState s (.error why) = s := rfl

theorem no_deposit_of_spent (s : Focus) (id : Nat) (c p : Nat)
    (h : s.payment = .spent id) : deposit s c p = .error .notLive := by
  simp [deposit, h]

theorem deposit_sound {s t : Focus} {c k : Nat} (h : deposit s c k = .ok t) :
    (∀ b, supply b t = supply b s) ∧
    deposit t c k = .error .notLive ∧
    (∀ b, b ≠ s.purse.brand → purseMass b t.purse = purseMass b s.purse) ∧
    t.otherPurses = s.otherPurses ∧ t.otherPayments = s.otherPayments := by
  cases hp : s.payment with
  | vacant => simp [deposit, hp] at h
  | spent id => simp [deposit, hp] at h
  | live p =>
    simp only [deposit, hp] at h
    by_cases hbrand : p.brand ≠ s.purse.brand
    · simp only [if_pos hbrand] at h; cases h
    · simp only [if_neg hbrand] at h
      by_cases hkind : p.value.kind ≠ s.purse.brand.kind
      · simp only [if_pos hkind] at h; cases h
      · simp only [if_neg hkind] at h
        by_cases hauth : c ≠ s.purse.credit ∨ k ≠ p.consume
        · simp only [if_pos hauth] at h; cases h
        · simp only [if_neg hauth] at h
          cases hval : Value.add s.purse.value p.value with
          | none => simp [hval] at h
          | some combined =>
            rw [hval] at h
            by_cases hrep : (representable combined) = true
            · simp only [hrep, if_true] at h
              cases h
              have hpb : p.brand = s.purse.brand := by
                by_contra hne; exact hbrand hne
              refine ⟨?_, ?_, ?_, rfl, rfl⟩
              · intro b
                by_cases hb : s.purse.brand = b
                · have hpb' : p.brand = b := by rw [hpb, hb]
                  simp [supply, purseMass, liveMass, hp, hb, hpb', mass_add_some hval]
                · have hb' : s.purse.brand ≠ b := by intro he; exact hb he
                  have hpb' : p.brand ≠ b := by intro he; apply hb'; rw [← he]; exact hpb.symm
                  simp [supply, purseMass, liveMass, hp, hb', hpb']
              · simp [deposit, hp]
              · intro b hb
                have hb' : s.purse.brand ≠ b := by intro he; exact hb he.symm
                simp [purseMass, hb']
            · have hrepf : representable combined = false := Bool.eq_false_iff.mpr hrep
              simp only [hrepf, Bool.false_eq_true, if_false] at h
              cases h

theorem withdraw_sound {s t : Focus} {debit : Nat} {amount : Value} {id consume : Nat}
    (h : withdraw s debit amount id consume = .ok t) :
    (∀ b, supply b t = supply b s) ∧
    t.payment = .live ⟨id, s.purse.brand, amount, consume⟩ ∧
    fresh s id = true ∧
    t.otherPurses = s.otherPurses ∧ t.otherPayments = s.otherPayments := by
  cases hp : s.payment with
  | live p => simp [withdraw, hp] at h
  | spent id => simp [withdraw, hp] at h
  | vacant =>
    simp only [withdraw, hp] at h
    by_cases hdebit : debit ≠ s.purse.debit
    · simp only [if_pos hdebit] at h; cases h
    · simp only [if_neg hdebit] at h
      by_cases hkind : amount.kind ≠ s.purse.brand.kind
      · simp only [if_pos hkind] at h; cases h
      · simp only [if_neg hkind] at h
        by_cases hrep : (!representable amount) = true
        · simp only [hrep, if_true] at h; cases h
        · simp only [hrep, if_false] at h
          cases hsub : Value.subtract s.purse.value amount with
          | none => simp [hsub] at h
          | some left =>
            rw [hsub] at h
            by_cases hfresh : (fresh s id) = true
            · simp only [hfresh, if_true] at h
              cases h
              refine ⟨?_, rfl, hfresh, rfl, rfl⟩
              intro b
              by_cases hb : s.purse.brand = b
              · simp [supply, purseMass, liveMass, hp, hb]
                have hm := mass_add_some (value_subtract_add hsub)
                omega
              · have hb' : s.purse.brand ≠ b := by intro he; exact hb he
                simp [supply, purseMass, liveMass, hp, hb']
            · have hfreshf : fresh s id = false := Bool.eq_false_iff.mpr hfresh
              simp only [hfreshf, Bool.false_eq_true, if_false] at h
              cases h


theorem deposit_requires_authority {s t : Focus} {c k : Nat}
    (h : deposit s c k = .ok t) :
    ∃ p : Payment, s.payment = .live p ∧ c = s.purse.credit ∧ k = p.consume := by
  cases hp : s.payment with
  | vacant => simp [deposit, hp] at h
  | spent id => simp [deposit, hp] at h
  | live p =>
    simp only [deposit, hp] at h
    by_cases hbrand : p.brand ≠ s.purse.brand
    · simp only [if_pos hbrand] at h; cases h
    · simp only [if_neg hbrand] at h
      by_cases hkind : p.value.kind ≠ s.purse.brand.kind
      · simp only [if_pos hkind] at h; cases h
      · simp only [if_neg hkind] at h
        by_cases hcap : c ≠ s.purse.credit ∨ k ≠ p.consume
        · simp only [if_pos hcap] at h; cases h
        · have hc : c = s.purse.credit := by
            by_contra hne; exact hcap (Or.inl hne)
          have hk : k = p.consume := by
            by_contra hne; exact hcap (Or.inr hne)
          exact ⟨p, rfl, hc, hk⟩

theorem withdraw_requires_authority {s t : Focus} {debit : Nat} {amount : Value}
    {id consume : Nat}
    (h : withdraw s debit amount id consume = .ok t) :
    s.payment = .vacant ∧ debit = s.purse.debit := by
  cases hp : s.payment with
  | live p => simp [withdraw, hp] at h
  | spent id => simp [withdraw, hp] at h
  | vacant =>
    simp only [withdraw, hp] at h
    by_cases hdebit : debit ≠ s.purse.debit
    · simp only [if_pos hdebit] at h; cases h
    · have hd : debit = s.purse.debit := by
        by_contra hne; exact hdebit hne
      exact ⟨rfl, hd⟩

theorem mint_supply {s t : Focus} {r : IssuerBinding} {auth : Nat}
    {amount : Value} {id consume : Nat} (h : mint s r auth amount id consume = .ok t) :
    auth = r.mintAuthority ∧ fresh s id = true ∧
    (∀ b, supply b t = supply b s +
      (if r.brand = b then mass amount else 0)) := by
  cases hp : s.payment with
  | live p => simp [mint, hp] at h
  | spent id => simp [mint, hp] at h
  | vacant =>
    simp only [mint, hp] at h
    by_cases hkind : amount.kind ≠ r.kind ∨ r.kind ≠ s.purse.brand.kind
    · simp only [if_pos hkind] at h; cases h
    · simp only [if_neg hkind] at h
      by_cases hauth : auth ≠ r.mintAuthority
      · simp only [if_pos hauth] at h; cases h
      · simp only [if_neg hauth] at h
        by_cases hrep : (!representable amount) = true
        · simp only [hrep, if_true] at h; cases h
        · simp only [hrep, if_false] at h
          by_cases hfresh : (fresh s id) = true
          · simp only [hfresh, if_true] at h
            cases h
            refine ⟨by_contra (fun hne => hauth hne), hfresh, ?_⟩
            intro b
            by_cases hb : r.brand = b
            · simp [supply, purseMass, liveMass, hp, hb]
              omega
            · have hb' : r.brand ≠ b := by intro he; exact hb he
              simp [supply, purseMass, liveMass, hp, hb']
          · have hfreshf : fresh s id = false := Bool.eq_false_iff.mpr hfresh
            simp only [hfreshf, Bool.false_eq_true, if_false] at h
            cases h

theorem burn_supply {s t : Focus} {p : Payment} {issuer : Nat} {brand : Brand} {consume : Nat}
    (hp : s.payment = .live p) (h : burn s issuer brand consume = .ok t) :
    consume = p.consume ∧
    (∀ b, supply b t + (if p.brand = b then mass p.value else 0) = supply b s) := by
  simp only [burn, hp] at h
  by_cases hbrand : p.brand ≠ brand
  · simp only [if_pos hbrand] at h; cases h
  · simp only [if_neg hbrand] at h
    by_cases hauth : consume ≠ p.consume
    · simp only [if_pos hauth] at h; cases h
    · simp only [if_neg hauth] at h
      cases h
      refine ⟨by_contra (fun hne => hauth hne), ?_⟩
      intro b
      by_cases hb : p.brand = b
      · simp [supply, purseMass, liveMass, hp, hb]
        omega
      · have hb' : p.brand ≠ b := by intro he; exact hb he
        simp [supply, purseMass, liveMass, hp, hb']

theorem split_sound {s t : Focus} {left right : Value} {leftId rightId : Nat}
    {leftConsume rightConsume : Nat}
    (h : split s left right leftId rightId leftConsume rightConsume = .ok t) :
    (∀ b, supply b t = supply b s) ∧
    t.otherPurses = s.otherPurses := by
  cases hp : s.payment with
  | vacant => simp [split, hp] at h
  | spent id => simp [split, hp] at h
  | live p =>
    simp only [split, hp] at h
    by_cases hkind : left.kind ≠ p.value.kind ∨ right.kind ≠ p.value.kind
    · simp only [if_pos hkind] at h; cases h
    · simp only [if_neg hkind] at h
      cases hval : Value.add left right with
      | none => simp [hval] at h
      | some total =>
        rw [hval] at h
        by_cases htotal : total ≠ p.value
        · simp only [if_pos htotal] at h; cases h
        · simp only [if_neg htotal] at h
          by_cases hrep : (representable left && representable right) = true
          · simp only [hrep, Bool.not_true, Bool.false_eq_true, if_false] at h
            by_cases hfresh : (leftId = rightId || leftId = p.id || rightId = p.id ||
                !(fresh s leftId) || !(fresh s rightId)) = true
            · simp only [if_pos hfresh] at h; cases h
            · have hfreshf : (leftId = rightId || leftId = p.id || rightId = p.id ||
                  !(fresh s leftId) || !(fresh s rightId)) = false :=
                Bool.eq_false_iff.mpr hfresh
              simp only [hfreshf, Bool.false_eq_true, if_false] at h
              cases h
              refine ⟨?_, rfl⟩
              intro b
              by_cases hb : p.brand = b
              · have htot : total = p.value := by
                  by_contra hne; exact htotal hne
                have hmass := mass_add_some hval
                have hpm : mass p.value = mass left + mass right := by
                  rw [← htot]; exact hmass
                simp [supply, purseMass, liveMass, hp, hb, hpm]
                omega
              · have hb' : p.brand ≠ b := by intro he; exact hb he
                simp [supply, purseMass, liveMass, hp, hb']
          · have hrepf : (representable left && representable right) = false :=
              Bool.eq_false_iff.mpr hrep
            simp only [hrepf, Bool.not_false, if_true] at h
            cases h

/-- Independent deposits on two cell pairs commute: if the left branch then
the right branch succeeds, the right branch then the left branch yields the
same merged state. -/
theorem independent_deposits_commute {p q r : CellPair} {c1 k1 c2 k2 : Nat}
    (h1 : depositLeft p c1 k1 = .ok q)
    (h2 : depositRight q c2 k2 = .ok r) :
    ∃ m, depositRight p c2 k2 = .ok m ∧ depositLeft m c1 k1 = .ok r := by
  unfold depositLeft at h1
  cases hl : deposit p.left c1 k1 with
  | error e => simp [hl] at h1
  | ok l =>
    simp [hl] at h1
    subst h1
    unfold depositRight at h2
    cases hr : deposit p.right c2 k2 with
    | error e => simp [hr] at h2
    | ok rr =>
      simp [hr] at h2
      refine ⟨{ p with right := rr }, ?_, ?_⟩
      · simp [depositRight, hr]
      · simp [depositLeft, hl, h2]

/-- The merged state of two successful independent deposits preserves total
supply on both cells. -/
theorem independent_deposits_preserve_supply {p q r : CellPair}
    {c1 k1 c2 k2 : Nat}
    (h1 : depositLeft p c1 k1 = .ok q)
    (h2 : depositRight q c2 k2 = .ok r) :
    ∀ b, cellSupply b r = cellSupply b p := by
  unfold depositLeft at h1
  cases hl : deposit p.left c1 k1 with
  | error e => simp [hl] at h1
  | ok l =>
    simp [hl] at h1
    subst h1
    unfold depositRight at h2
    cases hr : deposit p.right c2 k2 with
    | error e => simp [hr] at h2
    | ok rr =>
      simp [hr] at h2
      have hs1 := (deposit_sound hl).1
      have hs2 := (deposit_sound hr).1
      intro b
      subst h2
      simp [cellSupply, hs1, hs2]

/-! ## REV reserve backing -/

structure RevState where
  reserve : Nat
  spendable : Nat
  funding : Nat
  pending : Nat
  deriving DecidableEq

def RevBacked (s : RevState) : Prop :=
  s.spendable + s.funding + s.pending ≤ s.reserve

inductive RevStep : RevState → RevState → Prop
  | fund (s : RevState) (a : Nat)
      (h : s.spendable + s.funding + s.pending + a ≤ s.reserve) :
      RevStep s { s with funding := s.funding + a }
  | credit (s : RevState) (a : Nat) (h : a ≤ s.funding) :
      RevStep s { s with funding := s.funding - a, spendable := s.spendable + a }
  | redeem (s : RevState) (a : Nat) (h : a ≤ s.spendable) :
      RevStep s { s with spendable := s.spendable - a, pending := s.pending + a }
  | settle (s : RevState) (a : Nat) (h : a ≤ s.pending) :
      RevStep s { s with reserve := s.reserve - a, pending := s.pending - a }

theorem rev_step_preserves {s t : RevState} (h : RevStep s t) (hb : RevBacked s) :
    RevBacked t := by
  cases h <;> simp [RevBacked] at hb ⊢ <;> omega

/-! ## Issuer capacity (mint/burn limits) -/

def maxAmount : Nat := 9223372036854775807

/-- The aggregate set/bag cardinality bounds. The production canonicaliser also enforces a 16 KiB
encoded-byte bound on the full aggregate; that byte bound is production-only and has a contract
boundary test rather than a model witness. -/
def maxSetElements : Nat := 256
def maxBagLabels : Nat := 256

def boundedBag (m : Ground →₀ Nat) : Bool :=
  m.support.toList.all (fun g => decide (m g ≤ maxAmount)) &&
    decide (m.support.card ≤ maxBagLabels)

inductive CapacityOp where
  | mint (v : Value)
  | burn (v : Value)
  deriving DecidableEq

structure Capacity where
  natTotal : Nat
  setIssued : Finset Ground
  bagCounts : Ground →₀ Nat

def capacityStep (c : Capacity) : CapacityOp → Except Refusal Capacity
  | .mint (.nat n) =>
    if c.natTotal + n ≤ maxAmount then
      .ok { c with natTotal := c.natTotal + n }
    else .error .invalidAmount
  | .mint (.set s) =>
    if Disjoint c.setIssued s ∧ (c.setIssued ∪ s).card ≤ maxSetElements then
      .ok { c with setIssued := c.setIssued ∪ s }
    else .error .algebraRefusal
  | .mint (.copyBag m) =>
    if boundedBag (c.bagCounts + m) = true then
      .ok { c with bagCounts := c.bagCounts + m }
    else .error .invalidAmount
  | .burn (.nat n) =>
    if n ≤ c.natTotal then
      .ok { c with natTotal := c.natTotal - n }
    else .error .insufficient
  | .burn (.set s) =>
    if s ⊆ c.setIssued then
      .ok { c with setIssued := c.setIssued \ s }
    else .error .insufficient
  | .burn (.copyBag m) =>
    if m ≤ c.bagCounts then
      .ok { c with bagCounts := c.bagCounts - m }
    else .error .insufficient

def mint_ok (c : Capacity) (v : Value) (t : Capacity) : Prop :=
  match v with
  | .nat n => t.natTotal = c.natTotal + n ∧ t.natTotal ≤ maxAmount
  | .set s =>
    Disjoint c.setIssued s ∧ (c.setIssued ∪ s).card ≤ maxSetElements ∧
      t.setIssued = c.setIssued ∪ s
  | .copyBag m => boundedBag (c.bagCounts + m) = true ∧ t.bagCounts = c.bagCounts + m

def burn_ok (c : Capacity) (v : Value) (t : Capacity) : Prop :=
  match v with
  | .nat n => n ≤ c.natTotal ∧ t.natTotal = c.natTotal - n
  | .set s => s ⊆ c.setIssued ∧ t.setIssued = c.setIssued \ s
  | .copyBag m => m ≤ c.bagCounts ∧ t.bagCounts = c.bagCounts - m

theorem capacity_mint_sound {c t : Capacity} {v : Value}
    (h : capacityStep c (.mint v) = .ok t) : mint_ok c v t := by
  cases v with
  | nat n =>
    simp only [capacityStep] at h
    split at h
    · rename_i hbound
      cases h
      simp [mint_ok, hbound]
    · cases h
  | set s =>
    simp only [capacityStep] at h
    split at h
    · rename_i hbound
      cases h
      exact ⟨hbound.1, hbound.2, rfl⟩
    · cases h
  | copyBag m =>
    simp only [capacityStep] at h
    split at h
    · rename_i hbounded
      cases h
      simp [mint_ok, hbounded]
    · cases h

theorem capacity_burn_sound {c t : Capacity} {v : Value}
    (h : capacityStep c (.burn v) = .ok t) : burn_ok c v t := by
  cases v with
  | nat n =>
    simp only [capacityStep] at h
    split at h
    · rename_i hle
      cases h
      simp [burn_ok, hle]
    · cases h
  | set s =>
    simp only [capacityStep] at h
    split at h
    · rename_i hsub
      cases h
      simp [burn_ok, hsub]
    · cases h
  | copyBag m =>
    simp only [capacityStep] at h
    split at h
    · rename_i hle
      cases h
      simp [burn_ok, hle]
    · cases h

/-! ## Total amount algebra and interface facts -/

def totalAlgebra_statement : Prop :=
  Nonempty (TotalAlgebra.AmountAlgebra Nat) ∧
  Nonempty (TotalAlgebra.AmountAlgebra (Ground →₀ Nat)) ∧
  (∀ b : Brand,
    Nonempty (TotalAlgebra.AmountAlgebra
      (TotalAlgebra.AmountAlgebra.FixedBrand Brand Nat b))) ∧
  (∀ (x y : Ground →₀ Nat),
    TotalAlgebra.AmountAlgebra.IsSet x →
    TotalAlgebra.AmountAlgebra.IsSet y →
    (TotalAlgebra.AmountAlgebra.IsSet (x + y) ↔
      ∀ a, x a = 0 ∨ y a = 0)) ∧
  (∃ s t u : Finset Ground, s ∪ t = s ∪ u ∧ t ≠ u) ∧
  (∀ n : Nat, 1 < n →
    ∃ a b : Nat, a ≠ 0 ∧ b ≠ 0 ∧ TotalAlgebra.AmountAlgebra.wrapAdd n a b = 0) ∧
  (∀ m : Nat,
    TotalAlgebra.AmountAlgebra.capAdd m m 0 = TotalAlgebra.AmountAlgebra.capAdd m m 1 ∧ (0 : Nat) ≠ 1)

theorem total_algebra_holds : totalAlgebra_statement := by
  refine ⟨⟨inferInstance⟩, ⟨inferInstance⟩, ?_, ?_, ?_, ?_, ?_⟩
  · intro b; exact ⟨inferInstance⟩
  · intro x y hx hy; exact TotalAlgebra.AmountAlgebra.set_interface_disjoint x y hx hy
  · exact TotalAlgebra.AmountAlgebra.plain_union_not_cancellative
  · intro n hn; exact TotalAlgebra.AmountAlgebra.wrapping_not_conical hn
  · intro m; exact TotalAlgebra.AmountAlgebra.capping_not_cancellative m

/-! ## Branch merge over versioned objects

A branch operation reads a version of each object it touches and installs fresh
successors. Two branches from one base therefore name the same key only when
they read the same base version. The merge rule keeps a pairwise compatible set
of branch footprints; an operation on one object version excludes every other
branch operation on that version, even when both would write the same amount.
This is the ERTP obligation over Law 9's event-log conflict rule: it does not
define a second merge algorithm.
-/

inductive ObjectKind where
  | payment
  | purse
  | supply
  | reserve
  | claim
  deriving DecidableEq

structure ObjectKey where
  kind : ObjectKind
  id : Nat
  version : Nat
  deriving DecidableEq

abbrev Footprint := Finset ObjectKey

def objectKey (kind : ObjectKind) (id version : Nat) : ObjectKey :=
  ⟨kind, id, version⟩

def Compatible (a b : Footprint) : Prop := a ∩ b = ∅

def Kept (branches : List Footprint) : Prop := branches.Pairwise Compatible

theorem compatible_pair_kept {a b : Footprint} (h : Compatible a b) : Kept [a, b] := by
  simp [Kept, List.Pairwise, h]

theorem incompatible_pair_not_kept {a b : Footprint} (h : ¬ Compatible a b) :
    ¬ Kept [a, b] := by
  intro hk
  simp [Kept, List.Pairwise] at hk
  exact h hk

/-- A merge base has already consumed the versions in `base`. A branch may be
kept only if every key it reads is still a live version there. A branch based
on an older state that reads a key the base consumed is rejected as a whole,
including when its successor value would look identical to the base's. -/
def KeptOverBase (base : Footprint) (branches : List Footprint) : Prop :=
  Kept branches ∧ ∀ branch ∈ branches, Compatible base branch

theorem branch_after_base_change_not_kept {base branch : Footprint}
    (h : ¬ Compatible base branch) : ¬ KeptOverBase base [branch] := by
  intro hk
  exact h (hk.2 branch (by simp))

theorem incompatible_of_common {a b : Footprint} {k : ObjectKey}
    (ha : k ∈ a) (hb : k ∈ b) : ¬ Compatible a b := by
  intro h
  have hk : k ∈ a ∩ b := Finset.mem_inter.mpr ⟨ha, hb⟩
  rw [h] at hk
  simp at hk

/-- A payment operation consumes one payment version. A second branch operation
on that payment cannot be kept with it. -/
def paymentFootprint (version payment : Nat) : Footprint :=
  {objectKey .payment payment version}

/-- A deposit touches the consumed payment and the credited purse. -/
def depositFootprint (version payment purse : Nat) : Footprint :=
  {objectKey .payment payment version, objectKey .purse purse version}

/-- Mint and burn touch the issuer's one supply version; a new payment is fresh
and is not a base object, so it is not in the read footprint. -/
def mintFootprint (version issuer : Nat) : Footprint :=
  {objectKey .supply issuer version}

def burnFootprint (version payment issuer : Nat) : Footprint :=
  {objectKey .payment payment version, objectKey .supply issuer version}

/-- Split consumes the original payment and creates fresh children. -/
def splitFootprint (version payment : Nat) : Footprint :=
  {objectKey .payment payment version}

/-- A REV settlement consumes a claim and moves the shared reserve accounting. -/
def redeemFootprint (version claim reserve : Nat) : Footprint :=
  {objectKey .claim claim version, objectKey .reserve reserve version}

theorem same_payment_deposits_incompatible (version payment purseA purseB : Nat) :
    ¬ Compatible (depositFootprint version payment purseA)
        (depositFootprint version payment purseB) := by
  apply incompatible_of_common (k := objectKey .payment payment version)
  · simp [depositFootprint]
  · simp [depositFootprint]

theorem same_purse_deposits_incompatible (version paymentA paymentB purse : Nat) :
    ¬ Compatible (depositFootprint version paymentA purse)
        (depositFootprint version paymentB purse) := by
  apply incompatible_of_common (k := objectKey .purse purse version)
  · simp [depositFootprint]
  · simp [depositFootprint]

theorem different_deposits_compatible (version paymentA paymentB purseA purseB : Nat)
    (hpay : paymentA ≠ paymentB) (hpurse : purseA ≠ purseB) :
    Compatible (depositFootprint version paymentA purseA)
      (depositFootprint version paymentB purseB) := by
  rw [Compatible, Finset.eq_empty_iff_forall_not_mem]
  intro k hk
  simp only [depositFootprint, Finset.mem_inter, Finset.mem_insert,
    Finset.mem_singleton] at hk
  rcases hk with ⟨hkL, hkR⟩
  rcases hkL with rfl | rfl <;> rcases hkR with h | h <;>
    simp_all [objectKey]

theorem stale_deposit_over_base_not_kept (version payment purseA purseB : Nat) :
    ¬ KeptOverBase (depositFootprint version payment purseA)
        [depositFootprint version payment purseB] := by
  apply branch_after_base_change_not_kept
  exact same_payment_deposits_incompatible version payment purseA purseB

theorem independent_deposit_over_base_kept (version paymentA paymentB purseA purseB : Nat)
    (hpay : paymentA ≠ paymentB) (hpurse : purseA ≠ purseB) :
    KeptOverBase (depositFootprint version paymentA purseA)
      [depositFootprint version paymentB purseB] := by
  refine ⟨by simp [Kept, List.Pairwise], ?_⟩
  intro branch hbranch
  simp at hbranch
  subst hbranch
  exact different_deposits_compatible version paymentA paymentB purseA purseB hpay hpurse

theorem concurrent_mints_incompatible (version issuer : Nat) :
    ¬ Compatible (mintFootprint version issuer) (mintFootprint version issuer) := by
  apply incompatible_of_common (k := objectKey .supply issuer version)
  · simp [mintFootprint]
  · simp [mintFootprint]

theorem stale_mint_over_base_not_kept (version issuer : Nat) :
    ¬ KeptOverBase (mintFootprint version issuer) [mintFootprint version issuer] := by
  apply branch_after_base_change_not_kept
  exact concurrent_mints_incompatible version issuer


theorem concurrent_burns_incompatible (version payment issuer : Nat) :
    ¬ Compatible (burnFootprint version payment issuer)
        (burnFootprint version payment issuer) := by
  apply incompatible_of_common (k := objectKey .payment payment version)
  · simp [burnFootprint]
  · simp [burnFootprint]

theorem concurrent_splits_incompatible (version payment : Nat) :
    ¬ Compatible (splitFootprint version payment) (splitFootprint version payment) := by
  apply incompatible_of_common (k := objectKey .payment payment version)
  · simp [splitFootprint]
  · simp [splitFootprint]

theorem concurrent_redeems_incompatible (version claim reserve : Nat) :
    ¬ Compatible (redeemFootprint version claim reserve)
        (redeemFootprint version claim reserve) := by
  apply incompatible_of_common (k := objectKey .claim claim version)
  · simp [redeemFootprint]
  · simp [redeemFootprint]

def merge_statement : Prop :=
  (∀ a b : Footprint, Compatible a b → Kept [a, b]) ∧
  (∀ a b : Footprint, ¬ Compatible a b → ¬ Kept [a, b]) ∧
  (∀ version payment purseA purseB,
    ¬ Compatible (depositFootprint version payment purseA)
        (depositFootprint version payment purseB)) ∧
  (∀ version paymentA paymentB purse,
    ¬ Compatible (depositFootprint version paymentA purse)
        (depositFootprint version paymentB purse)) ∧
  (∀ version paymentA paymentB purseA purseB,
    paymentA ≠ paymentB → purseA ≠ purseB →
    Compatible (depositFootprint version paymentA purseA)
      (depositFootprint version paymentB purseB)) ∧
  (∀ version issuer,
    ¬ Compatible (mintFootprint version issuer) (mintFootprint version issuer)) ∧
  (∀ version payment issuer,
    ¬ Compatible (burnFootprint version payment issuer)
        (burnFootprint version payment issuer)) ∧
  (∀ version payment,
    ¬ Compatible (splitFootprint version payment) (splitFootprint version payment)) ∧
  (∀ version claim reserve,
    ¬ Compatible (redeemFootprint version claim reserve)
        (redeemFootprint version claim reserve)) ∧
  (∀ version payment purseA purseB,
    ¬ KeptOverBase (depositFootprint version payment purseA)
        [depositFootprint version payment purseB]) ∧
  (∀ version paymentA paymentB purseA purseB,
    paymentA ≠ paymentB → purseA ≠ purseB →
    KeptOverBase (depositFootprint version paymentA purseA)
      [depositFootprint version paymentB purseB]) ∧
  (∀ version issuer,
    ¬ KeptOverBase (mintFootprint version issuer) [mintFootprint version issuer])

theorem merge_statement_holds : merge_statement := by
  refine ⟨?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
  · intro a b h; exact compatible_pair_kept h
  · intro a b h; exact incompatible_pair_not_kept h
  · intro version payment purseA purseB
    exact same_payment_deposits_incompatible version payment purseA purseB
  · intro version paymentA paymentB purse
    exact same_purse_deposits_incompatible version paymentA paymentB purse
  · intro version paymentA paymentB purseA purseB hpay hpurse
    exact different_deposits_compatible version paymentA paymentB purseA purseB hpay hpurse
  · intro version issuer
    exact concurrent_mints_incompatible version issuer
  · intro version payment issuer
    exact concurrent_burns_incompatible version payment issuer
  · intro version payment
    exact concurrent_splits_incompatible version payment
  · intro version claim reserve
    exact concurrent_redeems_incompatible version claim reserve
  · intro version payment purseA purseB
    exact stale_deposit_over_base_not_kept version payment purseA purseB
  · intro version paymentA paymentB purseA purseB hpay hpurse
    exact independent_deposit_over_base_kept version paymentA paymentB purseA purseB hpay hpurse
  · intro version issuer
    exact stale_mint_over_base_not_kept version issuer

/-! ## Issuer-owned records, payment identities and checked algebras

This is the authoritative ERTP state model replacing the payment-carried-value
model above. A payment is an identity/claim presented to the issuer; the
issuer's record holds the amount, liveness and consumption authority. The
payment's `allegedValue` is never read by an operation. The checked algebra is
shared by purse-credit and issuer-supply steps, so a value a holding accepts is
exactly a value supply accepts. -/

inductive RecordState where
  | staged
  | live
  | spent
  | pending
  deriving DecidableEq

structure IssuerRecord where
  id : Nat
  issuer : Nat
  brand : Brand
  value : Value
  state : RecordState
  consume : Nat
  guard : Nat
  deriving DecidableEq

structure ClaimIdentity where
  recordId : Nat
  issuer : Nat
  brand : Brand
  guard : Nat
  deriving DecidableEq

/-- A payment claim is an identity plus untrusted data. No operation reads
`allegedValue`; it exists so the theorems can show a quoted amount is ignored. -/
structure PaymentClaim where
  identity : ClaimIdentity
  allegedValue : Option Value
  deriving DecidableEq

inductive RSlot where
  | vacant
  | present (r : IssuerRecord)
  deriving DecidableEq

structure RFocus where
  purse : Purse
  record : RSlot
  otherPurses : List Purse
  otherRecords : List RSlot
  deriving DecidableEq

def recordMass (b : Brand) : RSlot → Nat
  | .vacant => 0
  | .present r => if r.state = .live ∧ r.brand = b then mass r.value else 0

def rSupply (b : Brand) (s : RFocus) : Nat :=
  purseMass b s.purse + recordMass b s.record +
    (s.otherPurses.map (purseMass b)).sum +
    (s.otherRecords.map (recordMass b)).sum

def recordIdentity (r : IssuerRecord) : Nat := r.id

def rFresh (s : RFocus) (id : Nat) : Bool :=
  !(id == s.purse.id ||
    s.otherPurses.any (fun p => p.id == id) ||
    (match s.record with | .present r => r.id == id | .vacant => false) ||
    s.otherRecords.any (fun sl => match sl with
      | .present r => r.id == id
      | .vacant => false))

def claimMatches (r : IssuerRecord) (c : ClaimIdentity) (issuer : Nat) : Bool :=
  r.id == c.recordId && r.issuer == issuer && c.issuer == issuer &&
    r.brand == c.brand && c.guard == r.guard

/-- The checked partial algebra used by both holdings and issuer supply. -/
def withinBounds : Value → Bool
  | .nat n => decide (n ≤ maxAmount)
  | .set s => decide (s.card ≤ maxSetElements)
  | .copyBag m => boundedBag m

noncomputable def checkedAdd : Value → Value → Option Value
  | .nat x, .nat y =>
      if x + y ≤ maxAmount then some (.nat (x + y)) else none
  | .set x, .set y =>
      if Disjoint x y ∧ (x ∪ y).card ≤ maxSetElements then some (.set (x ∪ y)) else none
  | .copyBag x, .copyBag y =>
      if boundedBag (x + y) = true then some (.copyBag (x + y)) else none
  | _, _ => none

noncomputable def checkedSubtract : Value → Value → Option Value
  | .nat x, .nat y => if y ≤ x then some (.nat (x - y)) else none
  | .set x, .set y => if y ⊆ x then some (.set (x \ y)) else none
  | .copyBag x, .copyBag y => if y ≤ x then some (.copyBag (x - y)) else none
  | _, _ => none

def algebraZero : AssetKind → Value
  | .nat => .nat 0
  | .set => .set ∅
  | .copyBag => .copyBag 0

theorem checked_add_sound {a b c : Value} (h : checkedAdd a b = some c) :
    Value.add a b = some c ∧ withinBounds c = true := by
  cases a <;> cases b <;> simp [checkedAdd, Value.add, withinBounds] at h ⊢
  case nat.nat x y =>
    rcases h with ⟨hle, rfl⟩
    simp [hle]
  case set.set x y =>
    rcases h with ⟨hcond, rfl⟩
    exact ⟨by simp [Value.add, hcond.1], by simpa [withinBounds] using hcond.2⟩
  case copyBag.copyBag x y =>
    rcases h with ⟨hb, rfl⟩
    simp [hb]

theorem checked_subtract_sound {a b c : Value} (h : checkedSubtract a b = some c) :
    Value.subtract a b = some c := by
  cases a <;> cases b <;> simp [checkedSubtract, Value.subtract] at h ⊢
  case nat.nat x y =>
    rcases h with ⟨hxy, rfl⟩
    simp [hxy]
  case set.set x y =>
    rcases h with ⟨hxy, rfl⟩
    simp [hxy]
  case copyBag.copyBag x y =>
    rcases h with ⟨hxy, rfl⟩
    simp [hxy]

theorem checked_add_mass {a b c : Value} (h : checkedAdd a b = some c) :
    mass c = mass a + mass b := by
  exact mass_add_some (checked_add_sound h).1

theorem checked_subtract_mass {a b c : Value} (h : checkedSubtract a b = some c) :
    mass a = mass c + mass b := by
  have hadd := value_subtract_add (checked_subtract_sound h)
  have hm := mass_add_some hadd
  omega

theorem checked_add_nat_overflow {x y : Nat} (h : maxAmount < x + y) :
    checkedAdd (.nat x) (.nat y) = none := by
  simp [checkedAdd, Nat.not_le.mpr h]

theorem checked_add_set_overlap_refused {s t : Finset Ground} (h : ¬ Disjoint s t) :
    checkedAdd (.set s) (.set t) = none := by
  simp [checkedAdd, h]

theorem checked_add_one_sided_zero (v : Value) (h : withinBounds v = true) :
    checkedAdd v (algebraZero v.kind) = some v := by
  cases v with
  | nat n =>
      simp [withinBounds, algebraZero, Value.kind, checkedAdd] at h ⊢
      exact h
  | set s =>
      simp [withinBounds, algebraZero, Value.kind, checkedAdd, Disjoint] at h ⊢
      simpa [withinBounds] using h
  | copyBag m =>
      simp [withinBounds, algebraZero, Value.kind, checkedAdd, boundedBag] at h ⊢
      have hm : m + 0 = m := by ext g; simp
      simpa [hm] using h

theorem checked_add_zero_both (v : Value) (h : withinBounds v = true) :
    checkedAdd (algebraZero v.kind) v = some v ∧
    checkedAdd v (algebraZero v.kind) = some v := by
  constructor
  · cases v with
    | nat n =>
        simp [withinBounds, algebraZero, Value.kind, checkedAdd] at h ⊢
        exact h
    | set s =>
        simp [withinBounds, algebraZero, Value.kind, checkedAdd, Disjoint] at h ⊢
        constructor
        · intro x hx _; exact hx
        · simpa [withinBounds] using h
    | copyBag m =>
        simp [withinBounds, algebraZero, Value.kind, checkedAdd, boundedBag] at h ⊢
        have hm : (0 : Ground →₀ ℕ) + m = m := by ext g; simp
        simpa [hm] using h
  · exact checked_add_one_sided_zero v h

theorem checked_subtract_not_contained {x y : Value} (h : Value.le y x = false) :
    checkedSubtract x y = none := by
  cases x <;> cases y <;> simp [checkedSubtract, Value.le] at h ⊢
  all_goals assumption

/-! ### Queries and the issuer record -/

def queryAmount (s : RFocus) (issuer : Nat) (c : PaymentClaim) : Except Refusal Value :=
  match s.record with
  | .vacant => .error .notLive
  | .present r =>
      if !claimMatches r c.identity issuer then .error .unauthenticated
      else match r.state with
        | .live => .ok r.value
        | .staged => .error .notLive
        | .spent => .error .notLive
        | .pending => .error .busy

def queryStep (s : RFocus) (issuer : Nat) (c : PaymentClaim) : Except Refusal RFocus :=
  match queryAmount s issuer c with
  | .ok _ => .ok s
  | .error e => .error e

theorem query_ignores_alleged (s : RFocus) (issuer : Nat) (c : PaymentClaim)
    (v : Option Value) :
    queryAmount s issuer { c with allegedValue := v } = queryAmount s issuer c := rfl

theorem query_never_consumes (s : RFocus) (issuer : Nat) (c : PaymentClaim)
    (t : RFocus) (h : queryStep s issuer c = .ok t) : t = s := by
  unfold queryStep at h
  split at h
  · cases h; rfl
  · cases h

theorem query_wrong_guard_refused (s : RFocus) (issuer : Nat) (r : IssuerRecord)
    (c : PaymentClaim) (hs : s.record = .present r)
    (hident : c.identity.recordId = r.id ∧ c.identity.issuer = issuer ∧
      c.identity.brand = r.brand ∧ c.identity.guard ≠ r.guard) :
    queryAmount s issuer c = .error .unauthenticated := by
  rcases hident with ⟨hid, hiss, hbr, hguard⟩
  simp [queryAmount, hs, claimMatches, hid, hiss, hbr, hguard]

theorem query_spent_refused (s : RFocus) (issuer : Nat) (r : IssuerRecord)
    (c : PaymentClaim) (hs : s.record = .present r)
    (hm : claimMatches r c.identity issuer = true)
    (hst : r.state = .spent) :
    queryAmount s issuer c = .error .notLive := by
  simp [queryAmount, hs, hm, hst]

theorem query_empty_live_ok (s : RFocus) (issuer : Nat) (r : IssuerRecord)
    (c : PaymentClaim) (hs : s.record = .present r)
    (hm : claimMatches r c.identity issuer = true)
    (hst : r.state = .live) :
    queryAmount s issuer c = .ok r.value := by
  simp [queryAmount, hs, hm, hst]

/-! ### Operations over issuer records -/

noncomputable def rdeposit (s : RFocus) (issuer : Nat) (c : PaymentClaim)
    (credit consume : Nat) : Except Refusal RFocus :=
  match s.record with
  | .vacant => .error .notLive
  | .present r =>
      if !claimMatches r c.identity issuer then .error .unauthenticated
      else if r.state ≠ .live then .error .notLive
      else if r.brand ≠ s.purse.brand then .error .wrongBrand
      else if r.value.kind ≠ s.purse.brand.kind then .error .kindMismatch
      else if credit ≠ s.purse.credit ∨ consume ≠ r.consume then .error .badAuthority
      else match checkedAdd s.purse.value r.value with
        | none => .error .algebraRefusal
        | some combined =>
            .ok { s with
              purse := { s.purse with value := combined }
              record := .present { r with state := .spent } }

theorem rdeposit_ignores_alleged (s : RFocus) (issuer : Nat) (c : PaymentClaim)
    (v : Option Value) (credit consume : Nat) :
    rdeposit s issuer { c with allegedValue := v } credit consume =
      rdeposit s issuer c credit consume := rfl

theorem rdeposit_uses_record_value {s t : RFocus} {issuer : Nat} {c : PaymentClaim}
    {credit consume : Nat} {r : IssuerRecord}
    (hs : s.record = .present r) (h : rdeposit s issuer c credit consume = .ok t) :
    ∃ combined, checkedAdd s.purse.value r.value = some combined ∧
      t.purse.value = combined := by
  unfold rdeposit at h
  rw [hs] at h
  simp only at h
  split at h <;> try cases h
  split at h <;> try cases h
  split at h <;> try cases h
  split at h <;> try cases h
  split at h <;> try cases h
  split at h
  · cases h
  · rename_i a b hab; cases h; exact ⟨b, hab, rfl⟩

theorem rdeposit_sound {s t : RFocus} {issuer : Nat} {c : PaymentClaim}
    {credit consume : Nat} (h : rdeposit s issuer c credit consume = .ok t) :
    (∀ b, rSupply b t = rSupply b s) ∧
    (match s.record with
      | .present r => match t.record with
        | .present r' => r'.state = .spent ∧ r'.id = r.id
        | .vacant => False
      | .vacant => False) ∧
    t.otherPurses = s.otherPurses ∧ t.otherRecords = s.otherRecords := by
  cases hr : s.record with
  | vacant => simp [rdeposit, hr] at h
  | present r =>
      unfold rdeposit at h
      rw [hr] at h
      simp only at h
      split at h
      · cases h
      · rename_i hcm
        split at h
        · cases h
        · rename_i hlive
          split at h
          · cases h
          · rename_i hbrand
            split at h
            · cases h
            · rename_i hkind
              split at h
              · cases h
              · rename_i hcap
                cases ha : checkedAdd s.purse.value r.value with
                | none => simp [ha] at h
                | some combined =>
                    rw [ha] at h
                    cases h
                    have hrlive : r.state = .live := by
                      by_contra hne; exact hlive hne
                    have hbr : r.brand = s.purse.brand := by
                      by_contra hne; exact hbrand hne
                    refine ⟨?_, ?_, rfl, rfl⟩
                    · intro b
                      by_cases hb : r.brand = b
                      · have hbb : s.purse.brand = b := by rw [← hbr, hb]
                        have hm : mass combined = mass s.purse.value + mass r.value :=
                          mass_add_some (checked_add_sound ha).1
                        simp [rSupply, purseMass, recordMass, hr, hb, hbb, hrlive, hm] <;> omega
                      · have hbrb : s.purse.brand ≠ b := by
                          intro he; apply hb; rw [hbr, he]
                        simp [rSupply, purseMass, recordMass, hr, hb, hbrb] <;> omega
                    · simp [hr, RecordState.spent]

/-- A payment claim that has been spent once cannot be spent by another alias. -/
theorem alias_double_spend_refused :
    let brand : Brand := ⟨77, .nat⟩
    let id : ClaimIdentity := ⟨3, 40, brand, 9⟩
    let a1 : PaymentClaim := ⟨id, some (.nat 5)⟩
    let a2 : PaymentClaim := ⟨id, none⟩
    let s : RFocus :=
      { purse := ⟨1, brand, .nat 0, 91, 92⟩
      , record := .present ⟨3, 40, brand, .nat 5, .live, 93, 9⟩
      , otherPurses := [], otherRecords := [] }
    let t : RFocus :=
      { purse := ⟨1, brand, .nat 5, 91, 92⟩
      , record := .present ⟨3, 40, brand, .nat 5, .spent, 93, 9⟩
      , otherPurses := [], otherRecords := [] }
    rdeposit s 40 a1 92 93 = .ok t ∧ rdeposit t 40 a2 92 93 = .error .notLive := by
  have hle : (5 : Nat) ≤ maxAmount := by decide
  constructor
  · simp [rdeposit, claimMatches, checkedAdd, withinBounds, Value.kind, hle]
  · simp [rdeposit, claimMatches]

theorem rdeposit_wrong_issuer_refused :
    let brand : Brand := ⟨77, .nat⟩
    let c : PaymentClaim := ⟨⟨3, 40, brand, 9⟩, some (.nat 5)⟩
    let s : RFocus :=
      { purse := ⟨1, brand, .nat 0, 91, 92⟩
      , record := .present ⟨3, 40, brand, .nat 5, .live, 93, 9⟩
      , otherPurses := [], otherRecords := [] }
    rdeposit s 41 c 92 93 = .error .unauthenticated := by
  simp [rdeposit, claimMatches]

noncomputable def rwithdraw (s : RFocus) (issuer : Nat) (debit : Nat)
    (amount : Value) (id : Nat) (consume guard : Nat) : Except Refusal RFocus :=
  match s.record with
  | .present _ => .error .slotOccupied
  | .vacant =>
      if debit ≠ s.purse.debit then .error .badAuthority
      else if amount.kind ≠ s.purse.brand.kind then .error .kindMismatch
      else if withinBounds amount = false then .error .invalidAmount
      else match checkedSubtract s.purse.value amount with
        | none => .error .insufficient
        | some left =>
            if rFresh s id then
              .ok { s with
                purse := { s.purse with value := left }
                record := .present
                  ⟨id, issuer, s.purse.brand, amount, .live, consume, guard⟩ }
            else .error .reusedIdentity

theorem rwithdraw_sound {s t : RFocus} {issuer debit id consume guard : Nat}
    {amount : Value} (h : rwithdraw s issuer debit amount id consume guard = .ok t) :
    (∀ b, rSupply b t = rSupply b s) ∧
    ∃ r, t.record = .present r ∧ r.state = .live ∧ r.value = amount := by
  cases hr : s.record with
  | present r0 => simp [rwithdraw, hr] at h
  | vacant =>
      unfold rwithdraw at h
      rw [hr] at h
      by_cases hdebit : debit ≠ s.purse.debit
      · simp [hdebit] at h
      · by_cases hkind : amount.kind ≠ s.purse.brand.kind
        · simp [hdebit, hkind] at h
        · by_cases hbound : withinBounds amount = false
          · simp [hdebit, hkind, hbound] at h
          · cases hs : checkedSubtract s.purse.value amount with
            | none => simp [hdebit, hkind, hbound, hs] at h
            | some left =>
                by_cases hfresh : rFresh s id = true
                · simp [hdebit, hkind, hbound, hs, hfresh] at h
                  cases h
                  refine ⟨?_, ?_⟩
                  · intro b
                    by_cases hb : s.purse.brand = b
                    · have hm := checked_subtract_mass hs
                      simp [rSupply, purseMass, recordMass, hr, hb, hm]
                    · have hb' : s.purse.brand ≠ b := hb
                      simp [rSupply, purseMass, recordMass, hr, hb'] <;> omega
                  · exact ⟨⟨id, issuer, s.purse.brand, amount, .live, consume, guard⟩, rfl, rfl, rfl⟩
                · have hfreshf : rFresh s id = false := Bool.eq_false_iff.mpr hfresh
                  simp [hdebit, hkind, hbound, hs, hfreshf] at h

noncomputable def rmint (s : RFocus) (binding : IssuerBinding) (auth : Nat)
    (amount : Value) (id consume guard : Nat) : Except Refusal RFocus :=
  match s.record with
  | .present _ => .error .slotOccupied
  | .vacant =>
      if amount.kind ≠ binding.kind ∨ binding.kind ≠ s.purse.brand.kind then
        .error .kindMismatch
      else if auth ≠ binding.mintAuthority then .error .badAuthority
      else if withinBounds amount = false then .error .invalidAmount
      else if rFresh s id then
        .ok { s with
          record := .present
            ⟨id, binding.issuer, binding.brand, amount, .live, consume, guard⟩ }
      else .error .reusedIdentity

theorem rmint_supply {s t : RFocus} {binding : IssuerBinding} {auth : Nat}
    {amount : Value} {id consume guard : Nat}
    (h : rmint s binding auth amount id consume guard = .ok t) :
    auth = binding.mintAuthority ∧ rFresh s id = true ∧
    (∀ b, rSupply b t = rSupply b s +
      (if binding.brand = b then mass amount else 0)) := by
  cases hr : s.record with
  | present r => simp [rmint, hr] at h
  | vacant =>
      unfold rmint at h
      rw [hr] at h
      by_cases hkind : amount.kind ≠ binding.kind ∨ binding.kind ≠ s.purse.brand.kind
      · simp [hkind] at h
      · by_cases hauth : auth ≠ binding.mintAuthority
        · simp [hkind, hauth] at h
        · by_cases hbound : withinBounds amount = false
          · simp [hkind, hauth, hbound] at h
          · by_cases hfresh : rFresh s id = true
            · simp [hkind, hauth, hbound, hfresh] at h
              cases h
              refine ⟨?_, ?_, ?_⟩
              · by_contra hne; exact hauth hne
              · exact hfresh
              · intro b
                by_cases hb : binding.brand = b
                · simp [rSupply, purseMass, recordMass, hr, hb] <;> omega
                · have hb' : binding.brand ≠ b := hb
                  simp [rSupply, purseMass, recordMass, hr, hb'] <;> omega
            · have hfreshf : rFresh s id = false := Bool.eq_false_iff.mpr hfresh
              simp [hkind, hauth, hbound, hfreshf] at h

noncomputable def rburn (s : RFocus) (issuer brand : Nat) (c : PaymentClaim)
    (consume : Nat) : Except Refusal RFocus :=
  match s.record with
  | .vacant => .error .notLive
  | .present r =>
      if !claimMatches r c.identity issuer then .error .unauthenticated
      else if r.state ≠ .live then .error .notLive
      else if r.brand.id ≠ brand then .error .wrongBrand
      else if consume ≠ r.consume then .error .badAuthority
      else .ok { s with record := .present { r with state := .spent } }

theorem rburn_supply {s t : RFocus} {issuer brand consume : Nat} {c : PaymentClaim}
    {r : IssuerRecord} (hs : s.record = .present r)
    (h : rburn s issuer brand c consume = .ok t) :
    consume = r.consume ∧
    (∀ b, rSupply b t + (if r.brand = b then mass r.value else 0) = rSupply b s) := by
  unfold rburn at h
  rw [hs] at h
  by_cases hcm : (!claimMatches r c.identity issuer) = true
  · simp [hcm] at h
  · by_cases hlive : r.state ≠ .live
    · simp [hcm, hlive] at h
    · by_cases hbrand : r.brand.id ≠ brand
      · simp [hcm, hlive, hbrand] at h
      · by_cases hconsume : consume ≠ r.consume
        · simp [hcm, hlive, hbrand, hconsume] at h
        · simp [hcm, hlive, hbrand, hconsume] at h
          cases h
          have hrlive : r.state = .live := by
            by_contra hne; exact hlive hne
          refine ⟨?_, ?_⟩
          · by_contra hne; exact hconsume hne
          · intro b
            by_cases hb : r.brand = b
            · simp [rSupply, purseMass, recordMass, hs, hb, hrlive] <;> omega
            · have hb' : r.brand ≠ b := hb
              simp [rSupply, purseMass, recordMass, hs, hb'] <;> omega

noncomputable def rsplit (s : RFocus) (issuer : Nat) (c : PaymentClaim)
    (left right : Value) (leftId rightId leftConsume rightConsume leftGuard rightGuard : Nat) :
    Except Refusal RFocus :=
  match s.record with
  | .vacant => .error .notLive
  | .present r =>
      if !claimMatches r c.identity issuer then .error .unauthenticated
      else if r.state ≠ .live then .error .notLive
      else if left.kind ≠ r.value.kind ∨ right.kind ≠ r.value.kind then .error .kindMismatch
      else match checkedAdd left right with
        | none => .error .algebraRefusal
        | some total =>
            if total ≠ r.value then .error .algebraRefusal
            else if withinBounds left = false ∨ withinBounds right = false then
              .error .invalidAmount
            else if leftId = rightId || leftId = r.id || rightId = r.id ||
                !(rFresh s leftId) || !(rFresh s rightId) then .error .reusedIdentity
            else
              .ok { s with
                record := .present { r with state := .spent }
                otherRecords :=
                  .present ⟨leftId, r.issuer, r.brand, left, .live, leftConsume, leftGuard⟩ ::
                  .present ⟨rightId, r.issuer, r.brand, right, .live, rightConsume, rightGuard⟩ ::
                  s.otherRecords }

theorem rsplit_sound {s t : RFocus} {issuer : Nat} {c : PaymentClaim}
    {left right : Value} {leftId rightId lc rc lg rg : Nat}
    (h : rsplit s issuer c left right leftId rightId lc rc lg rg = .ok t) :
    (∀ b, rSupply b t = rSupply b s) ∧ t.otherPurses = s.otherPurses := by
  cases hs : s.record with
  | vacant => simp [rsplit, hs] at h
  | present r =>
      unfold rsplit at h
      rw [hs] at h
      by_cases hcm : (!claimMatches r c.identity issuer) = true
      · simp [hcm] at h
      · by_cases hlive : r.state ≠ .live
        · simp [hcm, hlive] at h
        · by_cases hkind : left.kind ≠ r.value.kind ∨ right.kind ≠ r.value.kind
          · simp [hcm, hlive, hkind] at h
          · cases hv : checkedAdd left right with
            | none => simp [hcm, hlive, hkind, hv] at h
            | some total =>
                by_cases htot : total ≠ r.value
                · simp [hcm, hlive, hkind, hv, htot] at h
                · by_cases hbounds : withinBounds left = false ∨ withinBounds right = false
                  · simp [hcm, hlive, hkind, hv, htot, hbounds] at h
                  · by_cases hids : (leftId = rightId || leftId = r.id || rightId = r.id ||
                        !(rFresh s leftId) || !(rFresh s rightId)) = true
                    · simp [hcm, hlive, hkind, hv, htot, hbounds, hids] at h
                    · simp [hcm, hlive, hkind, hv, htot, hbounds, hids] at h
                      cases h
                      have htm : total = r.value := by
                        by_contra hne; exact htot hne
                      have hm := checked_add_mass hv
                      have hrm : mass r.value = mass left + mass right := by
                        rw [← htm]; exact hm
                      have hrlive : r.state = .live := by
                        by_contra hne; exact hlive hne
                      refine ⟨?_, rfl⟩
                      intro b
                      by_cases hb : r.brand = b
                      · simp [rSupply, purseMass, recordMass, hs, hb, hrm, hrlive] <;> omega
                      · have hb' : r.brand ≠ b := hb
                        simp [rSupply, purseMass, recordMass, hs, hb'] <;> omega

/-! ### Staging, no orphan and availability -/

def stagedRecord (r : IssuerRecord) : RSlot := .present { r with state := .staged }

theorem staged_record_not_counted (b : Brand) (r : IssuerRecord) :
    recordMass b (stagedRecord r) = 0 := by
  simp [stagedRecord, recordMass]

def recordMassCountingStaged (b : Brand) : RSlot → Nat
  | .vacant => 0
  | .present r => if (r.state = .live ∨ r.state = .staged) ∧ r.brand = b then mass r.value else 0

theorem staged_counting_mutant_refuted :
    let b : Brand := ⟨1, .nat⟩
    let r : IssuerRecord := ⟨2, 3, b, .nat 5, .staged, 4, 5⟩
    recordMass b (.present r) ≠ recordMassCountingStaged b (.present r) := by
  simp [recordMass, recordMassCountingStaged, mass]

def activateStaged (s : RFocus) : Except Refusal RFocus :=
  match s.record with
  | .vacant => .error .notLive
  | .present r =>
      if r.state = .staged then .ok { s with record := .present { r with state := .live } }
      else .error .notStaged

theorem activation_refusal_preserves {s : RFocus} {r : IssuerRecord}
    (hs : s.record = .present r) (h : r.state ≠ .staged) :
    activateStaged s = .error .notStaged := by
  simp [activateStaged, hs, h]

def observedR (s : RFocus) : Except Refusal RFocus → RFocus
  | .ok t => t
  | .error _ => s

theorem rrefusal_preserves (s : RFocus) (why : Refusal) :
    observedR s (.error why) = s := rfl

theorem staged_activation_preserves_or_adds (s t : RFocus) (r : IssuerRecord)
    (hs : s.record = .present r) (h : activateStaged s = .ok t) :
    (∀ b, rSupply b t = rSupply b s +
      (if r.brand = b then mass r.value else 0)) := by
  unfold activateStaged at h
  rw [hs] at h
  by_cases hst : r.state = .staged
  · simp [hst] at h
    cases h
    intro b
    by_cases hb : r.brand = b
    · simp [rSupply, purseMass, recordMass, hs, hb, hst] <;> omega
    · have hb' : r.brand ≠ b := hb
      simp [rSupply, purseMass, recordMass, hs, hb', hst] <;> omega
  · simp [hst] at h

theorem rsplit_children_live {s t : RFocus} {issuer : Nat} {c : PaymentClaim}
    {left right : Value} {leftId rightId lc rc lg rg : Nat}
    (h : rsplit s issuer c left right leftId rightId lc rc lg rg = .ok t) :
    ∃ l r, t.otherRecords = .present l :: .present r :: s.otherRecords ∧
      l.state = .live ∧ r.state = .live := by
  cases hs : s.record with
  | vacant => simp [rsplit, hs] at h
  | present r0 =>
      unfold rsplit at h
      rw [hs] at h
      by_cases hcm : (!claimMatches r0 c.identity issuer) = true
      · simp [hcm] at h
      · by_cases hlive : r0.state ≠ .live
        · simp [hcm, hlive] at h
        · by_cases hkind : left.kind ≠ r0.value.kind ∨ right.kind ≠ r0.value.kind
          · simp [hcm, hlive, hkind] at h
          · cases hv : checkedAdd left right with
            | none => simp [hcm, hlive, hkind, hv] at h
            | some total =>
                by_cases htot : total ≠ r0.value
                · simp [hcm, hlive, hkind, hv, htot] at h
                · by_cases hbounds : withinBounds left = false ∨ withinBounds right = false
                  · simp [hcm, hlive, hkind, hv, htot, hbounds] at h
                  · by_cases hids : (leftId = rightId || leftId = r0.id || rightId = r0.id ||
                        !(rFresh s leftId) || !(rFresh s rightId)) = true
                    · simp [hcm, hlive, hkind, hv, htot, hbounds, hids] at h
                    · simp [hcm, hlive, hkind, hv, htot, hbounds, hids] at h
                      cases h
                      exact ⟨_, _, rfl, rfl, rfl⟩

/-! ### Independent records compose; a shared index does not -/

structure RCellPair where
  left : RFocus
  right : RFocus
  deriving DecidableEq

noncomputable def rdepositLeft (p : RCellPair) (issuer : Nat) (c : PaymentClaim)
    (credit consume : Nat) : Except Refusal RCellPair :=
  match rdeposit p.left issuer c credit consume with
  | .error e => .error e
  | .ok left' => .ok { p with left := left' }

noncomputable def rdepositRight (p : RCellPair) (issuer : Nat) (c : PaymentClaim)
    (credit consume : Nat) : Except Refusal RCellPair :=
  match rdeposit p.right issuer c credit consume with
  | .error e => .error e
  | .ok right' => .ok { p with right := right' }

theorem independent_record_deposits_commute {p q r : RCellPair}
    {i1 c1 k1 i2 c2 k2 : Nat} {a1 a2 : PaymentClaim}
    (h1 : rdepositLeft p i1 a1 c1 k1 = .ok q)
    (h2 : rdepositRight q i2 a2 c2 k2 = .ok r) :
    ∃ m, rdepositRight p i2 a2 c2 k2 = .ok m ∧
      rdepositLeft m i1 a1 c1 k1 = .ok r := by
  unfold rdepositLeft at h1
  cases hl : rdeposit p.left i1 a1 c1 k1 with
  | error e => simp [hl] at h1
  | ok l =>
      simp [hl] at h1
      subst h1
      unfold rdepositRight at h2
      cases hr : rdeposit p.right i2 a2 c2 k2 with
      | error e => simp [hr] at h2
      | ok rr =>
          simp [hr] at h2
          refine ⟨{ p with right := rr }, ?_, ?_⟩
          · simp [rdepositRight, hr]
          · simp [rdepositLeft, hl, h2]

def rCellSupply (b : Brand) (p : RCellPair) : Nat :=
  rSupply b p.left + rSupply b p.right

theorem independent_record_deposits_preserve_supply {p q r : RCellPair}
    {i1 c1 k1 i2 c2 k2 : Nat} {a1 a2 : PaymentClaim}
    (h1 : rdepositLeft p i1 a1 c1 k1 = .ok q)
    (h2 : rdepositRight q i2 a2 c2 k2 = .ok r) :
    ∀ b, rCellSupply b r = rCellSupply b p := by
  unfold rdepositLeft at h1
  cases hl : rdeposit p.left i1 a1 c1 k1 with
  | error e => simp [hl] at h1
  | ok l =>
      simp [hl] at h1
      subst h1
      unfold rdepositRight at h2
      cases hr : rdeposit p.right i2 a2 c2 k2 with
      | error e => simp [hr] at h2
      | ok rr =>
          simp [hr] at h2
          intro b
          have hs1 := (rdeposit_sound hl).1
          have hs2 := (rdeposit_sound hr).1
          subst h2
          simp [rCellSupply, hs1, hs2]

def sharedIndexFootprint (version index : Nat) : Footprint :=
  {objectKey .claim index version}

theorem shared_mutable_index_loses_independence (version r1 r2 p1 p2 idx : Nat) :
    ¬ Compatible
      (depositFootprint version r1 p1 ∪ sharedIndexFootprint version idx)
      (depositFootprint version r2 p2 ∪ sharedIndexFootprint version idx) := by
  apply incompatible_of_common (k := objectKey .claim idx version)
  · simp [sharedIndexFootprint]
  · simp [sharedIndexFootprint]

/-! ### REV failed settlement -/

def revSettleAttempt (s : RevState) (a : Nat) (ok : Bool) : RevState :=
  if ok then { s with reserve := s.reserve - a, pending := s.pending - a } else s

theorem rev_failed_settlement_preserved (s : RevState) (a : Nat) :
    revSettleAttempt s a false = s := rfl

theorem rev_success_preserves_backing (s : RevState) (a : Nat) (h : a ≤ s.pending)
    (hb : RevBacked s) : RevBacked (revSettleAttempt s a true) := by
  unfold RevBacked at hb ⊢
  simp [revSettleAttempt]
  omega

def record_statement : Prop :=
  (∀ (s : RFocus) (issuer : Nat) (c : PaymentClaim) (v : Option Value)
      (credit consume : Nat),
    rdeposit s issuer { c with allegedValue := v } credit consume =
      rdeposit s issuer c credit consume) ∧
  (∀ (s : RFocus) (issuer : Nat) (c : PaymentClaim) (v : Option Value),
    queryAmount s issuer { c with allegedValue := v } = queryAmount s issuer c) ∧
  (∀ (s : RFocus) (issuer : Nat) (c : PaymentClaim) (t : RFocus),
    queryStep s issuer c = .ok t → t = s) ∧
  (∀ (s : RFocus) (issuer : Nat) (r : IssuerRecord) (c : PaymentClaim)
      (hs : s.record = .present r)
      (hid : c.identity.recordId = r.id ∧ c.identity.issuer = issuer ∧
        c.identity.brand = r.brand ∧ c.identity.guard ≠ r.guard),
    queryAmount s issuer c = .error .unauthenticated) ∧
  (∀ (s : RFocus) (issuer : Nat) (r : IssuerRecord) (c : PaymentClaim)
      (hs : s.record = .present r) (hm : claimMatches r c.identity issuer = true)
      (hst : r.state = .spent),
    queryAmount s issuer c = .error .notLive) ∧
  (∀ (s t : RFocus) (issuer : Nat) (c : PaymentClaim) (credit consume : Nat),
    rdeposit s issuer c credit consume = .ok t → ∀ b, rSupply b t = rSupply b s) ∧
  (∀ (s t : RFocus) (issuer : Nat) (c : PaymentClaim)
      (left right : Value) (leftId rightId lc rc lg rg : Nat),
    rsplit s issuer c left right leftId rightId lc rc lg rg = .ok t →
      ∀ b, rSupply b t = rSupply b s) ∧
  (∀ (s t : RFocus) (issuer : Nat) (c : PaymentClaim)
      (left right : Value) (leftId rightId lc rc lg rg : Nat),
    rsplit s issuer c left right leftId rightId lc rc lg rg = .ok t →
      ∃ l r, t.otherRecords = .present l :: .present r :: s.otherRecords ∧
        l.state = .live ∧ r.state = .live) ∧
  (∀ (b : Brand) (r : IssuerRecord), recordMass b (stagedRecord r) = 0) ∧
  (∀ (p q r : RCellPair) (i1 c1 k1 i2 c2 k2 : Nat) (a1 a2 : PaymentClaim),
    rdepositLeft p i1 a1 c1 k1 = .ok q →
    rdepositRight q i2 a2 c2 k2 = .ok r →
      ∃ m, rdepositRight p i2 a2 c2 k2 = .ok m ∧
        rdepositLeft m i1 a1 c1 k1 = .ok r) ∧
  (∀ (version r1 r2 p1 p2 idx : Nat),
    ¬ Compatible
      (depositFootprint version r1 p1 ∪ sharedIndexFootprint version idx)
      (depositFootprint version r2 p2 ∪ sharedIndexFootprint version idx)) ∧
  (∀ (s : RevState) (a : Nat), revSettleAttempt s a false = s) ∧
  (∀ (v : Value) (h : withinBounds v = true),
    checkedAdd (algebraZero v.kind) v = some v ∧
      checkedAdd v (algebraZero v.kind) = some v) ∧
  (∀ (a b c : Value), checkedAdd a b = some c →
    Value.add a b = some c ∧ withinBounds c = true) ∧
  (∀ (x y : Nat), maxAmount < x + y → checkedAdd (.nat x) (.nat y) = none) ∧
  (∀ (s t : Finset Ground), ¬ Disjoint s t → checkedAdd (.set s) (.set t) = none) ∧
  (∀ (x y : Value), Value.le y x = false → checkedSubtract x y = none)

theorem record_statement_holds : record_statement := by
  exact ⟨fun s issuer c v credit consume => rdeposit_ignores_alleged s issuer c v credit consume,
    fun s issuer c v => query_ignores_alleged s issuer c v,
    query_never_consumes,
    query_wrong_guard_refused,
    query_spent_refused,
    fun s t issuer c credit consume h b => (rdeposit_sound h).1 b,
    fun s t issuer c left right leftId rightId lc rc lg rg h b =>
      (rsplit_sound h).1 b,
    (fun s t issuer c left right leftId rightId lc rc lg rg h => rsplit_children_live h),
    staged_record_not_counted,
    (fun p q r i1 c1 k1 i2 c2 k2 a1 a2 h1 h2 => independent_record_deposits_commute h1 h2),
    shared_mutable_index_loses_independence,
    rev_failed_settlement_preserved,
    checked_add_zero_both,
    (fun a b c h => checked_add_sound h),
    (fun x y h => checked_add_nat_overflow h),
    (fun s t h => checked_add_set_overlap_refused h),
    (fun x y h => checked_subtract_not_contained h)⟩

/-! ## The law statement, mutant and falsifier -/

/-! ## One holding type, two facets, and guard-keyed proof

A payment and a purse are two capability facets over one holding cell. The cell
has the same shape, checked algebra and private unforgeable guard in either
facet; the payment facet is one-shot and has no public amount getter, while the
purse facet stays live and reusable. A payment proves possession of the guard by
answering a fresh challenge on the compound channel `(guard, nonce)` with its
own unforgeable identity. A process without the guard cannot produce a reply,
and a forwarding proxy's identity differs from the genuine responder's, so its
relayed proof is rejected. -/

inductive HoldingFacet where
  | payment
  | purse
  deriving DecidableEq

structure Holding where
  id : Nat
  issuer : Nat
  brand : Brand
  value : Value
  state : RecordState
  guard : Nat
  credit : Nat
  consume : Nat
  facet : HoldingFacet
  deriving DecidableEq

structure KeyedReply where
  guard : Nat
  nonce : Nat
  responder : Nat
  deriving DecidableEq

def keyedReply (held : Finset Nat) (guard nonce responder : Nat) : Option KeyedReply :=
  if guard ∈ held then some ⟨guard, nonce, responder⟩ else none

def acceptsReply (guard nonce presented : Nat) : Option KeyedReply → Bool
  | none => false
  | some r => r.guard == guard && r.nonce == nonce && r.responder == presented

theorem keyless_player_cannot_reply (held : Finset Nat) (guard nonce responder : Nat)
    (h : guard ∉ held) : keyedReply held guard nonce responder = none := by
  simp [keyedReply, h]

theorem keyless_fake_rejected (held : Finset Nat) (guard nonce presented : Nat)
    (h : guard ∉ held) :
    acceptsReply guard nonce presented (keyedReply held guard nonce presented) = false := by
  simp [keyedReply, h, acceptsReply]

theorem relay_reply_rejected (held : Finset Nat) (guard nonce genuine fake : Nat)
    (hf : fake ≠ genuine) :
    acceptsReply guard nonce fake (keyedReply held guard nonce genuine) = false := by
  by_cases hk : guard ∈ held
  · simp [keyedReply, hk, acceptsReply, hf, hf.symm]
  · simp [keyedReply, hk, acceptsReply]

theorem genuine_holder_replies (held : Finset Nat) (guard nonce presented : Nat)
    (h : guard ∈ held) :
    acceptsReply guard nonce presented (keyedReply held guard nonce presented) = true := by
  simp [keyedReply, h, acceptsReply]

def paymentDepositHolding (held : Finset Nat) (guard nonce presented credit consume id : Nat)
    (reply : Option KeyedReply) (h : Holding) : Except Refusal Holding :=
  match h.facet with
  | .purse => .error .wrongFacet
  | .payment =>
    if h.state = .live then
      if h.guard ≠ guard then .error .unauthenticated
      else if acceptsReply guard nonce presented reply = false then .error .unauthenticated
      else if credit ≠ h.credit ∨ consume ≠ h.consume then .error .badAuthority
      else .ok { h with state := .spent }
    else .error .notLive

def purseDepositHolding (amount : Value) (h : Holding) : Except Refusal Holding :=
  match h.facet with
  | .payment => .error .wrongFacet
  | .purse =>
    if h.state = .live then
      match checkedAdd h.value amount with
      | none => .error .algebraRefusal
      | some newValue =>
        if withinBounds newValue = true then .ok { h with value := newValue } else .error .invalidAmount
    else .error .notLive

theorem payment_deposit_requires_proof (held : Finset Nat) (guard nonce presented credit consume id : Nat)
    (reply : Option KeyedReply) (h : Holding)
    (hf : h.facet = .payment) (hlive : h.state = .live) (hg : h.guard = guard)
    (hbad : acceptsReply guard nonce presented reply = false) :
    paymentDepositHolding held guard nonce presented credit consume id reply h =
      .error .unauthenticated := by
  simp [paymentDepositHolding, hf, hlive, hg, hbad]

theorem payment_deposit_spends_facet (held : Finset Nat) (guard nonce presented credit consume id : Nat)
    (reply : Option KeyedReply) {h h' : Holding}
    (hap : paymentDepositHolding held guard nonce presented credit consume id reply h = .ok h') :
    h'.facet = .payment ∧ h'.state = .spent ∧
      paymentDepositHolding held guard nonce presented credit consume id reply h' =
        .error .notLive := by
  unfold paymentDepositHolding at hap ⊢
  cases hf : h.facet with
  | purse => simp [hf] at hap
  | payment =>
    simp only [hf] at hap
    by_cases hlive : h.state = .live
    · simp only [hlive, if_true] at hap
      by_cases hg : h.guard ≠ guard
      · simp [hg] at hap
      · simp only [hg, if_false] at hap
        by_cases ha : acceptsReply guard nonce presented reply = false
        · simp [ha] at hap
        · simp only [ha, if_false] at hap
          by_cases hc : credit ≠ h.credit ∨ consume ≠ h.consume
          · simp [hc] at hap
          · simp only [hc, if_false] at hap
            cases hap
            refine ⟨?_, rfl, ?_⟩
            · simpa using hf
            · simp [paymentDepositHolding]
    · simp [hlive] at hap

theorem purse_deposit_reusable {amount : Value} {h h' : Holding}
    (hp : purseDepositHolding amount h = .ok h') :
    h'.facet = .purse ∧ h'.state = .live ∧ h'.guard = h.guard ∧ h'.brand = h.brand := by
  unfold purseDepositHolding at hp
  cases hf : h.facet with
  | payment => simp [hf] at hp
  | purse =>
    simp only [hf] at hp
    by_cases hlive : h.state = .live
    · simp only [hlive, if_true] at hp
      cases hval : checkedAdd h.value amount with
      | none => simp [hval] at hp
      | some newValue =>
        simp only [hval] at hp
        by_cases hb : withinBounds newValue = true
        · simp only [hb, if_true] at hp
          cases hp
          exact ⟨rfl, by simpa using hlive, rfl, rfl⟩
        · simp [hb] at hp
    · simp [hlive] at hp

theorem payment_facet_rejects_purse (held : Finset Nat) (guard nonce presented credit consume id : Nat)
    (reply : Option KeyedReply) (h : Holding) (hf : h.facet = .purse) :
    paymentDepositHolding held guard nonce presented credit consume id reply h =
      .error .wrongFacet := by
  simp [paymentDepositHolding, hf]

theorem purse_facet_rejects_payment (amount : Value) (h : Holding)
    (hf : h.facet = .payment) :
    purseDepositHolding amount h = .error .wrongFacet := by
  simp [purseDepositHolding, hf]

def holdingOk : Holding :=
  ⟨1, 2, ⟨3, .nat⟩, .nat 0, .live, 4, 5, 6, .purse⟩

def purseDepositConsumeMutant (amount : Value) (h : Holding) : Except Refusal Holding :=
  match purseDepositHolding amount h with
  | .error e => .error e
  | .ok h' => .ok { h' with state := .spent }

def holding_facet_mutant : Prop :=
  ∀ (amount : Value) (h : Holding),
    purseDepositHolding amount h = purseDepositConsumeMutant amount h

theorem holding_facet_falsifier : ¬ holding_facet_mutant := by
  intro hall
  have h := hall (.nat 1) holdingOk
  simp [holdingOk, purseDepositHolding, checkedAdd, withinBounds, purseDepositConsumeMutant, maxAmount] at h

def acceptsReplyRelayMutant (guard nonce : Nat) : Option KeyedReply → Bool
  | none => false
  | some r => r.guard == guard && r.nonce == nonce

def record_relay_mutant : Prop :=
  ∀ (held : Finset Nat) (guard nonce genuine fake : Nat),
    fake ≠ genuine →
      acceptsReply guard nonce fake (keyedReply held guard nonce genuine) =
        acceptsReplyRelayMutant guard nonce (keyedReply held guard nonce genuine)

theorem record_relay_falsifier : ¬ record_relay_mutant := by
  intro hall
  have h := hall ({4} : Finset Nat) 4 1 2 3 (by decide)
  simp [acceptsReply, acceptsReplyRelayMutant, keyedReply] at h

def holding_statement : Prop :=
  (∀ (held : Finset Nat) (guard nonce responder : Nat), guard ∉ held →
    keyedReply held guard nonce responder = none) ∧
  (∀ (held : Finset Nat) (guard nonce presented : Nat), guard ∉ held →
    acceptsReply guard nonce presented (keyedReply held guard nonce presented) = false) ∧
  (∀ (held : Finset Nat) (guard nonce genuine fake : Nat), fake ≠ genuine →
    acceptsReply guard nonce fake (keyedReply held guard nonce genuine) = false) ∧
  (∀ (held : Finset Nat) (guard nonce presented : Nat), guard ∈ held →
    acceptsReply guard nonce presented (keyedReply held guard nonce presented) = true) ∧
  (∀ (held : Finset Nat) (guard nonce presented credit consume id : Nat) (reply : Option KeyedReply)
      (h : Holding), h.facet = .payment → h.state = .live → h.guard = guard →
      acceptsReply guard nonce presented reply = false →
      paymentDepositHolding held guard nonce presented credit consume id reply h =
        .error .unauthenticated) ∧
  (∀ (held : Finset Nat) (guard nonce presented credit consume id : Nat) (reply : Option KeyedReply)
      {h h' : Holding},
      paymentDepositHolding held guard nonce presented credit consume id reply h = .ok h' →
        h'.facet = .payment ∧ h'.state = .spent ∧
          paymentDepositHolding held guard nonce presented credit consume id reply h' =
            .error .notLive) ∧
  (∀ (amount : Value) {h h' : Holding},
      purseDepositHolding amount h = .ok h' →
        h'.facet = .purse ∧ h'.state = .live ∧ h'.guard = h.guard ∧ h'.brand = h.brand) ∧
  (∀ (held : Finset Nat) (guard nonce presented credit consume id : Nat) (reply : Option KeyedReply)
      (h : Holding), h.facet = .purse →
      paymentDepositHolding held guard nonce presented credit consume id reply h =
        .error .wrongFacet) ∧
  (∀ (amount : Value) (h : Holding), h.facet = .payment →
      purseDepositHolding amount h = .error .wrongFacet)

theorem holding_statement_holds : holding_statement := by
  refine ⟨keyless_player_cannot_reply, keyless_fake_rejected, relay_reply_rejected,
    genuine_holder_replies, ?_, ?_, ?_, payment_facet_rejects_purse,
    purse_facet_rejects_payment⟩
  · intro held guard nonce presented credit consume id reply h hf hlive hg hbad
    exact payment_deposit_requires_proof held guard nonce presented credit consume id reply h
      hf hlive hg hbad
  · intro held guard nonce presented credit consume id reply h h' hap
    exact payment_deposit_spends_facet held guard nonce presented credit consume id reply hap
  · intro amount h h' hp
    exact purse_deposit_reusable hp

def surface_statement : Prop :=
  (∀ s c k t, deposit s c k = .ok t →
    (∀ b, supply b t = supply b s) ∧ deposit t c k = .error .notLive) ∧
  (∀ s c k t, deposit s c k = .ok t →
    ∃ p : Payment, s.payment = .live p ∧ c = s.purse.credit ∧ k = p.consume) ∧
  (∀ s debit amount id consume t, withdraw s debit amount id consume = .ok t →
    s.payment = .vacant ∧ debit = s.purse.debit) ∧
  (∀ s debit amount id consume t, withdraw s debit amount id consume = .ok t →
    (∀ b, supply b t = supply b s) ∧ fresh s id = true) ∧
  (∀ s r auth amount id consume t, mint s r auth amount id consume = .ok t →
    auth = r.mintAuthority ∧
    (∀ b, supply b t = supply b s + (if r.brand = b then mass amount else 0))) ∧
  (∀ s p issuer brand consume t,
    s.payment = .live p → burn s issuer brand consume = .ok t →
    consume = p.consume ∧
    (∀ b, supply b t + (if p.brand = b then mass p.value else 0) = supply b s)) ∧
  (∀ s left right leftId rightId lc rc t,
    split s left right leftId rightId lc rc = .ok t →
    (∀ b, supply b t = supply b s) ∧ t.otherPurses = s.otherPurses) ∧
  (∀ p q r c1 k1 c2 k2,
    depositLeft p c1 k1 = .ok q → depositRight q c2 k2 = .ok r →
    ∃ m, depositRight p c2 k2 = .ok m ∧ depositLeft m c1 k1 = .ok r) ∧
  (∀ p q r c1 k1 c2 k2,
    depositLeft p c1 k1 = .ok q → depositRight q c2 k2 = .ok r →
    ∀ b, cellSupply b r = cellSupply b p) ∧
  merge_statement ∧
  record_statement ∧
  (∀ s why, observedState s (.error why) = s) ∧
  (∀ s t, RevStep s t → RevBacked s → RevBacked t) ∧
  totalAlgebra_statement ∧
  (∀ c v t, capacityStep c (.mint v) = .ok t → mint_ok c v t) ∧
  (∀ c v t, capacityStep c (.burn v) = .ok t → burn_ok c v t) ∧
  holding_statement

theorem law129_statement : surface_statement := by
  refine ⟨?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
  · intro s c k t h
    exact ⟨(deposit_sound h).1, (deposit_sound h).2.1⟩
  · intro s c k t h
    exact deposit_requires_authority h
  · intro s debit amount id consume t h
    exact withdraw_requires_authority h
  · intro s debit amount id consume t h
    exact ⟨(withdraw_sound h).1, (withdraw_sound h).2.2.1⟩
  · intro s r auth amount id consume t h
    exact ⟨(mint_supply h).1, (mint_supply h).2.2⟩
  · intro s p issuer brand consume t hp h
    exact burn_supply hp h
  · intro s left right leftId rightId lc rc t h
    exact split_sound h
  · intro p q r c1 k1 c2 k2 h1 h2
    exact independent_deposits_commute h1 h2
  · intro p q r c1 k1 c2 k2 h1 h2 b
    exact independent_deposits_preserve_supply h1 h2 b
  · exact merge_statement_holds
  · exact record_statement_holds
  · intro s why
    rfl
  · intro s t h hb
    exact rev_step_preserves h hb
  · exact total_algebra_holds
  · intro c v t h; exact capacity_mint_sound h
  · intro c v t h; exact capacity_burn_sound h
  · exact holding_statement_holds

/-- The mutant credits the payment's value into the purse but leaves the
payment live, so the same payment can be deposited again: the documented
credit-without-consumption defect. -/
def depositMutant (s : Focus) (credit consume : Nat) : Except Refusal Focus :=
  match s.payment with
  | .live p =>
    if p.brand ≠ s.purse.brand then .error .wrongBrand
    else if p.value.kind ≠ s.purse.brand.kind then .error .kindMismatch
    else if credit ≠ s.purse.credit ∨ consume ≠ p.consume then .error .badAuthority
    else match Value.add s.purse.value p.value with
      | none => .error .algebraRefusal
      | some combined =>
        if representable combined then
          .ok { s with purse := { s.purse with value := combined } }
        else .error .invalidAmount
  | .vacant | .spent _ => .error .notLive

/-- The wrong-purse mutant credits a payment into a purse of a different
brand. The model's deposit refuses it before changing either record. -/
def depositWrongPurseMutant (s : Focus) (credit consume : Nat) : Except Refusal Focus :=
  match s.payment with
  | .live p =>
    if p.brand ≠ s.purse.brand then
      match Value.add s.purse.value p.value with
      | none => .error .algebraRefusal
      | some combined =>
        if representable combined then
          .ok { s with
            purse := { s.purse with value := combined }
            payment := .spent p.id }
        else .error .invalidAmount
    else deposit s credit consume
  | .vacant | .spent _ => deposit s credit consume

def wrongBrandSample : Focus :=
  { purse := ⟨1, ⟨11, .nat⟩, .nat 1, 91, 92⟩
  , payment := .live ⟨2, ⟨12, .nat⟩, .nat 1, 93⟩
  , otherPurses := [], otherPayments := [] }

theorem law129_wrong_purse_falsifier :
    ¬ (∀ (s : Focus) (c k : Nat), deposit s c k = depositWrongPurseMutant s c k) := by
  intro h
  have hd := h wrongBrandSample 92 93
  simp [deposit, depositWrongPurseMutant, wrongBrandSample, Value.add, representable] at hd

def law129_mutant : Prop :=
  ∀ (s : Focus) (c k : Nat), deposit s c k = depositMutant s c k

/-- A live payment of 1 deposited into a purse of 1 must leave the payment spent;
the mutant that credits the purse without consuming it returns a different
state, so the concrete `sample` refutes it. -/
def sample : Focus :=
  { purse := ⟨1, ⟨11, .nat⟩, .nat 1, 91, 92⟩
  , payment := .live ⟨2, ⟨11, .nat⟩, .nat 1, 93⟩
  , otherPurses := [], otherPayments := [] }

theorem law129_falsifier : ¬ law129_mutant := by
  intro h
  have hd : deposit sample 92 93 = depositMutant sample 92 93 := h sample 92 93
  simp [deposit, depositMutant, sample, Value.kind, Value.add, representable] at hd


/-- The quoted-amount mutant credits `claim.allegedValue` instead of the issuer
record's value. It is the direct falsifier for trusting a payment's claim. -/
noncomputable def rdepositQuotedMutant (s : RFocus) (issuer : Nat) (c : PaymentClaim)
    (credit consume : Nat) : Except Refusal RFocus :=
  match s.record with
  | .vacant => .error .notLive
  | .present r =>
      if !claimMatches r c.identity issuer then .error .unauthenticated
      else if r.state ≠ .live then .error .notLive
      else if r.brand ≠ s.purse.brand then .error .wrongBrand
      else if r.value.kind ≠ s.purse.brand.kind then .error .kindMismatch
      else if credit ≠ s.purse.credit ∨ consume ≠ r.consume then .error .badAuthority
      else match c.allegedValue with
        | none => .error .algebraRefusal
        | some claimed =>
            match checkedAdd s.purse.value claimed with
            | none => .error .algebraRefusal
            | some combined =>
                .ok { s with
                  purse := { s.purse with value := combined }
                  record := .present { r with state := .spent } }

def quoteBrand : Brand := ⟨77, .nat⟩
def quoteClaim : PaymentClaim := ⟨⟨3, 40, quoteBrand, 9⟩, some (.nat 10)⟩
def quoteSample : RFocus :=
  { purse := ⟨1, quoteBrand, .nat 0, 91, 92⟩
  , record := .present ⟨3, 40, quoteBrand, .nat 5, .live, 93, 9⟩
  , otherPurses := [], otherRecords := [] }

def record_quote_mutant : Prop :=
  ∀ (s : RFocus) (issuer : Nat) (c : PaymentClaim) (credit consume : Nat),
    rdeposit s issuer c credit consume = rdepositQuotedMutant s issuer c credit consume

theorem record_quote_falsifier : ¬ record_quote_mutant := by
  intro h
  have hd := h quoteSample 40 quoteClaim 92 93
  simp [rdeposit, rdepositQuotedMutant, quoteSample, quoteClaim, quoteBrand,
    claimMatches, checkedAdd, withinBounds, Value.kind, maxAmount] at hd

theorem law129 : surface_statement ∧ ¬ law129_mutant ∧ ¬ record_quote_mutant ∧
    ¬ record_relay_mutant ∧ ¬ holding_facet_mutant :=
  ⟨law129_statement, law129_falsifier, record_quote_falsifier,
    record_relay_falsifier, holding_facet_falsifier⟩

end

end ERTP
end Rchain
