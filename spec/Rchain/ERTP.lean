import Rchain.Amount

/-!
# The ERTP issuer, surface and lifecycle law (Law 129+)

This module is the complete ERTP surface law requested by issue #758. It keeps
`Rchain.Amount` as the amount-algebra half and states the issuer, purse,
payment, supply, authority, refusal, lifecycle and REV-backing obligations over
a finite model.

The model is deliberately about *ownership records*, not balances stored in one
global table:

* a purse owns one amount;
* a payment is a live or spent slot with one consumption point, and is
  authentic only when its issuer registered it;
* the issuer's supply is the sum of the live holding masses for a brand;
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

/-! ## Refusals and the surface transition model -/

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
  /-- A payment is authentic only when its issuer registered it; a fabricated
  payment process is refused before any purse credit or supply change. -/
  authentic : Bool := true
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
    if !p.authentic then .error .unauthenticated
    else if p.brand ≠ s.purse.brand then .error .wrongBrand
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
            payment := .live ⟨id, s.purse.brand, amount, consume, true⟩ }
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
        payment := .live ⟨id, registry.brand, amount, consume, true⟩ }
    else .error .reusedIdentity

def burn (s : Focus) (issuer : Nat) (brand : Brand) (consume : Nat) :
    Except Refusal Focus :=
  match s.payment with
  | .vacant | .spent _ => .error .notLive
  | .live p =>
    if !p.authentic then .error .unauthenticated
    else if p.brand ≠ brand then .error .wrongBrand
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
            payment := .live ⟨leftId, p.brand, left, leftConsume, true⟩
            otherPayments := .live ⟨rightId, p.brand, right, rightConsume, true⟩ :: s.otherPayments }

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

theorem unauthenticated_deposit_refused (s : Focus) (p : Payment) (c k : Nat)
    (hp : s.payment = .live p) (h : (!p.authentic) = true) :
    deposit s c k = .error .unauthenticated := by
  simp [deposit, hp, h]

theorem unauthenticated_burn_refused (s : Focus) (p : Payment) (issuer : Nat)
    (brand : Brand) (consume : Nat) (hp : s.payment = .live p)
    (h : (!p.authentic) = true) :
    burn s issuer brand consume = .error .unauthenticated := by
  simp [burn, hp, h]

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
    by_cases hauth : (!p.authentic) = true
    · simp only [if_pos hauth] at h; cases h
    · simp only [if_neg hauth] at h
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
    t.payment = .live ⟨id, s.purse.brand, amount, consume, true⟩ ∧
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
    by_cases hnotauth : (!p.authentic) = true
    · simp only [if_pos hnotauth] at h; cases h
    · simp only [if_neg hnotauth] at h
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
  by_cases hnotauth : (!p.authentic) = true
  · simp only [if_pos hnotauth] at h; cases h
  · simp only [if_neg hnotauth] at h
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

/-! ## The law statement, mutant and falsifier -/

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
  (∀ s p c k, s.payment = .live p → (!p.authentic) = true →
    deposit s c k = .error .unauthenticated) ∧
  (∀ s p issuer brand consume, s.payment = .live p → (!p.authentic) = true →
    burn s issuer brand consume = .error .unauthenticated) ∧
  (∀ s why, observedState s (.error why) = s) ∧
  (∀ s t, RevStep s t → RevBacked s → RevBacked t) ∧
  totalAlgebra_statement ∧
  (∀ c v t, capacityStep c (.mint v) = .ok t → mint_ok c v t) ∧
  (∀ c v t, capacityStep c (.burn v) = .ok t → burn_ok c v t)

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
  · intro s p c k hp h
    exact unauthenticated_deposit_refused s p c k hp h
  · intro s p issuer brand consume hp h
    exact unauthenticated_burn_refused s p issuer brand consume hp h
  · intro s why
    rfl
  · intro s t h hb
    exact rev_step_preserves h hb
  · exact total_algebra_holds
  · intro c v t h; exact capacity_mint_sound h
  · intro c v t h; exact capacity_burn_sound h

/-- The mutant credits the payment's value into the purse but leaves the
payment live, so the same payment can be deposited again: the documented
credit-without-consumption defect. -/
def depositMutant (s : Focus) (credit consume : Nat) : Except Refusal Focus :=
  match s.payment with
  | .live p =>
    if !p.authentic then .error .unauthenticated
    else if p.brand ≠ s.purse.brand then .error .wrongBrand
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
    if !p.authentic then .error .unauthenticated
    else if p.brand ≠ s.purse.brand then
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
  , payment := .live ⟨2, ⟨12, .nat⟩, .nat 1, 93, true⟩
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
  , payment := .live ⟨2, ⟨11, .nat⟩, .nat 1, 93, true⟩
  , otherPurses := [], otherPayments := [] }

theorem law129_falsifier : ¬ law129_mutant := by
  intro h
  have hd : deposit sample 92 93 = depositMutant sample 92 93 := h sample 92 93
  simp [deposit, depositMutant, sample, Value.kind, Value.add, representable] at hd

theorem law129 : surface_statement ∧ ¬ law129_mutant :=
  ⟨law129_statement, law129_falsifier⟩

end

end ERTP
end Rchain
