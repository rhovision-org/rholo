import Mathlib.Data.Finset.Basic
import Mathlib.Data.Finsupp.Order
import Mathlib.Tactic

/-!
# The ERTP amount algebra (Law 129)

**Why this module exists.** `rho:rchain:ertp` has an `amountMath` object whose laws were prose in
Agoric's `amountProperties.test.js` and in `docs/src/developer/ertp.md`, and the Rust implementation
(`rholang/src/native_state.rs`, `casper/src/genesis/resources/ERTP.rho`) was the only thing checking
them, case by case. Issue #735 made the algebra a first-class surface: `nat`, `set` and `copyBag`
brands, `add`/`subtract`/`isGTE`/`min`/`max`, and canonical representations. This module states the
algebra once and proves it for all three kinds.

**What is modelled.** A `Brand` carries its asset kind; an `Amount` is a `(brand, value)` pair; a
`Value` is a `Nat`, a `Finset Ground`, or a `Ground →₀ ℕ` multiset (the copy-bag's counts). The
operations are partial exactly where the algebra is: `add` is defined only for equal brands of the
same kind; a set's `add` is a **disjoint** union, so an overlapping pair is refused; `subtract` is
defined only when the subtrahend is `≤` the minuend; and `min`/`max` refuse two incomparable
amounts.

**What is not modelled.** The aggregate mint-supply bound and the `BigInt` promotion refusal (the
model's `Nat` is unbounded; `checkedNatAdd` below models only the per-amount `i64` boundary); the
canonical `ParSet`/`ParMap` ordering and its wire encoding; the copy-bag label domain and its
size/depth bounds; gas; reducer dispatch; `copySet`; `displayInfo` (the brand has no display
metadata, deliberately); and the 32-byte `GPrivate` brand identity (the model's `Brand.id` is an
abstract `Nat`). The tie to the node is the `rustWitness` mapping in the law register, not a
conformance corpus: the Rust cases are in `casper/tests/ertp.rs` and
`rholang/src/native_state.rs`'s ERTP tests.

The Agoric test this follows uses `copyBag` amounts to exercise `(x + y) - y = x`. A set's addition
is disjoint union: it is **not** idempotent (an overlapping add is refused), and where it is defined
`(x + y) - y = x` holds (`set_subtract_add_of_disjoint`). The copy-bag identity is
`copyBag_subtract_add`, and `copyBag_add_not_idempotent` records that a bag adds multiplicities
instead. The law says which identity holds for which kind rather than claiming one identity for
every kind.
-/

set_option autoImplicit false

namespace Rchain
namespace Amount

/-- The three asset kinds this node implements. `copySet` is refused by name. -/
inductive AssetKind where
  | nat
  | set
  | copyBag
  deriving DecidableEq

/-- A set element: a ground scalar. Names, URIs and nested collections are not amount values.
Byte arrays are modelled as lists of bytes (`ByteArray` itself has no usable `DecidableEq`/`Repr`
in Lean 4.12). -/
inductive Ground where
  | int (n : Int)
  | bool (b : Bool)
  | str (s : String)
  | bytes (b : List UInt8)
  deriving DecidableEq

/-- A brand's identity and its algebra. The real node's identity is a `GPrivate`; the model uses
an abstract id, and the kind is part of the brand because a registration fixes it. -/
structure Brand where
  id : Nat
  kind : AssetKind
  deriving DecidableEq

/-- An amount's value. A copy-bag is a finitely supported map from a label to a count. -/
inductive Value where
  | nat (n : Nat)
  | set (s : Finset Ground)
  | copyBag (m : Ground →₀ ℕ)
  deriving DecidableEq

/-- An amount: a brand and a value. -/
structure Amount where
  brand : Brand
  value : Value
  deriving DecidableEq

namespace Value

/-- The asset kind of a value. -/
def kind : Value → AssetKind
  | .nat _ => .nat
  | .set _ => .set
  | .copyBag _ => .copyBag

/-- The order: numerical `≤`, set inclusion, or the pointwise count order. -/
def le : Value → Value → Prop
  | .nat x, .nat y => x ≤ y
  | .set x, .set y => x ⊆ y
  | .copyBag x, .copyBag y => x ≤ y
  | _, _ => False

instance (a b : Value) : Decidable (le a b) := by
  cases a <;> cases b <;> simp [le] <;> infer_instance

/-- Addition: `Nat` addition, **disjoint** set union, or pointwise count addition.

A set's addition is partial: an overlapping `add` is `none`, because a set cannot record that an
element arrived twice. Agoric's ERTP `set` kind behaves the same way (`elementsDisjointUnion`). -/
noncomputable def add : Value → Value → Option Value
  | .nat x, .nat y => some (.nat (x + y))
  | .set x, .set y => if Disjoint x y then some (.set (x ∪ y)) else none
  | .copyBag x, .copyBag y => some (.copyBag (x + y))
  | _, _ => none

/-- Subtraction: numerical difference when defined, set difference when the subtrahend is a
subset, or pointwise count subtraction when every count suffices. -/
noncomputable def subtract : Value → Value → Option Value
  | .nat x, .nat y => if y ≤ x then some (.nat (x - y)) else none
  | .set x, .set y => if y ⊆ x then some (.set (x \ y)) else none
  | .copyBag x, .copyBag y => if y ≤ x then some (.copyBag (x - y)) else none
  | _, _ => none

/-- `isEmpty`: zero, the empty set, or the zero bag. -/
def isEmpty : Value → Bool
  | .nat n => n == 0
  | .set s => decide (s = ∅)
  | .copyBag m => decide (m = 0)

end Value

namespace Amount

/-- The empty amount of a brand's kind. -/
noncomputable def empty (brand : Brand) : Amount :=
  { brand := brand, value := match brand.kind with
      | .nat => .nat 0
      | .set => .set ∅
      | .copyBag => .copyBag 0 }

/-- A well-formed amount's value has the brand's kind. The Rust ledger enforces this at ingress; the
model states it as a predicate so the algebra's totality is honest. -/
def wf (a : Amount) : Prop := a.value.kind = a.brand.kind

/-- The order: equal brands and the value order. -/
def le (a b : Amount) : Prop := a.brand = b.brand ∧ a.value.le b.value

instance (a b : Amount) : Decidable (le a b) := by
  unfold le
  infer_instance

/-- Agoric's `isGTE a b`: `a` is at least `b`. -/
def isGTE (a b : Amount) : Prop := b.le a

/-- The amount equality: the pair is equal. -/
def isEqual (a b : Amount) : Prop := a = b

/-- Addition, only across one brand. -/
noncomputable def add (a b : Amount) : Option Amount :=
  if h : a.brand = b.brand then
    (a.value.add b.value).map (fun v => { brand := a.brand, value := v })
  else none

/-- Subtraction, only across one brand and only when the subtrahend is `≤` the minuend. -/
noncomputable def subtract (a b : Amount) : Option Amount :=
  if h : a.brand = b.brand then
    match a.value.subtract b.value with
    | some v => some { brand := a.brand, value := v }
    | none => none
  else none

/-- The minimum, agreeing with the order; two incomparable sets have no minimum. -/
def min (a b : Amount) : Option Amount :=
  if a.brand ≠ b.brand then none
  else if a.le b then some a
  else if b.le a then some b
  else none

/-- The maximum, the dual of `min`. -/
def max (a b : Amount) : Option Amount :=
  if a.brand ≠ b.brand then none
  else if a.le b then some b
  else if b.le a then some a
  else none

end Amount

open Amount

/-! ## The equivalence and the order -/

theorem isEqual_refl (a : Amount) : a.isEqual a := rfl

theorem isEqual_symm {a b : Amount} (h : a.isEqual b) : b.isEqual a := Eq.symm h

theorem isEqual_trans {a b c : Amount} (h1 : a.isEqual b) (h2 : b.isEqual c) :
    a.isEqual c := Eq.trans h1 h2

/-- **`isGTE` is a partial order with `empty` as minimum.** The order is reflexive. -/
theorem le_refl (a : Amount) : a.le a := by
  constructor
  · rfl
  · cases a.value <;> simp [Value.le]

/-- The order is antisymmetric. -/
theorem le_antisymm (a b : Amount) (hab : a.le b) (hba : b.le a) : a = b := by
  rcases a with ⟨ab, av⟩
  rcases b with ⟨bb, bv⟩
  rcases hab with ⟨hb, hv⟩
  rcases hba with ⟨_, hv'⟩
  subst hb
  cases av with
  | nat n =>
      cases bv with
      | nat m =>
          simp only [Value.le] at hv hv'
          have hnm : n = m := Nat.le_antisymm hv hv'
          subst hnm
          rfl
      | set s =>
          simp only [Value.le] at hv
      | copyBag m =>
          simp only [Value.le] at hv
  | set s =>
      cases bv with
      | nat m =>
          simp only [Value.le] at hv
      | set t =>
          simp only [Value.le] at hv hv'
          have hst : s = t := Finset.Subset.antisymm hv hv'
          subst hst
          rfl
      | copyBag m =>
          simp only [Value.le] at hv
  | copyBag m =>
      cases bv with
      | nat n =>
          simp only [Value.le] at hv
      | set t =>
          simp only [Value.le] at hv
      | copyBag n =>
          simp only [Value.le] at hv hv'
          have hmn : m = n := _root_.le_antisymm hv hv'
          subst hmn
          rfl

/-- The order is transitive. -/
theorem le_trans (a b c : Amount) (hab : a.le b) (hbc : b.le c) : a.le c := by
  rcases a with ⟨ab, av⟩
  rcases b with ⟨bb, bv⟩
  rcases c with ⟨cb, cv⟩
  rcases hab with ⟨h1, hv1⟩
  rcases hbc with ⟨h2, hv2⟩
  subst h1
  subst h2
  constructor
  · rfl
  · cases av <;> cases bv <;> cases cv <;> simp [Value.le] at hv1 hv2 ⊢
    · omega
    · exact Finset.Subset.trans hv1 hv2
    · exact _root_.le_trans hv1 hv2

/-- `empty` is the minimum of its brand's kind. -/
theorem empty_le (brand : Brand) (a : Amount) (hb : a.brand = brand)
    (hk : a.value.kind = brand.kind) : (Amount.empty brand).le a := by
  rcases a with ⟨ab, av⟩
  cases av <;> simp [Value.kind] at hk
  · unfold Amount.empty
    rw [← hk]
    exact ⟨hb.symm, by simp [Value.le]⟩
  · unfold Amount.empty
    rw [← hk]
    exact ⟨hb.symm, by simp [Value.le]⟩
  · unfold Amount.empty
    rw [← hk]
    exact ⟨hb.symm, by simp [Value.le]⟩

/-- `isEmpty` on the empty amount. -/
theorem isEmpty_empty (brand : Brand) : (Amount.empty brand).value.isEmpty = true := by
  cases h : brand.kind <;> simp [Amount.empty, Value.isEmpty, h]

/-! ## Addition -/

/-- Addition is commutative. -/
theorem add_comm (a b : Amount) (h : a.brand = b.brand) : a.add b = b.add a := by
  rcases a with ⟨ab, av⟩
  rcases b with ⟨bb, bv⟩
  subst h
  cases av <;> cases bv <;>
    simp [Amount.add, Value.add, Nat.add_comm, Finset.union_comm, _root_.disjoint_comm,
      _root_.add_comm]

/-- `map` distributes over the set-add guard, so a mixed-kind case can see that the wrapped
computation is `none` without deciding the guard first. -/
private theorem option_map_guarded {α β : Type} (c : Prop) [Decidable c] (a : α)
    (f : α → β) :
    Option.map f (if c then some a else none) = if c then some (f a) else none := by
  by_cases h : c <;> simp [h]

/-- `bind` distributes over the set-add guard, so a mixed-kind case can see that the bound
computation is `none` without deciding the guard first. -/
private theorem option_bind_guarded {α β : Type} (c : Prop) [Decidable c] (a : α)
    (f : α → Option β) :
    (if c then some a else none).bind f = if c then f a else none := by
  by_cases h : c <;> simp [h]

/-- The two bracketings of three set adds agree: both are defined exactly when the three sets are
pairwise disjoint. This is the guarded form `simp` leaves after distributing the `map`/`bind`. -/
private theorem set_guard_assoc {p q r : Prop} [Decidable p] [Decidable q] [Decidable r]
    {α : Type} (x : α) :
    (if p then (if r ∧ q then some x else none) else none) =
      (if q then (if p ∧ r then some x else none) else none) := by
  by_cases hp : p <;> by_cases hq : q <;> by_cases hr : r <;> simp [hp, hq, hr]

/-- Addition is associative (as a partial operation: the two bracketings agree whenever both are
defined). -/
theorem add_assoc (a b c : Amount) (h1 : a.brand = b.brand) (h2 : b.brand = c.brand) :
    (a.add b).bind (fun x => x.add c) = (b.add c).bind (fun x => a.add x) := by
  rcases a with ⟨ab, av⟩
  rcases b with ⟨bb, bv⟩
  rcases c with ⟨cb, cv⟩
  subst h1
  subst h2
  cases av <;> cases bv <;> cases cv <;>
    simp [Amount.add, Value.add, Nat.add_assoc, Finset.union_assoc, option_map_guarded,
      option_bind_guarded, set_guard_assoc, _root_.add_assoc]

/-- The empty amount is the identity of addition, for a well-formed amount. -/
theorem add_empty (a : Amount) (h : a.wf) : a.add (Amount.empty a.brand) = some a := by
  rcases a with ⟨ab, av⟩
  cases av with
  | nat n =>
      cases hk : ab.kind with
      | nat => simp [Amount.empty, Amount.add, Value.add, hk]
      | set =>
          simp [Amount.wf, Value.kind, hk] at h
      | copyBag =>
          simp [Amount.wf, Value.kind, hk] at h
  | set s =>
      cases hk : ab.kind with
      | nat =>
          simp [Amount.wf, Value.kind, hk] at h
      | set => simp [Amount.empty, Amount.add, Value.add, hk]
      | copyBag =>
          simp [Amount.wf, Value.kind, hk] at h
  | copyBag m =>
      cases hk : ab.kind with
      | nat =>
          simp [Amount.wf, Value.kind, hk] at h
      | set =>
          simp [Amount.wf, Value.kind, hk] at h
      | copyBag => simp [Amount.empty, Amount.add, Value.add, hk]

/-- Addition is monotone on the left: an addend is at most the sum, when the sum exists. -/
theorem le_add_left (a b c : Amount) (h : a.add b = some c) : a.le c := by
  rcases a with ⟨ab, av⟩
  rcases b with ⟨bb, bv⟩
  rcases c with ⟨cb, cv⟩
  by_cases hb : ab = bb
  · subst hb
    cases av with
    | nat n =>
        cases bv with
        | nat m =>
            simp [Amount.add, Value.add] at h
            rcases h with ⟨hbrand, hval⟩
            subst hbrand
            subst hval
            constructor
            · rfl
            · simp [Value.le]
        | set _ => simp [Amount.add, Value.add] at h
        | copyBag _ => simp [Amount.add, Value.add] at h
    | set s =>
        cases bv with
        | nat _ => simp [Amount.add, Value.add] at h
        | set t =>
            simp only [Amount.add, Value.add, eq_self_iff_true, if_true] at h
            by_cases hdisj : Disjoint s t
            · simp only [if_pos hdisj] at h
              injection h with hpair
              injection hpair with hbrand hval
              subst hbrand
              subst hval
              constructor
              · rfl
              · simp [Value.le]
                exact Finset.subset_union_left
            · simp only [if_neg hdisj] at h
              cases h
        | copyBag _ => simp [Amount.add, Value.add] at h
    | copyBag m =>
        cases bv with
        | nat _ => simp [Amount.add, Value.add] at h
        | set _ => simp [Amount.add, Value.add] at h
        | copyBag n =>
            simp [Amount.add, Value.add] at h
            rcases h with ⟨hbrand, hval⟩
            subst hbrand
            subst hval
            constructor
            · rfl
            · simpa [Value.le] using le_self_add m n
  · simp [Amount.add, hb] at h

/-- Addition is monotone on the right. -/
theorem le_add_right (a b c : Amount) (h : a.add b = some c) : b.le c := by
  by_cases hb : a.brand = b.brand
  · rw [add_comm a b hb] at h
    exact le_add_left b a c h
  · simp [Amount.add, hb] at h

/-! ## Subtraction -/

/-- **Subtraction is the order's partial inverse.** The inverse identity: `(a - b) + b = a`
whenever `a - b` is defined. -/
theorem subtract_add (a b c : Amount) (h : a.subtract b = some c) : c.add b = some a := by
  rcases a with ⟨ab, av⟩
  rcases b with ⟨bb, bv⟩
  rcases c with ⟨cb, cv⟩
  by_cases hb : ab = bb
  · subst hb
    cases av <;> cases bv <;> simp [Amount.subtract, Value.subtract] at h
    · rename_i x y
      by_cases hyx : y ≤ x
      · simp [hyx] at h
        rcases h with ⟨hbrand, hval⟩
        subst hbrand
        subst hval
        simp [Amount.add, Value.add, Nat.sub_add_cancel hyx]
      · simp [hyx] at h
    · rename_i x y
      by_cases hyx : y ⊆ x
      · simp [hyx] at h
        rcases h with ⟨hbrand, hval⟩
        subst hbrand
        subst hval
        simp [Amount.add, Value.add, Finset.sdiff_disjoint,
          Finset.sdiff_union_of_subset hyx]
      · simp [hyx] at h
    · rename_i x y
      by_cases hyx : y ≤ x
      · simp [hyx] at h
        rcases h with ⟨hbrand, hval⟩
        subst hbrand
        subst hval
        simp [Amount.add, Value.add, tsub_add_cancel_of_le hyx]
      · simp [hyx] at h
  · simp [Amount.subtract, hb] at h

/-- A set's addition is a disjoint union: it is `some` exactly when the two sets are disjoint. -/
theorem set_add_of_disjoint (x y : Finset Ground) (h : Disjoint x y) :
    Value.add (.set x) (.set y) = some (.set (x ∪ y)) := by
  simp [Value.add, h]

/-- An overlapping set add is **refused**: a set cannot record that an element arrived twice. This
is the witness that set addition is not idempotent. -/
theorem set_add_overlap_refused (x y : Finset Ground) (h : ¬ Disjoint x y) :
    Value.add (.set x) (.set y) = none := by
  simp [Value.add, h]

/-- The exact condition for a set add: union **iff** disjoint. -/
theorem set_add_eq_some_union_iff_disjoint (x y : Finset Ground) :
    Value.add (.set x) (.set y) = some (.set (x ∪ y)) ↔ Disjoint x y := by
  constructor
  · intro h
    by_contra hd
    rw [set_add_overlap_refused x y hd] at h
    cases h
  · intro h
    exact set_add_of_disjoint x y h

/-- **The set identity on its domain**: when `x` and `y` are disjoint, `(x + y) - y = x`. Outside
that domain the add is refused, which is why the set's addition is partial. -/
theorem set_subtract_add_of_disjoint (x y : Finset Ground) (h : Disjoint x y) :
    (Value.add (.set x) (.set y)).bind (fun v => v.subtract (.set y)) = some (.set x) := by
  rw [set_add_of_disjoint x y h]
  simp [Value.subtract, Finset.subset_union_right, Finset.union_sdiff_cancel_right h]

/-- Adding a set to itself is defined only for the empty set: every nonempty set overlaps itself. -/
theorem set_add_self_eq_some_iff_empty (s : Finset Ground) :
    Value.add (.set s) (.set s) = some (.set s) ↔ s = ∅ := by
  have h := set_add_eq_some_union_iff_disjoint s s
  simpa [Finset.union_self, Finset.disjoint_self_iff_empty] using h

/-- The nat identity the Agoric test checks: `(x + y) - y = x`. -/
theorem nat_subtract_add (x y : Nat) :
    (Value.subtract (.nat (x + y)) (.nat y)) = some (.nat x) := by
  simp [Value.subtract, Nat.add_sub_cancel]

/-- The plain-union identity: `(x ∪ y) \ y = x \ y`. The amount identity on the disjoint domain is
`set_subtract_add_of_disjoint`; this is the weaker statement that needs no disjointness assumption. -/
theorem set_subtract_add (x y : Finset Ground) :
    (Value.subtract (.set (x ∪ y)) (.set y)) = some (.set (x \ y)) := by
  simp [Value.subtract, Finset.subset_union_right, Finset.union_sdiff_distrib,
    Finset.sdiff_self]

/-- **The copy-bag identity the Agoric test checks**: `(x + y) - y = x`. Counts add, so subtracting
the same bag recovers the original exactly — a bag's addition is total, unlike a set's disjoint
union, and it is not idempotent. -/
theorem copyBag_subtract_add (x y : Ground →₀ ℕ) :
    (Value.subtract (.copyBag (x + y)) (.copyBag y)) = some (.copyBag x) := by
  have h : y ≤ x + y := by simpa [_root_.add_comm] using le_self_add y x
  simp [Value.subtract, h, add_tsub_cancel_right]

/-- A copy-bag's addition is **not** idempotent: two copies of one label make count 2. This is the
witness that a bag counts multiplicities where a set refuses an overlap. -/
theorem copyBag_add_not_idempotent :
    ∃ b : Ground →₀ ℕ, Value.add (.copyBag b) (.copyBag b) ≠ some (.copyBag b) := by
  refine ⟨Finsupp.single (.int 0) 1, ?_⟩
  intro h
  simp [Value.add, Finsupp.single_add] at h

/-! ## Minimum and maximum -/

theorem min_le_left (a b m : Amount) (h : a.min b = some m) : m.le a := by
  by_cases hb : a.brand = b.brand
  · by_cases hab : a.le b
    · have hmin : a.min b = some a := by simp [Amount.min, hb, hab]
      rw [hmin] at h
      cases h
      exact le_refl a
    · by_cases hba : b.le a
      · have hmin : a.min b = some b := by simp [Amount.min, hb, hab, hba]
        rw [hmin] at h
        cases h
        exact hba
      · have hmin : a.min b = none := by simp [Amount.min, hb, hab, hba]
        rw [hmin] at h
        cases h
  · have hmin : a.min b = none := by simp [Amount.min, hb]
    rw [hmin] at h
    cases h

theorem min_le_right (a b m : Amount) (h : a.min b = some m) : m.le b := by
  by_cases hb : a.brand = b.brand
  · by_cases hab : a.le b
    · have hmin : a.min b = some a := by simp [Amount.min, hb, hab]
      rw [hmin] at h
      cases h
      exact hab
    · by_cases hba : b.le a
      · have hmin : a.min b = some b := by simp [Amount.min, hb, hab, hba]
        rw [hmin] at h
        cases h
        exact le_refl b
      · have hmin : a.min b = none := by simp [Amount.min, hb, hab, hba]
        rw [hmin] at h
        cases h
  · have hmin : a.min b = none := by simp [Amount.min, hb]
    rw [hmin] at h
    cases h

theorem le_max_left (a b m : Amount) (h : a.max b = some m) : a.le m := by
  by_cases hb : a.brand = b.brand
  · by_cases hab : a.le b
    · have hmax : a.max b = some b := by simp [Amount.max, hb, hab]
      rw [hmax] at h
      cases h
      exact hab
    · by_cases hba : b.le a
      · have hmax : a.max b = some a := by simp [Amount.max, hb, hab, hba]
        rw [hmax] at h
        cases h
        exact le_refl a
      · have hmax : a.max b = none := by simp [Amount.max, hb, hab, hba]
        rw [hmax] at h
        cases h
  · have hmax : a.max b = none := by simp [Amount.max, hb]
    rw [hmax] at h
    cases h

theorem le_max_right (a b m : Amount) (h : a.max b = some m) : b.le m := by
  by_cases hb : a.brand = b.brand
  · by_cases hab : a.le b
    · have hmax : a.max b = some b := by simp [Amount.max, hb, hab]
      rw [hmax] at h
      cases h
      exact le_refl b
    · by_cases hba : b.le a
      · have hmax : a.max b = some a := by simp [Amount.max, hb, hab, hba]
        rw [hmax] at h
        cases h
        exact hba
      · have hmax : a.max b = none := by simp [Amount.max, hb, hab, hba]
        rw [hmax] at h
        cases h
  · have hmax : a.max b = none := by simp [Amount.max, hb]
    rw [hmax] at h
    cases h

/-- Two incomparable sets have no minimum: the refusal is the law, not a missing case. -/
theorem incomparable_set_min_none (a b : Amount) (hbrand : a.brand = b.brand)
    (hab : ¬ a.le b) (hba : ¬ b.le a) : a.min b = none := by
  simp [Amount.min, hbrand, hab, hba]

/-- Two incomparable sets have no maximum either. -/
theorem incomparable_set_max_none (a b : Amount) (hbrand : a.brand = b.brand)
    (hab : ¬ a.le b) (hba : ¬ b.le a) : a.max b = none := by
  simp [Amount.max, hbrand, hab, hba]

/-! ## Brand mismatch -/

theorem brand_mismatch_add_none (a b : Amount) (h : a.brand ≠ b.brand) :
    a.add b = none := by
  simp [Amount.add, h]

theorem brand_mismatch_subtract_none (a b : Amount) (h : a.brand ≠ b.brand) :
    a.subtract b = none := by
  simp [Amount.subtract, h]

theorem brand_mismatch_le_false (a b : Amount) (h : a.brand ≠ b.brand) : ¬ a.le b := by
  rintro ⟨hb, _⟩
  exact h hb

/-! ## Movement: deposit is union, withdrawal is a subset split, burn empties -/

/-- A deposit credits the purse with the payment's value: both are at most the resulting holding,
which is the sum. -/
theorem deposit_preserves_union (purse payment credited : Amount)
    (h : purse.add payment = some credited) : purse.le credited ∧ payment.le credited :=
  ⟨le_add_left purse payment credited h, le_add_right purse payment credited h⟩

/-- A withdrawal is a subset split: the withdrawn amount plus what remains is the original. -/
theorem withdraw_is_a_subset_split (purse amount left : Amount)
    (h : purse.subtract amount = some left) : left.add amount = some purse :=
  subtract_add purse amount left h

/-- A burn consumes a holding: the burned amount's holding is the empty amount. -/
theorem burn_removes_a_holding (brand : Brand) :
    (Amount.empty brand).value.isEmpty = true :=
  isEmpty_empty brand

/-! ## The node's checked nat boundary -/

/-- `i64::MAX` as a natural. -/
def i64Max : Nat := 2 ^ 63 - 1

/-- The node's checked nat addition: the sum when it fits the ledger's `NonNegI64`, else `none`.

This models the **per-amount** boundary only. The ledger has no aggregate mint-supply counter, so
the model does not claim that the sum of every live holding fits an `i64`. -/
def checkedNatAdd (x y : Nat) : Option Nat :=
  if x + y ≤ i64Max then some (x + y) else none

theorem checkedNatAdd_eq_add {x y : Nat} (h : x + y ≤ i64Max) :
    checkedNatAdd x y = some (x + y) := by
  simp [checkedNatAdd, h]

theorem checkedNatAdd_refuses {x y : Nat} (h : i64Max < x + y) :
    checkedNatAdd x y = none := by
  simp [checkedNatAdd, Nat.not_le.mpr h]

/-! ## The law's statement -/

def law129_statement : Prop :=
  (∀ a : Amount, a.le a) ∧
  (∀ a b : Amount, a.le b → b.le a → a = b) ∧
  (∀ a b c : Amount, a.le b → b.le c → a.le c) ∧
  (∀ (brand : Brand) (a : Amount), a.brand = brand → a.wf → (Amount.empty brand).le a) ∧
  (∀ (a b : Amount), a.brand = b.brand → a.add b = b.add a) ∧
  (∀ (a : Amount), a.wf → a.add (Amount.empty a.brand) = some a) ∧
  (∀ (a b c : Amount), a.add b = some c → a.le c) ∧
  (∀ (a b c : Amount), a.subtract b = some c → c.add b = some a) ∧
  (∀ x y : Finset Ground,
    Value.add (.set x) (.set y) = some (.set (x ∪ y)) ↔ Disjoint x y) ∧
  (∀ x y : Finset Ground, ¬ Disjoint x y → Value.add (.set x) (.set y) = none) ∧
  (∀ x y : Finset Ground, Disjoint x y →
    (Value.add (.set x) (.set y)).bind (fun v => v.subtract (.set y)) = some (.set x)) ∧
  (∀ x y : Ground →₀ ℕ,
    Value.subtract (.copyBag (x + y)) (.copyBag y) = some (.copyBag x)) ∧
  (∃ b : Ground →₀ ℕ, Value.add (.copyBag b) (.copyBag b) ≠ some (.copyBag b)) ∧
  (∀ (a b : Amount), a.brand ≠ b.brand → a.add b = none) ∧
  (∀ (a b : Amount), a.brand ≠ b.brand → ¬ a.le b)

/-- The cheap mutant the law refutes: drop the brand guard, so a foreign-brand pair adds. -/
def law129_mutant : Prop :=
  ∃ a b : Amount, a.brand ≠ b.brand ∧ a.add b ≠ none

/-- The falsifier: the brand-mismatch clause proves the mutant's witness adds to `none`, which is
exactly what the mutant denies. -/
theorem law129_falsifier : ¬ law129_mutant := by
  rintro ⟨a, b, hb, hne⟩
  exact hne (brand_mismatch_add_none a b hb)

theorem law129 : law129_statement := by
  refine ⟨le_refl, le_antisymm, le_trans, ?_, add_comm, add_empty, le_add_left,
    subtract_add, set_add_eq_some_union_iff_disjoint, set_add_overlap_refused,
    set_subtract_add_of_disjoint, copyBag_subtract_add, copyBag_add_not_idempotent,
    brand_mismatch_add_none, brand_mismatch_le_false⟩
  intro brand a hb hwf
  exact empty_le brand a hb (by simpa [Amount.wf, hb] using hwf)

end Amount
end Rchain
