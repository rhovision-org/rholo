import Lean

namespace Rchain
namespace ERTPNatSurface

/-!
A proposed, sequential Nat surface refinement. A focus splits a finite issuer-wide
holding list into the touched entries and an untouched frame; the representation
does not impose a single shared storage key. It does not replace the set or copyBag
parts of Law 129 or specify the pending REV representation.
-/

abbrev BrandId := Nat
abbrev IssuerId := Nat
abbrev Handle := Nat
abbrev Capability := Nat

def maxAmount : Nat := 2 ^ 63 - 1

structure Purse where
  id : Handle
  issuer : IssuerId
  brand : BrandId
  debit : Capability
  credit : Capability
  qty : Nat
  deriving DecidableEq

structure Payment where
  id : Handle
  issuer : IssuerId
  brand : BrandId
  consume : Capability
  qty : Nat
  deriving DecidableEq

inductive Slot where
  | vacant
  | live (value : Payment)
  | spent (id : Handle)
  deriving DecidableEq

structure Focus where
  purse : Purse
  payment : Slot
  otherPurses : List Purse
  otherPayments : List Slot
  deriving DecidableEq

inductive Refusal where
  | notLive | slotOccupied | wrongBrand | badAuthority | overflow
  | invalidAmount | insufficient | reusedIdentity
  deriving DecidableEq

def liveQty (b : BrandId) : Slot → Nat
  | .live p => if p.brand = b then p.qty else 0
  | .vacant | .spent _ => 0

def purseQty (b : BrandId) (p : Purse) : Nat :=
  if p.brand = b then p.qty else 0

def supply (b : BrandId) (s : Focus) : Nat :=
  purseQty b s.purse + liveQty b s.payment +
    (s.otherPurses.map (purseQty b)).foldl Nat.add 0 + (s.otherPayments.map (liveQty b)).foldl Nat.add 0

def slotIdentity : Slot → Option Handle
  | .vacant => none
  | .live p => some p.id
  | .spent id => some id

def fresh (s : Focus) (id : Handle) : Bool :=
  !(id == s.purse.id || s.otherPurses.any (fun p => p.id == id) ||
    (slotIdentity s.payment == some id) ||
    s.otherPayments.any (fun p => slotIdentity p == some id))

def deposit (s : Focus) (credit consume : Capability) : Except Refusal Focus :=
  match s.payment with
  | .vacant | .spent _ => .error .notLive
  | .live p =>
    if p.issuer ≠ s.purse.issuer ∨ p.brand ≠ s.purse.brand then .error .wrongBrand
    else if credit ≠ s.purse.credit ∨ consume ≠ p.consume then .error .badAuthority
    else if s.purse.qty + p.qty > maxAmount then .error .overflow
    else .ok { s with purse := { s.purse with qty := s.purse.qty + p.qty }, payment := .spent p.id }

def withdraw (s : Focus) (debit : Capability) (qty : Nat) (id : Handle)
    (consume : Capability) : Except Refusal Focus :=
  match s.payment with
  | .live _ | .spent _ => .error .slotOccupied
  | .vacant =>
    if debit ≠ s.purse.debit then .error .badAuthority
    else if qty > maxAmount then .error .invalidAmount
    else if qty > s.purse.qty then .error .insufficient
    else if fresh s id = false then .error .reusedIdentity
    else .ok { s with
      purse := { s.purse with qty := s.purse.qty - qty }
      payment := .live ⟨id, s.purse.issuer, s.purse.brand, consume, qty⟩ }

def observedState (s : Focus) : Except Refusal Focus → Focus
  | .error _ => s
  | .ok t => t

theorem refusal_preserves_asset_state (s : Focus) (why : Refusal) :
    observedState s (.error why) = s := rfl

theorem no_deposit_of_spent (s : Focus) (id : Handle) (c p : Capability)
    (h : s.payment = .spent id) : deposit s c p = .error .notLive := by
  simp [deposit,h]

theorem deposit_sound {s t : Focus} {c k : Capability} (h : deposit s c k = .ok t) :
    (∀ b, supply b t = supply b s) ∧
    (∀ c' k', deposit t c' k' = .error .notLive) ∧
    t.otherPurses = s.otherPurses ∧ t.otherPayments = s.otherPayments := by
  cases hp : s.payment with
  | vacant => simp [deposit,hp] at h
  | spent id => simp [deposit,hp] at h
  | live p =>
    simp only [deposit,hp] at h
    split at h
    · contradiction
    · rename_i hb
      have same : p.brand = s.purse.brand := Decidable.byContradiction (fun unequal => hb (Or.inr unequal))
      split at h
      · contradiction
      · split at h
        · contradiction
        · cases h
          refine ⟨?_, ?_, rfl, rfl⟩
          · intro b
            by_cases hbrand : s.purse.brand = b
            · simp [supply,purseQty,liveQty,hp,same,hbrand]
            · simp [supply,purseQty,liveQty,hp,same,hbrand]
          · intro c' k'
            rfl

theorem withdraw_sound {s t : Focus} {k c : Capability} {n : Nat} {id : Handle}
    (h : withdraw s k n id c = .ok t) :
    (∀ b, supply b t = supply b s) ∧
    t.payment = .live ⟨id,s.purse.issuer,s.purse.brand,c,n⟩ ∧ fresh s id = true ∧
    t.otherPurses = s.otherPurses ∧ t.otherPayments = s.otherPayments := by
  cases hp : s.payment with
  | live p => simp [withdraw,hp] at h
  | spent prev => simp [withdraw,hp] at h
  | vacant =>
    simp only [withdraw,hp] at h
    split at h
    · contradiction
    · split at h
      · contradiction
      · split at h
        · contradiction
        · rename_i afford
          split at h
          · contradiction
          · rename_i fresh_ne
            cases h
            refine ⟨?_, rfl, ?_, rfl, rfl⟩
            · intro b
              by_cases hb : s.purse.brand = b
              · simp [supply,purseQty,liveQty,hp,hb]
                omega
              · simp [supply,purseQty,liveQty,hp,hb]
            · cases hf : fresh s id <;> simp_all

theorem deposit_requires_bound_authorities {s t : Focus} {p : Payment} {c k : Capability}
    (hp : s.payment = .live p) (h : deposit s c k = .ok t) :
    p.issuer = s.purse.issuer ∧ p.brand = s.purse.brand ∧
    c = s.purse.credit ∧ k = p.consume := by
  simp only [deposit,hp] at h
  split at h
  · contradiction
  · rename_i issuerBrand
    split at h
    · contradiction
    · rename_i creditConsume
      exact ⟨
        Decidable.byContradiction (fun x => issuerBrand (Or.inl x)),
        Decidable.byContradiction (fun x => issuerBrand (Or.inr x)),
        Decidable.byContradiction (fun x => creditConsume (Or.inl x)),
        Decidable.byContradiction (fun x => creditConsume (Or.inr x))⟩

theorem withdraw_requires_bound_authority {s t : Focus} {k c : Capability} {n : Nat} {id : Handle}
    (h : withdraw s k n id c = .ok t) : k = s.purse.debit ∧ n ≤ maxAmount ∧ n ≤ s.purse.qty := by
  cases hp : s.payment with
  | live p => simp [withdraw,hp] at h
  | spent prev => simp [withdraw,hp] at h
  | vacant =>
    simp only [withdraw,hp] at h
    split at h
    · contradiction
    · rename_i key
      split at h
      · contradiction
      · rename_i bounded
        split at h
        · contradiction
        · rename_i funded
          exact ⟨Decidable.byContradiction key, Nat.le_of_not_lt bounded, Nat.le_of_not_lt funded⟩

/-- An authorization binding obtained from the issuer registry, not from amount data. -/
structure IssuerBinding where
  issuer : IssuerId
  brand : BrandId
  mintAuthority : Capability

def mint (s : Focus) (registry : IssuerBinding) (auth : Capability)
    (qty : Nat) (id : Handle) (consume : Capability) : Except Refusal Focus :=
  match s.payment with
  | .live _ | .spent _ => .error .slotOccupied
  | .vacant =>
    if registry.issuer ≠ s.purse.issuer ∨ registry.brand ≠ s.purse.brand then .error .wrongBrand
    else if auth ≠ registry.mintAuthority then .error .badAuthority
    else if qty > maxAmount then .error .invalidAmount
    else if fresh s id = false then .error .reusedIdentity
    else .ok { s with payment := .live ⟨id, registry.issuer, registry.brand, consume, qty⟩ }

def burn (s : Focus) (issuer : IssuerId) (brand : BrandId) (consume : Capability) :
    Except Refusal Focus :=
  match s.payment with
  | .vacant | .spent _ => .error .notLive
  | .live p =>
    if p.issuer ≠ issuer ∨ p.brand ≠ brand then .error .wrongBrand
    else if consume ≠ p.consume then .error .badAuthority
    else .ok { s with payment := .spent p.id }

theorem mint_supply {s t : Focus} {r : IssuerBinding} {key c : Capability} {n : Nat} {id : Handle}
    (h : mint s r key n id c = .ok t) :
    key = r.mintAuthority ∧ fresh s id = true ∧
    (∀ b, supply b t = supply b s + (if r.brand = b then n else 0)) := by
  cases hp : s.payment with
  | live p => simp [mint,hp] at h
  | spent prev => simp [mint,hp] at h
  | vacant =>
    simp only [mint,hp] at h
    split at h
    · contradiction
    · split at h
      · contradiction
      · rename_i keyGood
        split at h
        · contradiction
        · split at h
          · contradiction
          · rename_i freshGood
            cases h
            refine ⟨Decidable.byContradiction keyGood, ?_, ?_⟩
            · cases hf : fresh s id <;> simp_all
            · intro b
              by_cases hb : r.brand = b
              · simp [supply,liveQty,hp,hb]
                omega
              · simp [supply,liveQty,hp,hb]

theorem burn_supply {s t : Focus} {p : Payment} {i : IssuerId} {b : BrandId} {c : Capability}
    (hp : s.payment = .live p) (h : burn s i b c = .ok t) :
    i = p.issuer ∧ b = p.brand ∧ c = p.consume ∧
    (∀ k, supply k t + (if p.brand = k then p.qty else 0) = supply k s) := by
  simp only [burn,hp] at h
  split at h
  · contradiction
  · rename_i issuerBrand
    split at h
    · contradiction
    · rename_i keyGood
      cases h
      refine ⟨?_, ?_, Decidable.byContradiction keyGood, ?_⟩
      · exact (Decidable.byContradiction (fun x => issuerBrand (Or.inl x))).symm
      · exact (Decidable.byContradiction (fun x => issuerBrand (Or.inr x))).symm
      · intro k
        by_cases hb : p.brand = k
        · simp [supply,liveQty,hp,hb]
          omega
        · simp [supply,liveQty,hp,hb]

def sample : Focus := ⟨⟨1,7,11,91,92,3⟩,
    .live ⟨2,7,11,93,2⟩, [], []⟩

theorem sample_deposit_preserves : (observedState sample (deposit sample 92 93)).purse.qty = 5 := by decide

theorem sample_wrong_authority_refused : deposit sample 92 0 = .error .badAuthority := rfl

/- A mathematical negative control only: a transition that credits the purse but
   keeps the old payment live changes the issuer total and cannot refine deposit. -/
def sample_unconsumed_mutant : Focus := { sample with purse := { sample.purse with qty := 5 } }

theorem sample_mutant_falsified : supply 11 sample_unconsumed_mutant ≠ supply 11 sample := by decide

end ERTPNatSurface
end Rchain
