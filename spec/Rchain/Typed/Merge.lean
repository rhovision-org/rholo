import Rchain.Typed.State
import Rchain.Casper.MergeProgress

/-!
# Law 133's typed state — a merge decision has no consensus-refusal phase

`Rchain.Casper.MergeProgress` states the progress theorem. This module is the Law-132-style typed
shape the production boundary follows: a merge is `open`, `resolved` (with a kept set and a
proof-carrying rejection ledger from `MergeProgress`) or `published` (the next block's kept set).
The only event from `open` that does not advance to `resolved` is a `localFault` carrying a
non-empty reason. Conflict rejection is never a refusal event or a failure state: it lives inside
`Resolution.rejected`. `publish` is only accepted at `resolved`, so publishing an unresolved merge
is unrepresentable.
-/

set_option autoImplicit false

namespace Rchain
namespace Typed
namespace Merge

open Rchain.Typed
open Rchain.MergeProgress

inductive Phase where
  | open
  | resolved
  | published
  deriving DecidableEq, Repr

/-- The state family indexed by phase: the open layer's chains, the resolution, or the published
    kept set. -/
abbrev State : Phase → Type
  | .open => List Chain
  | .resolved => Resolution
  | .published => List Chain

/-- Events accepted in each phase. There is no consensus-refusal event; `localFault` starts at
    `open` and halts with its reason. `publish` exists only at `resolved`. -/
inductive Event : Phase → Type where
  | resolve : Event .open
  | localFault (reason : Reason) : Event .open
  | publish : Event .resolved

/-- The reducer. Every valid view either advances to its resolution, or halts only on a local
    fault with a non-empty reason. -/
def reduce : (p : Phase) → (s : State p) → True → Event p → Outcome Phase State
  | .open, chains, _, .resolve => .advance .resolved (resolve chains)
  | .open, _, _, .localFault reason => .halted reason
  | .resolved, r, _, .publish => .advance .published r.kept
  | .published, _, _, e => nomatch e

def machine : Machine where
  Phase := Phase
  State := State
  Inv := fun _ _ => True
  Event := Event
  reduce := reduce
  sound := by
    intro p s hs e
    cases reduce p s hs e <;> trivial

/-- The issue's conflict race resolves — it does not halt or refuse. -/
theorem the_race_resolves :
    (reduce .open raceView trivial .resolve).advancing = true := rfl

/-- A local fault is the only halting transition. -/
theorem a_local_fault_halts_with_its_reason (r : Reason) :
    reduce .open raceView trivial (.localFault r) = .halted r := rfl

/-- A resolved merge carries the rejected loser with its reason; no silent drop. -/
theorem a_resolved_race_keeps_the_winner_and_names_the_loser :
    (resolve raceView).kept = [raceB] ∧
    (resolve raceView).rejected.map (·.chain) = [raceA] :=
  a_conflicting_pair_in_the_finalising_layer_resolves

/-- Publishing a resolution carries its kept set to the next block. -/
theorem publish_carries_the_kept_set (r : Resolution) :
    reduce .resolved r trivial .publish = .advance .published r.kept := rfl

/-- The pre-fix shape: a merge that treats the finalising layer's conflict as a failure would need
    a consensus-refusal state. Here it is a different function, not a constructor of `Outcome`. -/
def oldFloorWouldRefuse : Bool := oldFloorAllows (resolve raceView)

theorem old_floor_refusal_is_not_a_halting_local_fault :
    oldFloorWouldRefuse = false := old_floor_refuses_the_race

end Merge
end Typed
end Rchain
