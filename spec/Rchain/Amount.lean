import Mathlib.Data.Finset.Basic
import Mathlib.Data.Finsupp.Order
import Mathlib.Tactic

/-!
# The ERTP amount algebra (Law 129)

**Why this module exists.** `rho:rchain:ertp` has an `amountMath` object whose laws were prose in
Agoric's `amountProperties.test.js` and in `docs/src/developer/ertp.md`, and the Rholang ERTP contract
(`casper/src/genesis/resources/ERTP.rho`) with its pure native canonical value helpers was the only
thing checking them, case by case. Issue #735 made the algebra a first-class surface: `nat`, `set` and
`copyBag` brands, `add`/`subtract`/`isGTE`/`min`/`max`, and canonical representations. This module
states the algebra once and proves it for all three kinds.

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
abstract `Nat`). The tie to the node is the `rustWitness` mapping in the law register and the emitted
`ertp` corpus; the Rust cases are in `casper/tests/ertp.rs` and `node/tests/ertp_node.rs`.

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

/-- The checked interface operation behind `amountMath.add`. Its Nat arm applies the node's
`NonNegI64` boundary; the set and copyBag arms are the existing interface algebra (whose set
overlap refusal is proved above). This is the operation whose successful and refused outcomes the
emitted `ertp` corpus runs through production `amountMath.add`. -/
noncomputable def checkedValueAdd : Value → Value → Option Value
  | .nat x, .nat y =>
    match checkedNatAdd x y with
    | some n => some (.nat n)
    | none => none
  | v, w => Value.add v w

/-- On representable Nat inputs, the checked interface agrees with the total Nat arm of
`Value.add`. -/
theorem checkedValueAdd_nat_agrees {x y : Nat} (h : x + y ≤ i64Max) :
    checkedValueAdd (.nat x) (.nat y) = Value.add (.nat x) (.nat y) := by
  simp [checkedValueAdd, checkedNatAdd, Value.add, h]

/-- Above `i64::MAX`, the checked interface refuses rather than returning an unrepresentable Nat. -/
theorem checkedValueAdd_nat_refuses {x y : Nat} (h : i64Max < x + y) :
    checkedValueAdd (.nat x) (.nat y) = none := by
  simp [checkedValueAdd, checkedNatAdd, Nat.not_le.mpr h]

/-- The set arm of the checked interface is the existing disjoint-union interface operation. -/
theorem checkedValueAdd_set (x y : Finset Ground) :
    checkedValueAdd (.set x) (.set y) = Value.add (.set x) (.set y) := rfl

/-- The copyBag arm of the checked interface is the existing count-addition interface operation. -/
theorem checkedValueAdd_copyBag (x y : Ground →₀ Nat) :
    checkedValueAdd (.copyBag x) (.copyBag y) = Value.add (.copyBag x) (.copyBag y) := rfl

/-- Checked branded addition: the brand guard is at the boundary and the value uses the checked
interface operation. -/
noncomputable def checkedAmountAdd (a b : Amount) : Option Amount :=
  if h : a.brand = b.brand then
    (checkedValueAdd a.value b.value).map (fun v => { brand := a.brand, value := v })
  else none

/-- A same-brand Nat addition within the `i64` bound agrees with the total-amount interface. -/
theorem checkedAmountAdd_nat_agrees {a b : Amount} {x y : Nat}
    (hbrand : a.brand = b.brand) (ha : a.value = .nat x) (hb : b.value = .nat y)
    (hfit : x + y ≤ i64Max) :
    checkedAmountAdd a b = Amount.add a b := by
  rcases a with ⟨ab, av⟩
  rcases b with ⟨bb, bv⟩
  simp only at ha hb hbrand
  subst ha
  subst hb
  subst hbrand
  simp [checkedAmountAdd, Amount.add, checkedValueAdd_nat_agrees hfit]

/-- A same-brand Nat addition above the `i64` bound is refused by the checked interface. -/
theorem checkedAmountAdd_nat_refuses {a b : Amount} {x y : Nat}
    (hbrand : a.brand = b.brand) (ha : a.value = .nat x) (hb : b.value = .nat y)
    (hover : i64Max < x + y) :
    checkedAmountAdd a b = none := by
  rcases a with ⟨ab, av⟩
  rcases b with ⟨bb, bv⟩
  simp only at ha hb hbrand
  subst ha
  subst hb
  subst hbrand
  simp [checkedAmountAdd, checkedValueAdd_nat_refuses hover]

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

/-! ## In-place total algebra (issue #758)

The earlier part of this file is the **public interface algebra**: it models the
checked/representable operations and their refusals. Issue #758 asks for the
issuer-law algebra itself to be total and separate from that interface. This
section adds that total algebra to the same law home: an `AmountAlgebra` class
with no `Option` and no `can_grow`, instances for natural numbers and
finitely-supported multiplicities, set/copyBag as representability predicates
over the multiplicity carrier, and the fixed-brand fibre.

The total algebra is stated by the class; the checked interface is
`checkedValueAdd`/`checkedAmountAdd` (with `checkedNatAdd` as the Nat boundary and
the set-overlap refusal as the set boundary). The Nat bridge theorems prove that the
checked interface agrees with `Value.add` on representable inputs and refuses sums
above `i64Max`; the Rust consumer runs both outcomes through production
`amountMath.add`. The ledger supply law lives with the issuer state (`Rchain.ERTP`).
-/

namespace Rchain
open Rchain.Amount

namespace TotalAlgebra

open scoped Classical

/-- A cancellative, conical, commutative monoid. The order is derived as
`a ≤ b ↔ ∃ d, b = a + d`; no partiality is built into the algebra. -/
class AmountAlgebra (V : Type) where
  zero : V
  add : V → V → V
  add_comm : ∀ a b, add a b = add b a
  add_assoc : ∀ a b c, add (add a b) c = add a (add b c)
  add_zero : ∀ a, add a zero = a
  add_cancel_left : ∀ a b c, add a b = add a c → b = c
  conical : ∀ a b, add a b = zero → a = zero ∧ b = zero

namespace AmountAlgebra

variable {V : Type} [AmountAlgebra V]

def le (a b : V) : Prop := ∃ c, b = AmountAlgebra.add a c

theorem le_refl (a : V) : le a a := ⟨AmountAlgebra.zero, by simp [AmountAlgebra.add_zero]⟩

theorem le_trans {a b c : V} (hab : le a b) (hbc : le b c) : le a c := by
  rcases hab with ⟨d, rfl⟩
  rcases hbc with ⟨e, rfl⟩
  exact ⟨AmountAlgebra.add d e, by rw [AmountAlgebra.add_assoc]⟩

theorem le_antisymm {a b : V} (hab : le a b) (hba : le b a) : a = b := by
  rcases hab with ⟨d, rfl⟩
  rcases hba with ⟨e, he⟩
  have h2 : AmountAlgebra.add a (AmountAlgebra.add d e) = a := by
    rw [← AmountAlgebra.add_assoc]
    exact he.symm
  have h3 : AmountAlgebra.add a (AmountAlgebra.add d e) =
      AmountAlgebra.add a AmountAlgebra.zero := by
    rw [h2, AmountAlgebra.add_zero]
  have hde : AmountAlgebra.add d e = AmountAlgebra.zero :=
    AmountAlgebra.add_cancel_left a _ _ h3
  rcases AmountAlgebra.conical d e hde with ⟨hd, _⟩
  rw [hd, AmountAlgebra.add_zero]

theorem sub_unique {a b d e : V}
    (hd : b = AmountAlgebra.add a d) (he : b = AmountAlgebra.add a e) : d = e := by
  rw [hd] at he
  exact AmountAlgebra.add_cancel_left a d e he

/-- Natural numbers are the unbounded nat algebra. -/
instance instNat : AmountAlgebra Nat where
  zero := 0
  add := Nat.add
  add_comm := Nat.add_comm
  add_assoc := Nat.add_assoc
  add_zero := Nat.add_zero
  add_cancel_left := by intro a b c h; exact Nat.add_left_cancel h
  conical := by
    intro a b h
    change a + b = 0 at h
    constructor <;> omega

/-- Finitely-supported multiplicities are the copyBag carrier and the ambient
carrier for a set (a set is a multiplicity function with every count ≤ 1). -/
noncomputable instance instFinsupp (α : Type) : AmountAlgebra (α →₀ Nat) where
  zero := 0
  add := (· + ·)
  add_comm := by
    intro a b
    ext x
    exact Nat.add_comm (a x) (b x)
  add_assoc := by
    intro a b c
    ext x
    exact Nat.add_assoc (a x) (b x) (c x)
  add_zero := by
    intro a
    ext x
    simp
  add_cancel_left := by
    intro a b c h
    ext x
    have hx := congrArg (fun f : α →₀ Nat => f x) h
    simp only [Finsupp.add_apply] at hx
    exact Nat.add_left_cancel hx
  conical := by
    intro a b h
    change a + b = 0 at h
    constructor
    · ext x
      have hx := DFunLike.congr_fun h x
      have h0 : (0 : α →₀ Nat) x = 0 := by simp
      rw [Finsupp.add_apply, h0] at hx
      omega
    · ext x
      have hx := DFunLike.congr_fun h x
      have h0 : (0 : α →₀ Nat) x = 0 := by simp
      rw [Finsupp.add_apply, h0] at hx
      omega

/-- A set is a multiplicity function whose every count is at most one. -/
def IsSet {α : Type} (m : α →₀ Nat) : Prop := ∀ x, m x ≤ 1

/-- The interface add of two representable sets is representable exactly when
their supports are disjoint; otherwise the interface refuses. -/
theorem set_interface_disjoint {α : Type} (x y : α →₀ Nat)
    (hx : IsSet x) (hy : IsSet y) :
    IsSet (x + y) ↔ ∀ a, x a = 0 ∨ y a = 0 := by
  constructor
  · intro h a
    by_cases hx0 : x a = 0
    · exact Or.inl hx0
    · by_cases hy0 : y a = 0
      · exact Or.inr hy0
      · have hx1 : x a ≤ 1 := hx a
        have hy1 : y a ≤ 1 := hy a
        have hsum : (x + y) a ≤ 1 := h a
        simp only [Finsupp.add_apply] at hsum
        omega
  · intro h a
    rcases h a with hx0 | hy0
    · simp [Finsupp.add_apply, hx0, hy a]
    · simp [Finsupp.add_apply, hy0, hx a]

/-- A branded amount is a value with the brand it belongs to. A fixed brand is
a fibre of this structure; the brand check is at the boundary, not in the
algebra. -/
@[ext]
structure Branded (B V : Type) where
  brand : B
  value : V

abbrev FixedBrand (B V : Type) (b : B) := { a : Branded B V // a.brand = b }

lemma fixedBrand_ext {B V : Type} {b : B} {x y : FixedBrand B V b}
    (h : x.val.value = y.val.value) : x = y := by
  apply Subtype.ext
  apply Branded.ext
  · exact x.property.trans y.property.symm
  · exact h

instance instFixedBrand {B V : Type} [AmountAlgebra V] (b : B) :
    AmountAlgebra (FixedBrand B V b) where
  zero := ⟨⟨b, AmountAlgebra.zero⟩, rfl⟩
  add x y := ⟨⟨b, AmountAlgebra.add x.val.value y.val.value⟩, rfl⟩
  add_comm := by
    intro x y
    apply fixedBrand_ext
    exact AmountAlgebra.add_comm _ _
  add_assoc := by
    intro x y z
    apply fixedBrand_ext
    exact AmountAlgebra.add_assoc _ _ _
  add_zero := by
    intro x
    apply fixedBrand_ext
    exact AmountAlgebra.add_zero _
  add_cancel_left := by
    intro x y z h
    apply fixedBrand_ext
    exact AmountAlgebra.add_cancel_left x.val.value y.val.value z.val.value
      (congrArg (fun w : FixedBrand B V b => w.val.value) h)
  conical := by
    intro x y h
    have hval : AmountAlgebra.add x.val.value y.val.value = AmountAlgebra.zero :=
      congrArg (fun z : FixedBrand B V b => z.val.value) h
    rcases AmountAlgebra.conical _ _ hval with ⟨ha, hb⟩
    constructor
    · apply fixedBrand_ext; exact ha
    · apply fixedBrand_ext; exact hb

/-- Plain set union is a commutative monoid but not cancellative. -/
theorem plain_union_not_cancellative :
    ∃ s t u : Finset Ground, s ∪ t = s ∪ u ∧ t ≠ u := by
  refine ⟨{Ground.str "a"}, {Ground.str "a"}, ∅, ?_, ?_⟩
  · simp
  · simp

/-- Wrapping arithmetic is not conical: a nonzero pair sums to zero modulo a
power of two. -/
def wrapAdd (n : Nat) (a b : Nat) : Nat := (a + b) % n

theorem wrapping_not_conical {n : Nat} (h : 1 < n) :
    ∃ a b : Nat, a ≠ 0 ∧ b ≠ 0 ∧ wrapAdd n a b = 0 := by
  refine ⟨1, n - 1, by omega, by omega, ?_⟩
  have hn : 1 + (n - 1) = n := by omega
  simp [wrapAdd, hn]

/-- Capping addition is not cancellative. -/
def capAdd (m a b : Nat) : Nat := min (a + b) m

theorem capping_not_cancellative (m : Nat) :
    capAdd m m 0 = capAdd m m 1 ∧ (0 : Nat) ≠ 1 := by
  constructor
  · simp [capAdd]
  · omega

end AmountAlgebra

end TotalAlgebra

end Rchain
