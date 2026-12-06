import Mathlib.Data.Finset.Basic
import Mathlib.Data.Finsupp.Order
import Mathlib.Data.Fintype.Card
import Mathlib.Tactic

/-!
# ERTP amount math, generically

The properties of Agoric's `AmountMath`
([agoric-sdk#557](https://github.com/Agoric/agoric-sdk/issues/557), and the TLA+ `AmountMath` linked
there) don't depend on what a value is — a natural number, a set, a multiset — nor on whether an
amount carries a brand. So they are stated once, as the class `AmountMath V`, and then:

* `ℕ`, `Finset α` with **disjoint** union, and `α →₀ ℕ` (copy-bags) are instances, and so is
  `Multiset α`, the bag the conformance corpus computes with;
* `Finset α` with plain union is not (`union_not_amountMath`): union forgets an overlap, so
  `(x + y) - y = x` fails;
* fixed-width naturals are not: wrapping addition isn't monotone (`wrapping_not_amountMath`),
  capped addition forgets (`capped_not_amountMath`), and checked addition leaves the top with no
  room to grow (`checked_not_amountMath`);
* if `V` is an instance, so is `Branded B V` for any `B` with decidable equality
  (`instBranded`), and so is `V ⊕ W` (`instSum`), which is how one brand's kind keeps apart from
  another's.

**Addition is partial**, because a set's addition is disjoint union: `add x y = none` where the
sum isn't defined. Partial addition alone would let a bounded type in, so the class asks instead
that every amount can grow (`can_grow`).

**The empty amount is `emptyFrom x`**, ERTP's `makeEmptyFromAmount`: with brands, there is an
empty amount per brand, not one per type.

**Equality is `=`**: `isEqual` is total and an amount is indistinguishable only from itself, so the
TLA+ spec's `Substitutable` holds by rewriting.

`Rchain/Amount.lean` (Law 129) models `nat`, `set` and `copyBag` brands; in these terms its amounts
are `Branded Brand (ℕ ⊕ Finset Ground ⊕ (Ground →₀ ℕ))`, except that its sets add by plain union,
which `union_not_amountMath` rules out.

The class asks for little; the rest of #557's list is derived below: the order is reflexive and
transitive, `emptyFrom x` is a minimum, addition is monotone, and `x + y = z ↔ z - x = y` gives both
`(x + y) - y = x` and `(z - x) + x = z`.
-/

set_option autoImplicit false

namespace Rchain
namespace Amounts

/-- Amount math over values `V`. `le x y` is ERTP's `isGTE y x`. -/
class AmountMath (V : Type) where
  /-- The order: `le x y` is `isGTE(y, x)`. -/
  le : V → V → Prop
  /-- `isGTE` is a total predicate. -/
  decLe : DecidableRel le
  /-- The empty amount of `x`'s kind (and brand): `makeEmptyFromAmount`. -/
  emptyFrom : V → V
  /-- Addition, where it's defined. -/
  add : V → V → Option V
  /-- Subtraction, where it's defined. -/
  subtract : V → V → Option V
  /-- The order is antisymmetric. -/
  le_antisymm : ∀ {x y : V}, le x y → le y x → x = y
  /-- `x - y` is defined exactly when `x ≥ y`. -/
  subtract_isSome : ∀ {x y : V}, (subtract x y).isSome ↔ le y x
  /-- `x + y = z` iff `z - x = y`. -/
  add_eq_iff_subtract : ∀ {x y z : V}, add x y = some z ↔ subtract z x = some y
  /-- Addition is commutative, defined or not. -/
  add_comm : ∀ x y : V, add x y = add y x
  /-- Addition is associative: the two bracketings agree, defined or not. -/
  add_assoc : ∀ x y z : V,
    (add x y).bind (fun s => add s z) = (add y z).bind (fun s => add x s)
  /-- The empty amount is an identity. -/
  add_emptyFrom : ∀ x : V, add x (emptyFrom x) = some x
  /-- Every amount can grow: no amount is the top of a bounded type. -/
  can_grow : ∀ x : V, ∃ y, y ≠ emptyFrom x ∧ (add x y).isSome

attribute [instance] AmountMath.decLe

section Derived

variable {V : Type} [A : AmountMath V]

open AmountMath (le add subtract emptyFrom)

/-- The order is the one addition induces. -/
theorem le_iff_exists_add {x z : V} : le x z ↔ ∃ y, add x y = some z := by
  rw [← A.subtract_isSome, Option.isSome_iff_exists]
  simp only [A.add_eq_iff_subtract]

/-- Addition is monotone: an addend is at most the sum. -/
theorem le_add_left {x y z : V} (h : add x y = some z) : le x z :=
  le_iff_exists_add.2 ⟨y, h⟩

theorem le_add_right {x y z : V} (h : add x y = some z) : le y z := by
  rw [A.add_comm] at h
  exact le_add_left h

theorem le_refl (x : V) : le x x := le_add_left (A.add_emptyFrom x)

theorem le_trans {x y z : V} (hxy : le x y) (hyz : le y z) : le x z := by
  obtain ⟨d, hd⟩ := le_iff_exists_add.1 hxy
  obtain ⟨e, he⟩ := le_iff_exists_add.1 hyz
  have h := A.add_assoc x d e
  rw [hd, Option.some_bind, he] at h
  cases hde : add d e with
  | none => rw [hde] at h; cases h
  | some s =>
      rw [hde, Option.some_bind] at h
      exact le_add_left h.symm

/-- `emptyFrom x` is the minimum of `x`'s kind. -/
theorem emptyFrom_le (x : V) : le (emptyFrom x) x := by
  have h := A.add_emptyFrom x
  rw [A.add_comm] at h
  exact le_add_left h

/-- `(x + y) - y = x`. -/
theorem add_subtract_cancel {x y z : V} (h : add x y = some z) : subtract z y = some x := by
  rw [A.add_comm] at h
  exact A.add_eq_iff_subtract.1 h

/-- `(z - x) + x = z`. -/
theorem subtract_add_cancel {x y z : V} (h : subtract z x = some y) : add y x = some z := by
  rw [A.add_comm]
  exact A.add_eq_iff_subtract.2 h

/-- `min`, or `none` for two incomparable amounts. -/
def min (x y : V) : Option V :=
  if le x y then some x else if le y x then some y else none

/-- `max`, or `none` for two incomparable amounts. -/
def max (x y : V) : Option V :=
  if le x y then some y else if le y x then some x else none

theorem min_le {x y m : V} (h : min x y = some m) : le m x ∧ le m y := by
  unfold min at h
  split_ifs at h with hxy hyx <;> cases h
  · exact ⟨le_refl x, hxy⟩
  · exact ⟨hyx, le_refl y⟩

theorem le_max {x y m : V} (h : max x y = some m) : le x m ∧ le y m := by
  unfold max at h
  split_ifs at h with hxy hyx <;> cases h
  · exact ⟨hxy, le_refl y⟩
  · exact ⟨le_refl x, hyx⟩

theorem min_incomparable {x y : V} (hxy : ¬ le x y) (hyx : ¬ le y x) : min x y = none := by
  simp [min, hxy, hyx]

theorem max_incomparable {x y : V} (hxy : ¬ le x y) (hyx : ¬ le y x) : max x y = none := by
  simp [max, hxy, hyx]

end Derived

/-! ## Natural numbers -/

instance instNat : AmountMath ℕ where
  le := (· ≤ ·)
  decLe := inferInstance
  emptyFrom _ := 0
  add x y := some (x + y)
  subtract x y := if y ≤ x then some (x - y) else none
  le_antisymm := Nat.le_antisymm
  subtract_isSome {x y} := by by_cases h : y ≤ x <;> simp [h]
  add_eq_iff_subtract {x y z} := by
    constructor
    · rintro ⟨⟩; simp
    · intro h
      dsimp only at h ⊢
      split_ifs at h with hxz
      cases h; simp [Nat.add_sub_cancel' hxz]
  add_comm x y := by simp [Nat.add_comm]
  add_assoc x y z := by simp [Nat.add_assoc]
  add_emptyFrom x := by simp
  can_grow x := ⟨1, by simp⟩

/-! ## Sets, with disjoint union -/

instance instFinset (α : Type) [DecidableEq α] [Infinite α] : AmountMath (Finset α) where
  le := (· ⊆ ·)
  decLe := inferInstance
  emptyFrom _ := ∅
  add x y := if Disjoint x y then some (x ∪ y) else none
  subtract x y := if y ⊆ x then some (x \ y) else none
  le_antisymm := Finset.Subset.antisymm
  subtract_isSome {x y} := by by_cases h : y ⊆ x <;> simp [h]
  add_eq_iff_subtract {x y z} := by
    constructor
    · intro h
      dsimp only at h ⊢
      split_ifs at h with hd
      cases h
      simp [Finset.subset_union_left, Finset.union_sdiff_cancel_left hd]
    · intro h
      dsimp only at h ⊢
      split_ifs at h with hxz
      cases h
      simp [Finset.disjoint_sdiff, Finset.union_sdiff_of_subset hxz]
  add_comm x y := by simp [disjoint_comm, Finset.union_comm]
  add_assoc x y z := by
    by_cases hxy : Disjoint x y <;> by_cases hyz : Disjoint y z <;>
      by_cases hxz : Disjoint x z <;>
      simp [hxy, hyz, hxz, Finset.disjoint_union_left, Finset.disjoint_union_right,
        Finset.union_assoc]
  add_emptyFrom x := by simp
  can_grow x := by
    obtain ⟨a, ha⟩ := Infinite.exists_not_mem_finset x
    exact ⟨{a}, by simp, by simp [ha]⟩

/-- Plain union is not amount math: `{a} + {a} = {a}` and `{a} + ∅ = {a}` would make
`{a} - {a}` both `{a}` and `∅`. -/
theorem union_not_amountMath {α : Type} [DecidableEq α] [Nonempty α] (A : AmountMath (Finset α))
    (hadd : ∀ x y, A.add x y = some (x ∪ y)) : False := by
  obtain ⟨a⟩ := ‹Nonempty α›
  have h1 : A.subtract {a} {a} = some {a} := A.add_eq_iff_subtract.1 (by simp [hadd])
  have h2 : A.subtract {a} {a} = some ∅ := A.add_eq_iff_subtract.1 (by simp [hadd])
  rw [h1] at h2
  simp at h2

/-! ## Copy-bags (multisets) -/

noncomputable instance instBag (α : Type) [DecidableEq α] [Nonempty α] : AmountMath (α →₀ ℕ) where
  le := (· ≤ ·)
  decLe := inferInstance
  emptyFrom _ := 0
  add x y := some (x + y)
  subtract x y := if y ≤ x then some (x - y) else none
  le_antisymm := _root_.le_antisymm
  subtract_isSome {x y} := by by_cases h : y ≤ x <;> simp [h]
  add_eq_iff_subtract {x y z} := by
    constructor
    · rintro ⟨⟩; simp [le_self_add, add_tsub_cancel_left]
    · intro h
      dsimp only at h ⊢
      split_ifs at h with hxz
      cases h; simp [add_tsub_cancel_of_le hxz]
  add_comm x y := by simp [_root_.add_comm]
  add_assoc x y z := by simp [_root_.add_assoc]
  add_emptyFrom x := by simp
  can_grow x := by
    obtain ⟨a⟩ := ‹Nonempty α›
    exact ⟨Finsupp.single a 1, by simp, by simp⟩

/-- Multisets: the same algebra as copy-bags, and computable, so the corpus can use them. -/
instance instMultiset (α : Type) [DecidableEq α] [Nonempty α] : AmountMath (Multiset α) where
  le := (· ≤ ·)
  decLe := inferInstance
  emptyFrom _ := 0
  add x y := some (x + y)
  subtract x y := if y ≤ x then some (x - y) else none
  le_antisymm := _root_.le_antisymm
  subtract_isSome {x y} := by by_cases h : y ≤ x <;> simp [h]
  add_eq_iff_subtract {x y z} := by
    constructor
    · rintro ⟨⟩; simp [le_self_add, add_tsub_cancel_left]
    · intro h
      dsimp only at h ⊢
      split_ifs at h with hxz
      cases h; simp [add_tsub_cancel_of_le hxz]
  add_comm x y := by simp [_root_.add_comm]
  add_assoc x y z := by simp [_root_.add_assoc]
  add_emptyFrom x := by simp
  can_grow x := by
    obtain ⟨a⟩ := ‹Nonempty α›
    exact ⟨{a}, by simp, by simp⟩

/-! ## Fixed-width naturals don't conform -/

/-- Wrapping addition isn't monotone: the top plus one is zero. -/
theorem wrapping_not_amountMath (n : ℕ) (A : AmountMath (Fin (n + 2)))
    (hle : ∀ x y, A.le x y ↔ x ≤ y) (hadd : ∀ x y, A.add x y = some (x + y)) : False := by
  have h := (hle _ _).1 (le_add_left (A := A) (hadd (Fin.last (n + 1)) 1))
  rw [Fin.last_add_one] at h
  exact absurd h (by simp [Fin.le_def])

/-- Checked addition: defined only when the sum fits. -/
def checkedAdd {n : ℕ} (x y : Fin (n + 1)) : Option (Fin (n + 1)) :=
  if h : x.val + y.val < n + 1 then some ⟨x.val + y.val, h⟩ else none

/-- Checked addition leaves the top nowhere to grow. -/
theorem checked_not_amountMath (n : ℕ) (A : AmountMath (Fin (n + 1)))
    (hadd : ∀ x y, A.add x y = checkedAdd x y) : False := by
  have hz : ∀ y, (checkedAdd (Fin.last n) y).isSome → y = 0 := by
    intro y h
    unfold checkedAdd at h
    split_ifs at h with hy
    · ext; simp at hy ⊢; omega
    · simp at h
  obtain ⟨y, hne, hsome⟩ := A.can_grow (Fin.last n)
  have he := A.add_emptyFrom (Fin.last n)
  rw [hadd] at hsome he
  exact hne ((hz y hsome).trans (hz _ (by simp [he])).symm)

/-! ## Lifting -/

theorem bind_map {α β γ : Type} (o : Option α) (f : α → β) (g : β → Option γ) :
    (o.map f).bind g = o.bind (g ∘ f) := by cases o <;> rfl

theorem map_bind' {α β γ : Type} (o : Option α) (g : α → Option β) (f : β → γ) :
    o.bind (fun a => (g a).map f) = (o.bind g).map f := by cases o <;> rfl

theorem bind_none_fun {α β : Type} (o : Option α) : o.bind (fun _ => (none : Option β)) = none := by
  cases o <;> rfl

/-- Capped (saturating) addition: the sum, or the top if it doesn't fit. -/
def cappedAdd {n : ℕ} (x y : Fin (n + 1)) : Fin (n + 1) :=
  ⟨Nat.min (x.val + y.val) n, Nat.lt_succ_of_le (Nat.min_le_right _ _)⟩

/-- Capped addition is total, commutative and associative, but it forgets, as union does:
`top + 1 = top = (top - 1) + 1`, so `top - 1` would be both `top` and `top - 1`. -/
theorem capped_not_amountMath (n : ℕ) (A : AmountMath (Fin (n + 2)))
    (hadd : ∀ x y, A.add x y = some (cappedAdd x y)) : False := by
  have h1 : A.subtract (Fin.last (n + 1)) 1 = some (Fin.last (n + 1)) :=
    add_subtract_cancel (A := A) (by rw [hadd]; congr 1; ext; simp [cappedAdd])
  have h2 : A.subtract (Fin.last (n + 1)) 1 = some ⟨n, by omega⟩ :=
    add_subtract_cancel (A := A) (by rw [hadd]; congr 1; ext; simp [cappedAdd])
  rw [h1] at h2
  simp [Fin.ext_iff] at h2

/-! ## Brands -/

/-- An amount: a brand and a value. -/
structure Branded (B V : Type) where
  brand : B
  value : V
  deriving DecidableEq

/-- Branded amounts: within a brand, `V`'s math; across brands, nothing is defined. -/
instance instBranded (B V : Type) [DecidableEq B] [A : AmountMath V] :
    AmountMath (Branded B V) where
  le a b := a.brand = b.brand ∧ A.le a.value b.value
  decLe a b := inferInstanceAs (Decidable (_ ∧ _))
  emptyFrom a := ⟨a.brand, A.emptyFrom a.value⟩
  add a b := if a.brand = b.brand then (A.add a.value b.value).map (Branded.mk a.brand) else none
  subtract a b :=
    if a.brand = b.brand then (A.subtract a.value b.value).map (Branded.mk a.brand) else none
  le_antisymm {a b} hab hba := by
    obtain ⟨ab, av⟩ := a
    obtain ⟨bb, bv⟩ := b
    obtain ⟨rfl, h1⟩ := hab
    have := A.le_antisymm h1 hba.2
    simp only at this
    rw [this]
  subtract_isSome {a b} := by
    by_cases h : a.brand = b.brand
    · simp [h, A.subtract_isSome]
    · simp [h, Ne.symm h]
  add_eq_iff_subtract {a b c} := by
    obtain ⟨ab, av⟩ := a
    obtain ⟨bb, bv⟩ := b
    obtain ⟨cb, cv⟩ := c
    by_cases h1 : ab = bb <;> by_cases h2 : cb = ab <;>
      simp [h1, h2, A.add_eq_iff_subtract]; aesop
  add_comm a b := by
    by_cases h : a.brand = b.brand
    · simp [h, A.add_comm a.value]
    · simp [h, Ne.symm h]
  add_assoc a b c := by
    obtain ⟨ab, av⟩ := a
    obtain ⟨bb, bv⟩ := b
    obtain ⟨cb, cv⟩ := c
    dsimp only
    by_cases h1 : ab = bb <;> by_cases h2 : bb = cb
    · subst h1; subst h2
      simp only [if_true, bind_map, Function.comp_def, map_bind']
      rw [A.add_assoc]
    · subst h1
      simp [bind_map, Function.comp_def, h2]
    · subst h2
      simp [bind_map, Function.comp_def, h1]
    · simp [bind_map, Function.comp_def, h1, h2]
  add_emptyFrom a := by simp [A.add_emptyFrom]
  can_grow a := by
    obtain ⟨y, hne, hsome⟩ := A.can_grow a.value
    refine ⟨⟨a.brand, y⟩, ?_, by simpa using hsome⟩
    intro h
    exact hne (congrArg Branded.value h)

/-- Across brands, nothing adds. -/
theorem brand_mismatch_add {B V : Type} [DecidableEq B] [AmountMath V] {a b : Branded B V}
    (h : a.brand ≠ b.brand) : AmountMath.add a b = none := by
  simp [AmountMath.add, h]

/-! ## Kinds side by side -/

/-- Two kinds side by side: within a kind, its math; across kinds, nothing is defined. -/
instance instSum (V W : Type) [A : AmountMath V] [B : AmountMath W] : AmountMath (V ⊕ W) where
  le
    | .inl x, .inl y => A.le x y
    | .inr x, .inr y => B.le x y
    | _, _ => False
  decLe
    | .inl x, .inl y => A.decLe x y
    | .inr x, .inr y => B.decLe x y
    | .inl _, .inr _ => isFalse id
    | .inr _, .inl _ => isFalse id
  emptyFrom
    | .inl x => .inl (A.emptyFrom x)
    | .inr x => .inr (B.emptyFrom x)
  add
    | .inl x, .inl y => (A.add x y).map .inl
    | .inr x, .inr y => (B.add x y).map .inr
    | _, _ => none
  subtract
    | .inl x, .inl y => (A.subtract x y).map .inl
    | .inr x, .inr y => (B.subtract x y).map .inr
    | _, _ => none
  le_antisymm {x y} hxy hyx := by
    cases x <;> cases y <;> simp_all
    · exact A.le_antisymm hxy hyx
    · exact B.le_antisymm hxy hyx
  subtract_isSome {x y} := by
    cases x <;> cases y <;> simp [A.subtract_isSome, B.subtract_isSome]
  add_eq_iff_subtract {x y z} := by
    cases x <;> cases y <;> cases z <;> simp [A.add_eq_iff_subtract, B.add_eq_iff_subtract]
  add_comm x y := by
    cases x <;> cases y <;> simp [A.add_comm, B.add_comm]
  add_assoc x y z := by
    cases x <;> cases y <;> cases z <;>
      simp only [bind_map, map_bind', Function.comp_def, bind_none_fun] <;>
      first
        | rfl
        | (congr 1; exact A.add_assoc _ _ _)
        | (congr 1; exact B.add_assoc _ _ _)
  add_emptyFrom x := by
    cases x <;> simp [A.add_emptyFrom, B.add_emptyFrom]
  can_grow x := by
    cases x with
    | inl x =>
        obtain ⟨y, hne, hs⟩ := A.can_grow x
        exact ⟨.inl y, by simpa using hne, by simpa using hs⟩
    | inr x =>
        obtain ⟨y, hne, hs⟩ := B.can_grow x
        exact ⟨.inr y, by simpa using hne, by simpa using hs⟩

end Amounts
end Rchain
