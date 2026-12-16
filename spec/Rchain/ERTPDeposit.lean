import Rchain.Amount

/-!
# Deposit obligations for the #758 decision

One Nat issuer, already authenticated calls, existing purses and stable payment
identities. A live zero is distinct from a consumed payment. No operation in this
fragment reissues an identity. A refusal returns no successor.

This is a sequential specification for comparing sibling outcomes (#759, finding 9).
Commutation in this model says nothing about whether a concrete merge accepts
both blocks. No representation, REV policy or new register status is assumed.
-/

namespace Rchain.ERTPDeposit

open Rchain.Amount

structure State where
  live : Nat → Option Nat
  balance : Nat → Nat

/-- The local effect after a successful checked addition. -/
def credit (s : State) (p dst total : Nat) : State where
  live := fun i => if i = p then none else s.live i
  balance := fun i => if i = dst then total else s.balance i

def deposit (s : State) (p dst : Nat) : Option State :=
  match s.live p with
  | none => none
  | some n =>
    match checkedNatAdd (s.balance dst) n with
    | none => none
    | some total => some (credit s p dst total)

variable {s t : State} {p q a b x y : Nat}

theorem deposit_ok (hp : s.live p = some x) (fits : s.balance a + x ≤ i64Max) :
    deposit s p a = some (credit s p a (s.balance a + x)) := by
  simp only [deposit, hp, checkedNatAdd_eq_add fits]

theorem overflow_refused (hp : s.live p = some x) (over : i64Max < s.balance a + x) :
    deposit s p a = none := by
  simp only [deposit, hp, checkedNatAdd_refuses over]

/-- Exact local accounting and frame conditions for every successful call. -/
theorem effect (h : deposit s p a = some t) :
    ∃ n, s.live p = some n ∧ t.live p = none ∧
      t.balance a = s.balance a + n ∧ t.balance a ≤ i64Max ∧
      (∀ i, i ≠ p → t.live i = s.live i) ∧
      (∀ i, i ≠ a → t.balance i = s.balance i) := by
  cases hp : s.live p with
  | none => simp [deposit, hp] at h
  | some n =>
    by_cases fits : s.balance a + n ≤ i64Max
    · rw [deposit_ok hp fits] at h
      cases h
      refine ⟨n, by simp [hp], ?_, ?_, ?_, ?_, ?_⟩
      · simp [credit]
      · simp [credit]
      · simpa [credit] using fits
      · intro i hi
        simp [credit, hi]
      · intro i hi
        simp [credit, hi]
    · rw [overflow_refused hp (Nat.lt_of_not_ge fits)] at h
      cases h

inductive Deposits : State → State → Prop where
  | refl (s : State) : Deposits s s
  | next {u v w : State} {id dst : Nat} :
      Deposits u v → deposit v id dst = some w → Deposits u w

theorem stays_spent (steps : Deposits s t) :
    s.live p = none → t.live p = none := by
  induction steps with
  | refl => exact fun h => h
  | @next u v w id dst _ h ih =>
    intro dead
    obtain ⟨_, _, spent, _, _, frame, _⟩ := effect h
    by_cases same : p = id
    · subst id
      exact spent
    · exact (frame p same).trans (ih dead)

theorem no_second_credit {u : State} (h : deposit s p a = some t)
    (steps : Deposits t u) (dst : Nat) : deposit u p dst = none := by
  obtain ⟨_, _, spent, _⟩ := effect h
  simp [deposit, stays_spent steps spent]

private theorem credit_commutes (ids : p ≠ q) (purses : a ≠ b) :
    credit (credit s p a x) q b y = credit (credit s q b y) p a x := by
  simp only [credit, State.mk.injEq]
  constructor
  · funext i
    by_cases h : i = p
    · subst i
      simp [ids]
    · simp [h]
  · funext i
    by_cases h : i = a
    · subst i
      simp [purses]
    · simp [h]

/-- Both orders succeed and agree on every identity and purse. The two
per-purse bounds suffice, with no assumption about total issuer supply. -/
theorem independent_deposits (ids : p ≠ q) (purses : a ≠ b)
    (hp : s.live p = some x) (hq : s.live q = some y)
    (hx : s.balance a + x ≤ i64Max) (hy : s.balance b + y ≤ i64Max) :
    ∃ left right both,
      deposit s p a = some left ∧ deposit s q b = some right ∧
      deposit left q b = some both ∧ deposit right p a = some both := by
  let l := credit s p a (s.balance a + x)
  let r := credit s q b (s.balance b + y)
  refine ⟨l, r, credit l q b (s.balance b + y), deposit_ok hp hx, deposit_ok hq hy, ?_, ?_⟩
  · have live : l.live q = some y := by simp [l, credit, Ne.symm ids, hq]
    have bal : l.balance b = s.balance b := by simp [l, credit, Ne.symm purses]
    simp only [deposit, live, bal, checkedNatAdd_eq_add hy]
  · have live : r.live p = some x := by simp [r, credit, ids, hp]
    have bal : r.balance a = s.balance a := by simp [r, credit, purses]
    simp only [deposit, live, bal, checkedNatAdd_eq_add hx]
    exact congrArg some (credit_commutes (s := s) (x := s.balance a + x)
      (y := s.balance b + y) ids purses).symm

end Rchain.ERTPDeposit
