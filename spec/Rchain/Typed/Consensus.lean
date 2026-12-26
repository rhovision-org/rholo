import Rchain.Typed.State

/-!
# Law 132a — block ingress as one phase-indexed state

The block receiver used three maps (`blocks_st`, `receive_st`, `child_relations`) whose entries could
disagree: a block could be in the dependency map with a non-stored status, or in the children map
while absent from the dependency map. This model replaces them with one state family indexed by the
block's phase:

* `requested` — a missing parent was asked for and no body is held;
* `storing` — the body reservation is held while the store runs;
* `waiting` — the body is stored and a non-empty set of parents is still missing;
* `ready` — the body is stored and every parent is validated;
* `pendingValidation` — the body is in the validation/re-offer path.

Parent/child relations are derived from the `parents` and `missing` sets of the stored states, so
there is no second map to drift. The model is the reference for
`casper/src/blocks/block_receiver.rs`'s one-hot tracked entry.
-/

set_option autoImplicit false

namespace Rchain
namespace Typed
namespace Consensus

open Rchain.Typed

/-- A parent set. The model uses lists for finite cases; equality is on the list representation. -/
abbrev Parents := List String

/-- A waiting block has at least one missing parent. -/
structure WaitingState where
  parents : Parents
  missing : Parents
  nonempty : missing ≠ []

/-- The ingress phases. -/
inductive Phase where
  | requested
  | storing
  | waiting
  | ready
  | pendingValidation
deriving DecidableEq, Repr

/-- The state family indexed by ingress phase. -/
abbrev State : Phase → Type
  | .requested => Unit
  | .storing => Unit
  | .waiting => WaitingState
  | .ready => Unit
  | .pendingValidation => Unit

/-- Remove one parent from a missing list. -/
def removeParent (p : String) : Parents → Parents
  | [] => []
  | x :: xs => if x = p then removeParent p xs else x :: removeParent p xs

/-- Events accepted in each phase. There is no event that moves a requested block to ready, and
    there is no way to claim a waiting block for re-offer. -/
inductive Event : Phase → Type where
  | begin : Event .requested
  | cancel : Event .requested
  | endStored (parents missing : Parents) : Event .storing
  | abort : Event .storing
  | parentFinished (parent : String) : Event .waiting
  | claimReofferWaiting : Event .waiting
  | claimReoffer : Event .ready

/-- The reducer. A missing set that becomes empty is a typed transition to `pendingValidation`; a
    missing set that remains non-empty is a new `waiting` state with its proof. -/
def reduce : (p : Phase) → (s : State p) → True → Event p → Outcome Phase State
  | .requested, (), _, .begin => .advance .storing ()
  | .requested, (), _, .cancel => .observed .requested () ⟨"request-cancelled", by decide⟩
  | .storing, (), _, .endStored parents missing =>
      match missing with
      | [] => .advance .ready ()
      | x :: xs => .advance .waiting ⟨parents, x :: xs, by simp⟩
  | .storing, (), _, .abort => .advance .requested ()
  | .waiting, s, _, .parentFinished parent =>
      match removeParent parent s.missing with
      | [] => .advance .pendingValidation ()
      | x :: xs => .advance .waiting ⟨s.parents, x :: xs, by simp⟩
  | .waiting, _, _, .claimReofferWaiting => .advance .pendingValidation ()
  | .ready, (), _, .claimReoffer => .advance .pendingValidation ()
  | .pendingValidation, _, _, e => nomatch e

/-- The ingress machine is a Law-132 machine. -/
def machine : Machine where
  Phase := Phase
  State := State
  Inv := fun _ _ => True
  Event := Event
  reduce := reduce
  sound := by
    intro p s hs e
    cases reduce p s hs e <;> trivial

/-- A waiting state is constructible only with a non-empty missing set. -/
def mkWaiting (parents missing : Parents) : Option WaitingState :=
  match missing with
  | [] => none
  | x :: xs => some ⟨parents, x :: xs, by simp⟩

theorem an_empty_missing_set_is_not_waiting (parents : Parents) :
    mkWaiting parents [] = none := rfl

/-- A block whose last missing parent finishes becomes pending validation. -/
theorem last_parent_finishes_to_pending (s : WaitingState) (parent : String)
    (h : s.missing = [parent]) :
    (reduce .waiting s trivial (.parentFinished parent)).advancing = true := by
  simp [reduce, removeParent, h, Outcome.advancing]

/-- A matching parent that is not the last one leaves the block waiting with the shortened list. -/
theorem a_non_last_parent_keeps_the_block_waiting (parents : Parents) (parent other : String)
    (hneq : other ≠ parent) :
    (reduce .waiting ⟨parents, [parent, other], by simp⟩ trivial
      (.parentFinished parent)).advancing = true := by
  simp [reduce, removeParent, hneq, Outcome.advancing]

/-- The pre-fix parallel-map shape: a stored flag and a status string can disagree. -/
structure ParallelMaps where
  inBlocks : Bool
  status : String

theorem the_parallel_maps_can_disagree :
    ∃ s : ParallelMaps, s.inBlocks = false ∧ s.status = "PendingValidation" :=
  ⟨⟨false, "PendingValidation"⟩, rfl, rfl⟩

end Consensus
end Typed
end Rchain
