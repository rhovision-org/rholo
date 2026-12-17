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
  | @next _ _ id _ _ h ih =>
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

/-!
## Payment lifecycle and conserved accounting (decision preparation)

One authenticated Nat issuer, a finite universe of payment identities and
existing purses. Freshness is a guard on a supplied identity, not a proposed
allocator or storage layout. Unused, live (including zero), and spent are
distinct. Spent slots are never reused in the modeled history. The finite
universe may exhaust; there is no liveness claim about mint or withdrawal.

Issued and burned are mathematical history counters, not proposed shared
production cells. Transfers update neither. The model imposes the existing
per-amount arithmetic bound, not the proposed aggregate issuance cap.
Conservation here is of a zero-initial-supply sequential Nat issuer; REV
backing, authentication, external decoding, brand checks, merge acceptance,
genesis and committed-state refinement remain separate obligations.
No law-register change or architectural ratification is claimed.
-/

namespace Rchain.ERTPDeposit.Lifecycle

open Rchain.Amount

set_option autoImplicit false

inductive Slot where
  | unused
  | live (n : Nat)
  | spent
  deriving DecidableEq

def Slot.amount : Slot → Nat
  | .live n => n
  | _ => 0

structure State (P A : Nat) where
  payments : Fin P → Slot
  purses : Fin A → Nat
  issued : Nat
  burned : Nat

variable {P A : Nat}

def initial (P A : Nat) : State P A where
  payments := fun _ => .unused
  purses := fun _ => 0
  issued := 0
  burned := 0

def put {ι α : Type} [DecidableEq ι] (f : ι → α) (a : ι) (v : α) : ι → α :=
  fun i => if i = a then v else f i

def State.outstanding (s : State P A) : Nat :=
  Finset.univ.sum s.purses + Finset.univ.sum (fun p => (s.payments p).amount)

def Accounted (s : State P A) : Prop :=
  s.outstanding + s.burned = s.issued

def PerAmountBound (s : State P A) : Prop :=
  (∀ a, s.purses a ≤ i64Max) ∧ (∀ p, (s.payments p).amount ≤ i64Max)

/-- Exact finite accounting for replacing one entry; no hypothesis about other
entries, no subtraction that could truncate a conservation error. -/
private theorem sum_put {ι α : Type} [Fintype ι] [DecidableEq ι]
    (value : α → Nat) (f : ι → α) (a : ι) (v : α) :
    (Finset.univ.sum fun i => value (put f a v i)) + value (f a) =
      (Finset.univ.sum fun i => value (f i)) + value v := by
  have single (n : Nat) : (Finset.univ.sum fun i : ι => if i = a then n else 0) = n := by
    calc
      _ = (if a = a then n else 0) := by
        apply Finset.sum_eq_single a
        · intro b _ hba
          simp [hba]
        · intro ha
          exact (ha (Finset.mem_univ a)).elim
      _ = n := by simp
  have h :
      (Finset.univ.sum fun i : ι =>
        value (put f a v i) + (if i = a then value (f a) else 0)) =
      (Finset.univ.sum fun i : ι =>
        value (f i) + (if i = a then value v else 0)) := by
    apply Finset.sum_congr rfl
    intro i _
    by_cases hi : i = a
    · subst i
      simp [put, Nat.add_comm]
    · simp [put, hi]
  simpa only [Finset.sum_add_distrib, single] using h

private theorem put_bounded {ι α : Type} [DecidableEq ι] (value : α → Nat)
    (f : ι → α) (a : ι) (v : α) (all : ∀ i, value (f i) ≤ i64Max)
    (hv : value v ≤ i64Max) : ∀ i, value (put f a v i) ≤ i64Max := by
  intro i
  by_cases hi : i = a
  · subst i
    simpa [put] using hv
  · simpa [put, hi] using all i

/-- Unchecked effect constructors. Only the guarded transition relation and
the executable dispatcher below define accepted operations. -/
def mintEffect (s : State P A) (p : Fin P) (n : Nat) : State P A :=
  { s with payments := put s.payments p (.live n), issued := s.issued + n }

def depositEffect (s : State P A) (p : Fin P) (a : Fin A) (n : Nat) : State P A :=
  { s with payments := put s.payments p .spent,
           purses := put s.purses a (s.purses a + n) }

def withdrawEffect (s : State P A) (a : Fin A) (p : Fin P) (n : Nat) : State P A :=
  { s with payments := put s.payments p (.live n),
           purses := put s.purses a (s.purses a - n) }

def burnEffect (s : State P A) (p : Fin P) (n : Nat) : State P A :=
  { s with payments := put s.payments p .spent, burned := s.burned + n }

inductive Action (P A : Nat) where
  | mint (p : Fin P) (n : Nat)
  | deposit (p : Fin P) (a : Fin A)
  | withdraw (a : Fin A) (p : Fin P) (n : Nat)
  | burn (p : Fin P)

/-- The guards read the old state. Refusal returns no successor. In particular
a zero live payment is a live identity, not an absent or spent one. -/
def execute (s : State P A) : Action P A → Option (State P A)
  | .mint p n =>
    if s.payments p = .unused ∧ n ≤ i64Max then some (mintEffect s p n) else none
  | .deposit p a =>
    match s.payments p with
    | .live n =>
      match checkedNatAdd (s.purses a) n with
      | some _ => some (depositEffect s p a n)
      | none => none
    | _ => none
  | .withdraw a p n =>
    if s.payments p = .unused ∧ n ≤ s.purses a ∧ n ≤ i64Max
    then some (withdrawEffect s a p n) else none
  | .burn p =>
    match s.payments p with
    | .live n => some (burnEffect s p n)
    | _ => none

inductive Step : State P A → Action P A → State P A → Prop where
  | mint (s : State P A) (p : Fin P) (n : Nat)
      (fresh : s.payments p = .unused) (fits : n ≤ i64Max) :
      Step s (.mint p n) (mintEffect s p n)
  | deposit (s : State P A) (p : Fin P) (a : Fin A) (n : Nat)
      (live : s.payments p = .live n) (fits : s.purses a + n ≤ i64Max) :
      Step s (.deposit p a) (depositEffect s p a n)
  | withdraw (s : State P A) (a : Fin A) (p : Fin P) (n : Nat)
      (fresh : s.payments p = .unused) (funds : n ≤ s.purses a) (fits : n ≤ i64Max) :
      Step s (.withdraw a p n) (withdrawEffect s a p n)
  | burn (s : State P A) (p : Fin P) (n : Nat) (live : s.payments p = .live n) :
      Step s (.burn p) (burnEffect s p n)

variable {s t : State P A} {op : Action P A}

theorem execute_sound (h : execute s op = some t) : Step s op t := by
  cases op with
  | mint p n =>
    by_cases good : s.payments p = .unused ∧ n ≤ i64Max
    · simp only [execute, if_pos good, Option.some.injEq] at h
      subst t
      exact .mint s p n good.1 good.2
    · simp [execute, good] at h
  | deposit p a =>
    cases hp : s.payments p with
    | unused => simp [execute, hp] at h
    | spent => simp [execute, hp] at h
    | live n =>
      by_cases fits : s.purses a + n ≤ i64Max
      · simp only [execute, hp, checkedNatAdd_eq_add fits, Option.some.injEq] at h
        subst t
        exact .deposit s p a n hp fits
      · simp [execute, hp, checkedNatAdd_refuses (Nat.lt_of_not_ge fits)] at h
  | withdraw a p n =>
    by_cases good : s.payments p = .unused ∧ n ≤ s.purses a ∧ n ≤ i64Max
    · simp only [execute, if_pos good, Option.some.injEq] at h
      subst t
      exact .withdraw s a p n good.1 good.2.1 good.2.2
    · simp [execute, good] at h
  | burn p =>
    cases hp : s.payments p with
    | unused => simp [execute, hp] at h
    | spent => simp [execute, hp] at h
    | live n =>
      simp only [execute, hp, Option.some.injEq] at h
      subst t
      exact .burn s p n hp

theorem execute_complete (h : Step s op t) : execute s op = some t := by
  cases h <;> simp [execute, checkedNatAdd, *]

theorem execute_iff : execute s op = some t ↔ Step s op t :=
  ⟨execute_sound, execute_complete⟩

-- Name the same sums in the replacement identities and the goal.
-- Reduce the touched slot amount separately, not under the aggregate sum.
private def paymentTotal (f : Fin P → Slot) : Nat :=
  Finset.univ.sum fun p => (f p).amount

private def purseTotal (f : Fin A → Nat) : Nat :=
  Finset.univ.sum fun a => f a

/-- The checked transitions have exact deltas, even before assuming any
global accounting invariant. -/
theorem mint_total {p : Fin P} {n : Nat} (fresh : s.payments p = .unused) :
    (mintEffect s p n).outstanding = s.outstanding + n := by
  have hp := sum_put Slot.amount s.payments p (.live n)
  change paymentTotal (put s.payments p (.live n)) + (s.payments p).amount =
    paymentTotal s.payments + n at hp
  have old : (s.payments p).amount = 0 := by simp only [fresh, Slot.amount]
  rw [old, Nat.add_zero] at hp
  change purseTotal s.purses + paymentTotal (put s.payments p (.live n)) =
    purseTotal s.purses + paymentTotal s.payments + n
  omega

theorem deposit_total {p : Fin P} {a : Fin A} {n : Nat}
    (live : s.payments p = .live n) :
    (depositEffect s p a n).outstanding = s.outstanding := by
  have hp := sum_put Slot.amount s.payments p .spent
  change paymentTotal (put s.payments p .spent) + (s.payments p).amount =
    paymentTotal s.payments + 0 at hp
  have old : (s.payments p).amount = n := by simp only [live, Slot.amount]
  rw [old, Nat.add_zero] at hp
  have ha := sum_put (fun x : Nat => x) s.purses a (s.purses a + n)
  change purseTotal (put s.purses a (s.purses a + n)) + s.purses a =
    purseTotal s.purses + (s.purses a + n) at ha
  change purseTotal (put s.purses a (s.purses a + n)) +
    paymentTotal (put s.payments p .spent) =
    purseTotal s.purses + paymentTotal s.payments
  omega

theorem withdraw_total {p : Fin P} {a : Fin A} {n : Nat}
    (fresh : s.payments p = .unused) (funds : n ≤ s.purses a) :
    (withdrawEffect s a p n).outstanding = s.outstanding := by
  have hp := sum_put Slot.amount s.payments p (.live n)
  change paymentTotal (put s.payments p (.live n)) + (s.payments p).amount =
    paymentTotal s.payments + n at hp
  have old : (s.payments p).amount = 0 := by simp only [fresh, Slot.amount]
  rw [old, Nat.add_zero] at hp
  have ha := sum_put (fun x : Nat => x) s.purses a (s.purses a - n)
  change purseTotal (put s.purses a (s.purses a - n)) + s.purses a =
    purseTotal s.purses + (s.purses a - n) at ha
  change purseTotal (put s.purses a (s.purses a - n)) +
    paymentTotal (put s.payments p (.live n)) =
    purseTotal s.purses + paymentTotal s.payments
  omega

theorem burn_total {p : Fin P} {n : Nat} (live : s.payments p = .live n) :
    (burnEffect s p n).outstanding + n = s.outstanding := by
  have hp := sum_put Slot.amount s.payments p .spent
  change paymentTotal (put s.payments p .spent) + (s.payments p).amount =
    paymentTotal s.payments + 0 at hp
  have old : (s.payments p).amount = n := by simp only [live, Slot.amount]
  rw [old, Nat.add_zero] at hp
  change purseTotal s.purses + paymentTotal (put s.payments p .spent) + n =
    purseTotal s.purses + paymentTotal s.payments
  omega

theorem initial_accounted (P A : Nat) : Accounted (initial P A) := by
  simp [Accounted, State.outstanding, initial, Slot.amount]

theorem initial_bounded (P A : Nat) : PerAmountBound (initial P A) := by
  simp [PerAmountBound, initial, Slot.amount]

theorem step_accounted (h : Step s op t) (ha : Accounted s) : Accounted t := by
  cases h with
  | mint p n fresh fits =>
    have delta := mint_total (s := s) (n := n) fresh
    change (mintEffect s p n).outstanding + s.burned = s.issued + n
    unfold Accounted at ha
    omega
  | deposit p a n live fits =>
    have delta := deposit_total (s := s) (a := a) live
    change (depositEffect s p a n).outstanding + s.burned = s.issued
    unfold Accounted at ha
    omega
  | withdraw a p n fresh funds fits =>
    have delta := withdraw_total (s := s) fresh funds
    change (withdrawEffect s a p n).outstanding + s.burned = s.issued
    unfold Accounted at ha
    omega
  | burn p n live =>
    have delta := burn_total (s := s) live
    change (burnEffect s p n).outstanding + (s.burned + n) = s.issued
    unfold Accounted at ha
    omega

theorem step_bounded (h : Step s op t) (hb : PerAmountBound s) : PerAmountBound t := by
  rcases hb with ⟨purses, payments⟩
  cases h with
  | mint p n fresh fits =>
    exact ⟨purses, put_bounded Slot.amount s.payments p (.live n) payments fits⟩
  | deposit p a n live fits =>
    exact ⟨put_bounded (fun x : Nat => x) s.purses a (s.purses a + n) purses fits,
      put_bounded Slot.amount s.payments p .spent payments (Nat.zero_le _)⟩
  | withdraw a p n fresh funds fits =>
    exact ⟨put_bounded (fun x : Nat => x) s.purses a (s.purses a - n) purses
        (Nat.le_trans (Nat.sub_le _ _) (purses a)),
      put_bounded Slot.amount s.payments p (.live n) payments fits⟩
  | burn p n live =>
    exact ⟨purses, put_bounded Slot.amount s.payments p .spent payments (Nat.zero_le _)⟩

private theorem put_preserves_spent {f : Fin P → Slot} {i p : Fin P} {v : Slot}
    (dead : f i = .spent) (notDead : f p ≠ .spent) : put f p v i = .spent := by
  by_cases same : i = p
  · subst i
    exact False.elim (notDead dead)
  · simp [put, same, dead]

/-- Even a mixed history cannot resurrect a consumed identity. -/
theorem spent_step {i : Fin P} (h : Step s op t) (dead : s.payments i = .spent) :
    t.payments i = .spent := by
  cases h with
  | mint p n fresh fits =>
    exact put_preserves_spent dead (by simp [fresh])
  | deposit p a n live fits =>
    exact put_preserves_spent dead (by simp [live])
  | withdraw a p n fresh funds fits =>
    exact put_preserves_spent dead (by simp [fresh])
  | burn p n live =>
    exact put_preserves_spent dead (by simp [live])

theorem deposit_spent {p : Fin P} {a : Fin A}
    (h : Step s (.deposit p a) t) : t.payments p = .spent := by
  cases h
  simp [depositEffect, put]

theorem burn_spent {p : Fin P} (h : Step s (.burn p) t) : t.payments p = .spent := by
  cases h
  simp [burnEffect, put]

inductive History : State P A → State P A → Prop where
  | refl (s : State P A) : History s s
  | next {u v w : State P A} {action : Action P A} :
      History u v → Step v action w → History u w

theorem history_accounted (h : History s t) : Accounted s → Accounted t := by
  induction h with
  | refl => exact fun hs => hs
  | next _prior step ih => exact fun hs => step_accounted step (ih hs)

theorem history_bounded (h : History s t) : PerAmountBound s → PerAmountBound t := by
  induction h with
  | refl => exact fun hs => hs
  | next _prior step ih => exact fun hs => step_bounded step (ih hs)

theorem reachable_invariants (h : History (initial P A) t) :
    Accounted t ∧ PerAmountBound t :=
  ⟨history_accounted h (initial_accounted P A), history_bounded h (initial_bounded P A)⟩

theorem history_spent {i : Fin P} (h : History s t) :
    s.payments i = .spent → t.payments i = .spent := by
  induction h with
  | refl => exact fun dead => dead
  | next _prior step ih => exact fun dead => spent_step step (ih dead)

theorem spent_refuses {p : Fin P} (dead : s.payments p = .spent)
    (a : Fin A) (n : Nat) :
    execute s (.mint p n) = none ∧ execute s (.withdraw a p n) = none ∧
    execute s (.deposit p a) = none ∧ execute s (.burn p) = none := by
  simp [execute, dead]

theorem no_reuse_after_deposit {p : Fin P} {a : Fin A} {u : State P A}
    (h : execute s (.deposit p a) = some t) (later : History t u) (dst : Fin A) (n : Nat) :
    execute u (.mint p n) = none ∧ execute u (.withdraw dst p n) = none ∧
    execute u (.deposit p dst) = none ∧ execute u (.burn p) = none :=
  spent_refuses (history_spent later (deposit_spent (execute_sound h))) dst n

theorem no_reuse_after_burn {p : Fin P} {u : State P A}
    (h : execute s (.burn p) = some t) (later : History t u) (dst : Fin A) (n : Nat) :
    execute u (.mint p n) = none ∧ execute u (.withdraw dst p n) = none ∧
    execute u (.deposit p dst) = none ∧ execute u (.burn p) = none :=
  spent_refuses (history_spent later (burn_spent (execute_sound h))) dst n

/-- Non-vacuity: zero is a genuinely live payment, and its consumption is
observable even though the transferred amount is zero. -/
theorem zero_lifecycle :
    ∃ v w : State 1 1,
      execute (initial 1 1) (.mint 0 0) = some v ∧
      v.payments 0 = .live 0 ∧
      execute v (.deposit 0 0) = some w ∧
      w.payments 0 = .spent ∧
      execute w (.mint 0 0) = none := by
  let v := mintEffect (initial 1 1) 0 0
  let w := depositEffect v 0 0 0
  refine ⟨v, w, ?_, ?_, ?_, ?_, ?_⟩
  · simp [v, execute, initial]
  · simp [v, mintEffect, put]
  · simp [v, w, execute, mintEffect, initial, put, checkedNatAdd]
  · simp [w, depositEffect, put]
  · simp [w, execute, depositEffect, put]

/-- Counterexample to inferring an aggregate cap from the present per-amount
checks. Both mints are actual accepted transitions from the empty state.
This does not select a new supply policy. -/
theorem per_amount_bound_not_aggregate :
    ∃ w : State 2 1, History (initial 2 1) w ∧ Accounted w ∧
      PerAmountBound w ∧ i64Max < w.outstanding := by
  let u := initial 2 1
  let v := mintEffect u 0 i64Max
  let w := mintEffect v 1 1
  have fresh0 : u.payments 0 = .unused := rfl
  have ne : (1 : Fin 2) ≠ 0 := by decide
  have fresh1 : v.payments 1 = .unused := by simp [v, u, mintEffect, put, ne, initial]
  have fits : 1 ≤ i64Max := by norm_num [i64Max]
  have h1 : Step u (.mint 0 i64Max) v := .mint u 0 i64Max fresh0 (Nat.le_refl _)
  have h2 : Step v (.mint 1 1) w := .mint v 1 1 fresh1 fits
  have history : History (initial 2 1) w := .next (.next (.refl u) h1) h2
  have inv := reachable_invariants history
  have total0 : u.outstanding = 0 := by simp [u, initial, State.outstanding, Slot.amount]
  have total1 : v.outstanding = u.outstanding + i64Max := mint_total fresh0
  have total2 : w.outstanding = v.outstanding + 1 := mint_total fresh1
  exact ⟨w, history, inv.1, inv.2, by omega⟩

/-- These refusals are properties of the executable transition, rather than
an invariant imposed on its successors. The input domain is already Nat and
the identifiers already belong to their respective finite domains. -/
theorem mint_overflow_refused {p : Fin P} {n : Nat} (over : i64Max < n) :
    execute s (.mint p n) = none := by
  simp [execute, Nat.not_le.mpr over]

theorem deposit_overflow_refused {p : Fin P} {a : Fin A} {n : Nat}
    (live : s.payments p = .live n) (over : i64Max < s.purses a + n) :
    execute s (.deposit p a) = none := by
  simp [execute, live, checkedNatAdd_refuses over]

theorem withdraw_insufficient_refused {a : Fin A} {p : Fin P} {n : Nat}
    (over : s.purses a < n) : execute s (.withdraw a p n) = none := by
  simp [execute, Nat.not_le.mpr over]

theorem unused_refuses_consumption {p : Fin P} (fresh : s.payments p = .unused)
    (a : Fin A) : execute s (.deposit p a) = none ∧ execute s (.burn p) = none := by
  simp [execute, fresh]

/-- A reachable nonzero history exercising all four operations. Mint seven,
deposit it, withdraw three under a distinct fresh identity, and burn that
payment. The two identities remain spent and four units remain in the purse. -/
theorem nonzero_lifecycle :
    ∃ w : State 2 1, History (initial 2 1) w ∧
      w.purses 0 = 4 ∧ w.payments 0 = .spent ∧ w.payments 1 = .spent ∧
      w.issued = 7 ∧ w.burned = 3 ∧ w.outstanding = 4 := by
  let u := initial 2 1
  let v := mintEffect u 0 7
  let x := depositEffect v 0 0 7
  let y := withdrawEffect x 0 1 3
  let w := burnEffect y 1 3
  have ne : (1 : Fin 2) ≠ 0 := by decide
  have h1 : Step u (.mint 0 7) v := .mint u 0 7 rfl (by norm_num [i64Max])
  have hp : v.payments 0 = .live 7 := by simp [v, mintEffect, put]
  have fit : v.purses 0 + 7 ≤ i64Max := by
    norm_num [v, u, mintEffect, initial, i64Max]
  have h2 : Step v (.deposit 0 0) x := .deposit v 0 0 7 hp fit
  have fresh : x.payments 1 = .unused := by
    simp [x, v, u, depositEffect, mintEffect, initial, put, ne]
  have balance : x.purses 0 = 7 := by
    simp [x, v, u, depositEffect, mintEffect, initial, put]
  have funds : 3 ≤ x.purses 0 := by omega
  have h3 : Step x (.withdraw 0 1 3) y :=
    .withdraw x 0 1 3 fresh funds (by norm_num [i64Max])
  have hq : y.payments 1 = .live 3 := by simp [y, withdrawEffect, put]
  have h4 : Step y (.burn 1) w := .burn y 1 3 hq
  have hist : History (initial 2 1) w :=
    .next (.next (.next (.next (.refl u) h1) h2) h3) h4
  have tail : History x w := .next (.next (.refl x) h3) h4
  have issued : w.issued = 7 := rfl
  have burned : w.burned = 3 := rfl
  have accounted := (reachable_invariants hist).1
  unfold Accounted at accounted
  refine ⟨w, hist, ?_, history_spent tail (deposit_spent h2),
    burn_spent h4, issued, burned, by omega⟩
  simp [w, y, burnEffect, withdrawEffect, put, balance]

#print axioms execute_iff
#print axioms reachable_invariants
#print axioms no_reuse_after_deposit
#print axioms no_reuse_after_burn
#print axioms per_amount_bound_not_aggregate
#print axioms nonzero_lifecycle

end Rchain.ERTPDeposit.Lifecycle
