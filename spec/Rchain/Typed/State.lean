import Rchain.Progress
import Rchain.Supervisor

/-!
# Law 132 — typed protocol state

This module is the kernel the consensus, messaging and node-state models share. Law 131 made a
supervisor's non-progress state carry a named reason and a safe fallback. Law 132 generalises the
same discipline to any protocol state:

* a **phase** type and a family of state types indexed by the phase;
* a phase-indexed **event** type, so an event cannot be applied to a phase that does not accept it;
* a **`reduce`** function that is total on well-formed states and returns an `Outcome`, where every
  non-advancing branch carries a `Reason` with a proof that its text is non-empty;
* an invariant proof carried by every state the reducer produces.

The state-indexed family is the Calculus-of-Constructions part of the claim: a target state is a
value at a phase named by its type, not an untyped record that a caller hopes is well formed. Rust
cannot express the indexed family; its half is a private one-hot state with private construction and
an emitted corpus that ties the decisions back to this model.

The module deliberately does not restate the progress vocabulary. `Rchain.Progress` supplies the
relation-level shapes (`Silent`, `Stuck`, `Drift`, `Terminal`), and `Rchain.Supervisor` supplies the
bounded fallback policy of Law 131. A Law-132 machine says what states and transitions exist; whether
a particular fallback is taken remains a scheduling question, as in both of those laws.
-/

set_option autoImplicit false

namespace Rchain
namespace Typed

/-- A reason is a string together with the proof that it is not empty. Refusals and waits in the
    models below carry this value, so an empty reason is not constructible. -/
structure Reason where
  text : String
  nonempty : text ≠ ""
deriving Repr

/-- The constructor for a named reason. The proof is an explicit argument so a caller cannot
    fabricate a reason for the empty string. -/
def Reason.named (text : String) (h : text ≠ "") : Reason := ⟨text, h⟩

/-- The result of one reduction step. The only branch without a reason is `advance`, so "nothing
    happened and nobody said why" is not an `Outcome`. -/
inductive Outcome (P : Type) (S : P → Type) where
  /-- The machine moved to a state at a (possibly new) phase. -/
  | advance (p : P) (s : S p)
  /-- A bounded wait: the state is kept and the wait is named. -/
  | deferred (p : P) (s : S p) (reason : Reason)
  /-- A refusal: the state is kept (or replaced) and the refusal is named. -/
  | refused (p : P) (s : S p) (reason : Reason)
  /-- An event that changed nothing and is still observable: duplicate, stale or irrelevant. -/
  | observed (p : P) (s : S p) (reason : Reason)
  /-- A terminal halt with no automatic exit from this step. -/
  | halted (reason : Reason)

namespace Outcome

/-- Whether this outcome is an advance. -/
def advancing {P : Type} {S : P → Type} : Outcome P S → Bool
  | .advance _ _ => true
  | _ => false

/-- The reason carried by a non-advancing outcome, if any. -/
def reason? {P : Type} {S : P → Type} : Outcome P S → Option Reason
  | .advance _ _ => none
  | .deferred _ _ r => some r
  | .refused _ _ r => some r
  | .observed _ _ r => some r
  | .halted r => some r

/-- The state carried by an outcome, if it has one. -/
def state? {P : Type} {S : P → Type} : Outcome P S → Option (Σ p : P, S p)
  | .advance p s => some ⟨p, s⟩
  | .deferred p s _ => some ⟨p, s⟩
  | .refused p s _ => some ⟨p, s⟩
  | .observed p s _ => some ⟨p, s⟩
  | .halted _ => none

/-- A machine outcome is well formed when every state it carries satisfies the invariant. -/
def WellFormed {P : Type} {S : P → Type} (Inv : (p : P) → S p → Prop) : Outcome P S → Prop
  | .advance p s => Inv p s
  | .deferred p s _ => Inv p s
  | .refused p s _ => Inv p s
  | .observed p s _ => Inv p s
  | .halted _ => True

/-- **No silent outcome.** Every outcome is either an advance or carries a reason, and that reason's
    text is non-empty. This is the generic form of Law 132a's no unnamed no-op rule. -/
theorem advances_or_names_a_reason {P : Type} {S : P → Type} (o : Outcome P S) :
    o.advancing = true ∨ ∃ r : Reason, o.reason? = some r ∧ r.text ≠ "" := by
  cases o with
  | advance p s => exact Or.inl rfl
  | deferred p s r => exact Or.inr ⟨r, rfl, r.nonempty⟩
  | refused p s r => exact Or.inr ⟨r, rfl, r.nonempty⟩
  | observed p s r => exact Or.inr ⟨r, rfl, r.nonempty⟩
  | halted r => exact Or.inr ⟨r, rfl, r.nonempty⟩

/-- The contrapositive in the form used by the models: an outcome that did not advance names a
    non-empty reason. -/
theorem non_advancing_has_a_reason {P : Type} {S : P → Type} (o : Outcome P S)
    (h : o.advancing = false) :
    ∃ r : Reason, o.reason? = some r ∧ r.text ≠ "" := by
  cases o with
  | advance p s => simp [advancing] at h
  | deferred p s r => exact ⟨r, rfl, r.nonempty⟩
  | refused p s r => exact ⟨r, rfl, r.nonempty⟩
  | observed p s r => exact ⟨r, rfl, r.nonempty⟩
  | halted r => exact ⟨r, rfl, r.nonempty⟩

end Outcome

/-- A typed state machine. `State` is a family indexed by `Phase`, `Event` by the phase it can be
    applied to, and `reduce` is total on the invariant proof. `sound` makes every successor state
    carry the invariant, so no caller can obtain an unproved state from a transition. -/
structure Machine where
  Phase : Type
  State : Phase → Type
  Inv : (p : Phase) → State p → Prop
  Event : (p : Phase) → Type
  reduce : (p : Phase) → (s : State p) → Inv p s → Event p → Outcome Phase State
  sound : ∀ (p : Phase) (s : State p) (hs : Inv p s) (e : Event p),
    (reduce p s hs e).WellFormed Inv

namespace Machine

/-- A well-formed state is a phase-indexed state together with its invariant proof. -/
structure WfState (M : Machine) where
  phase : M.Phase
  state : M.State phase
  inv : M.Inv phase state

/-- The reducer preserves the invariant on every state it returns. -/
theorem reduce_sound (M : Machine) (s : WfState M) (e : M.Event s.phase) :
    (M.reduce s.phase s.state s.inv e).WellFormed M.Inv :=
  M.sound s.phase s.state s.inv e

/-- An advancing step from a well-formed state lands in a well-formed state at the target phase. -/
theorem advance_preserves_invariant (M : Machine) (p : M.Phase) (s : M.State p)
    (hs : M.Inv p s) (e : M.Event p) (q : M.Phase) (s' : M.State q)
    (h : M.reduce p s hs e = .advance q s') : M.Inv q s' := by
  have hwf : (Outcome.advance q s').WellFormed M.Inv := by
    rw [← h]
    exact M.sound p s hs e
  simpa [Outcome.WellFormed] using hwf

/-- A reducer outcome is either an advance or names why it did not advance. -/
theorem outcome_observable (M : Machine) (s : WfState M) (e : M.Event s.phase) :
    (M.reduce s.phase s.state s.inv e).advancing = true ∨
      ∃ r : Reason, (M.reduce s.phase s.state s.inv e).reason? = some r ∧ r.text ≠ "" :=
  Outcome.advances_or_names_a_reason _

/-- Health is a function of the state the machine owns: two readings of the same well-formed state
    agree by definition. A second mutable flag is what Law 51's `Split` names, and a `Machine` has
    nowhere to put one. -/
def health {P : Type} {S : P → Type} (derive : (p : P) → S p → List String)
    (p : P) (s : S p) : List String :=
  derive p s

theorem health_is_a_projection {P : Type} {S : P → Type}
    (derive : (p : P) → S p → List String) (p : P) (s : S p) :
    health derive p s = derive p s := rfl

end Machine

/-! ## The three defect shapes, as falsifier machines

The mutant machines below are the shapes the kernel is designed to exclude. They are not
`Machine` instances — a machine whose `reduce` can leave its invariant cannot satisfy `sound`.
They state, at the type level, what the unchecked implementations accept. -/

namespace Falsifier

/-- Three advertised phases: `0` starting, `1` syncing, `2` running. The pre-Law-132 setter accepts
    any phase from any phase. -/
abbrev Phase := Nat

/-- The invariant the unchecked setter breaks: only phases 0, 1 and 2 are legal. -/
def Inv (p : Phase) : Unit → Prop := fun _ => p ≤ 2

/-- An unchecked phase setter: set the phase to any number. -/
def setPhase (_current : Phase) (next : Phase) : Phase := next

/-- The bad state is reachable in one setter call. -/
theorem unchecked_setter_reaches_illegal_phase :
    ∃ p : Phase, ¬ Inv p () :=
  ⟨5, by simp [Inv]⟩

/-- A raw wire value before a validated constructor: both header and payload are optional. -/
structure RawWire where
  header : Option String
  payload : Option String

/-- The admitted envelope has both fields present. -/
structure Admitted where
  header : String
  payload : String

/-- Admission rejects a missing field; it does not manufacture an admitted value. -/
def admitWire (raw : RawWire) : Option Admitted :=
  match raw.header, raw.payload with
  | some h, some p => some ⟨h, p⟩
  | _, _ => none

/-- A headerless raw value is refused, and there is no `Admitted` for it. -/
theorem a_headerless_wire_is_not_admitted :
    admitWire { header := none, payload := some "x" } = none := rfl

/-- A side flag whose value can disagree with the state it is supposed to describe. -/
structure SideFlagState where
  refused : Bool
  flag : Bool

/-- The mutant observation: the flag can be cleared while the refusal remains. -/
theorem a_side_flag_can_disagree_with_state :
    ∃ s : SideFlagState, s.refused = true ∧ s.flag = false :=
  ⟨⟨true, false⟩, rfl, rfl⟩

end Falsifier

end Typed
end Rchain
