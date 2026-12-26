import Rchain.Progress
import Rchain.Typed.State
import Rchain.DeploySettlement

/-!
# Law 133 — a finalising merge resolves conflicts and every valid view has a next block

The issue #803 halt came from the finalised floor guarding the **layer the merge was finalising**:
two concurrent deploys that consumed the same linear datum could both be in a new fringe, so one
merge would have to reject one of them, and the floor refused because the rejected deploy's host
block was in that very layer. Every validator then refused every later proposal over the same
stored blocks.

The decision recorded in `docs/src/contributor/decision-record-803.md` is that a finalising merge
keeps the deterministic winner of a conflict in the layer it is finalising and records the loser in
its rejection ledger. A deploy is final only when the finalising merge keeps it; a block being
finalised is not by itself a promise that every deploy chain in it is final.

This module models the local half of Jim's wider requirement:

* deterministic, total conflict resolution over the layer, with every loser in the ledger carrying
  a non-empty reason (`no_silent_drop`);
* every valid view has a next block (`next_block_exists`) and is enabled in the consensus step
  system (`a_valid_view_is_not_stuck`);
* only machine-local faults may fail a merge over valid stored blocks
  (`only_local_faults_fail`); conflict resolution is an outcome, not an error;
* the old same-layer floor is a mutant that is stuck on the issue's race fixture.

This is local enabledness/totality, not a fairness claim: as `Rchain.Progress` says, a transition
relation fixes no schedule, so `Fair`/delivery remain named hypotheses, not conclusions of this
module. The settlement linkage reuses Law 126's `finalizedRejected` stage.
-/

set_option autoImplicit false

namespace Rchain
namespace MergeProgress

open Rchain.Typed

/-- A chain in one finalising layer. `channel` is the conflict key (for the issue fixture, the one
    linear datum both `for (@x <- @"race")` deploys consume). -/
structure Chain where
  id : Nat
  channel : Nat
  deploy : Nat
  deriving DecidableEq, Repr

/-- Two distinct chains conflict when they are in the same channel/layer. -/
def conflicts (a b : Chain) : Bool :=
  decide (a.id ≠ b.id) && decide (a.channel = b.channel)

/-- The deterministic order: the greater chain id wins. -/
def beats (a b : Chain) : Bool := decide (a.id > b.id)

/-- A chain is a winner of the layer when no conflicting chain beats it. -/
def winnerB (c : Chain) (cs : List Chain) : Bool :=
  cs.all (fun d => !(conflicts c d && beats d c))

/-- A rejection ledger entry: the chain and a non-empty reason. -/
structure Rejection where
  chain : Chain
  reason : Reason
  deriving Repr

/-- A resolution keeps its winners and records every loser. -/
structure Resolution where
  kept : List Chain
  rejected : List Rejection

/-- The reason attached to each conflict loser. -/
def conflictReason : Reason :=
  ⟨"conflicts-with-a-higher-ranked-chain", by decide⟩

/-- The deterministic resolution: keep every winner, record every non-winner with a reason. -/
def resolve (cs : List Chain) : Resolution :=
  { kept := cs.filter (fun c => winnerB c cs),
    rejected := (cs.filter (fun c => !winnerB c cs)).map
      (fun c => { chain := c, reason := conflictReason }) }

/-- Every chain in the layer is either kept or named in the rejection ledger. -/
theorem kept_or_rejected (cs : List Chain) (c : Chain) (hc : c ∈ cs) :
    c ∈ (resolve cs).kept ∨ ∃ r ∈ (resolve cs).rejected, r.chain = c := by
  unfold resolve
  by_cases h : winnerB c cs = true
  · left
    exact List.mem_filter.mpr ⟨hc, h⟩
  · right
    have hf : winnerB c cs = false := by
      cases hb : winnerB c cs <;> simp_all
    refine ⟨{ chain := c, reason := conflictReason }, ?_, rfl⟩
    exact List.mem_map.mpr ⟨c, List.mem_filter.mpr ⟨hc, by simp [hf]⟩, rfl⟩

/-- Kept and rejected chains are disjoint. -/
theorem kept_rejected_disjoint (cs : List Chain) (c : Chain) :
    ¬ (c ∈ (resolve cs).kept ∧
      ∃ r ∈ (resolve cs).rejected, r.chain = c) := by
  rintro ⟨hk, ⟨r, hr, rfl⟩⟩
  unfold resolve at hk hr
  have hkf : winnerB r.chain cs = true := (List.mem_filter.mp hk).2
  have hr' : r.chain ∈ cs.filter (fun c => !winnerB c cs) := (List.mem_map.mp hr).choose_spec.2 ▸ (List.mem_map.mp hr).choose_spec.1
  have hrf : (!winnerB r.chain cs) = true := (List.mem_filter.mp hr').2
  simp [hkf] at hrf

/-- Every rejection carries a non-empty reason: no silent drop. -/
theorem no_silent_drop (cs : List Chain) (r : Rejection)
    (hr : r ∈ (resolve cs).rejected) : r.reason.text ≠ "" := by
  unfold resolve at hr
  obtain ⟨c, _, hc⟩ := List.mem_map.mp hr
  rw [← hc]
  exact conflictReason.nonempty

/-- The issue's race fixture: two chains consume the same datum on the same channel. -/
def raceA : Chain := ⟨1, 7, 100⟩
def raceB : Chain := ⟨2, 7, 200⟩
def raceView : List Chain := [raceA, raceB]

theorem race_view_has_distinct_ids : (raceView.map (·.id)).Nodup := by decide

/-- The race resolves to the higher-ranked chain; both are in the same finalising layer. -/
theorem a_conflicting_pair_in_the_finalising_layer_resolves :
    (resolve raceView).kept = [raceB] ∧
    (resolve raceView).rejected.map (·.chain) = [raceA] := by
  decide

/-- The winner's deploy is final and the loser's is not final. -/
theorem a_kept_deploy_is_final_and_a_rejected_deploy_is_not :
    (200 : Nat) ∈ (resolve raceView).kept.map (·.deploy) ∧
    (100 : Nat) ∉ (resolve raceView).kept.map (·.deploy) ∧
    (100 : Nat) ∈ (resolve raceView).rejected.map (·.chain.deploy) ∧
    (200 : Nat) ∉ (resolve raceView).rejected.map (·.chain.deploy) := by
  decide

/-- The old same-layer floor refuses the race resolution; this is the wedge mutant. -/
def oldFloorAllows (r : Resolution) : Bool := r.rejected.isEmpty

theorem old_floor_refuses_the_race : oldFloorAllows (resolve raceView) = false := by
  decide

/-- The old floor merge returns no outcome on the race. -/
def oldFloorMerge (cs : List Chain) : Option Resolution :=
  let r := resolve cs
  if oldFloorAllows r then some r else none

theorem old_floor_merge_is_stuck_on_the_race : oldFloorMerge raceView = none := by
  simp [oldFloorMerge, old_floor_refuses_the_race]

/-- A local-fault classification: only machine-local conditions may fail a merge over stored valid
    blocks. -/
inductive LocalFaultKind where
  | storeUnavailable
  | missingLocalState
  | searchBudgetExceeded
  | arithmeticInvariant
  deriving DecidableEq, Repr

structure LocalFault where
  kind : LocalFaultKind
  reason : Reason
  deriving Repr

/-- The merge result either resolves the layer or carries a local fault. There is no
    consensus-refusal constructor. -/
inductive MergeResult where
  | resolved (r : Resolution)
  | localFault (f : LocalFault)

def merge (cs : List Chain) : MergeResult := .resolved (resolve cs)

/-- Every valid stored layer has a merge outcome. -/
theorem valid_view_resolves (cs : List Chain) : ∃ r, merge cs = .resolved r :=
  ⟨resolve cs, rfl⟩

/-- Only a local fault can be a merge failure. -/
theorem only_local_faults_fail (cs : List Chain) :
    ¬ ∃ f : LocalFault, merge cs = .localFault f := by
  rintro ⟨f, h⟩
  simp [merge] at h

/-- A view: a finite list of chains. `Valid` is the distinct-id property the block store
    guarantees for a layer. -/
structure View where
  chains : List Chain

/-- A view is valid when its chains have distinct ids. -/
def View.Valid (v : View) : Prop := (v.chains.map (·.id)).Nodup

def validRaceView : View := ⟨raceView⟩

theorem validRaceView_valid : validRaceView.Valid := race_view_has_distinct_ids

/-- The next block's view is the resolved winner set. -/
def nextView (v : View) : View :=
  { chains := (resolve v.chains).kept }

/-- The next-block step relation: a view extends to its resolved winner set. -/
def View.Next (v w : View) : Prop := w = nextView v

/-- The consensus progress system over valid views. -/
def consensusSystem : Rchain.System where
  State := View
  Step := View.Next
  enabled := fun _ => true
  enabled_iff := by
    intro v
    constructor
    · intro _; exact ⟨nextView v, rfl⟩
    · intro _; rfl

/-- Every valid view has an enabled next block. -/
theorem valid_view_is_enabled (v : View) : consensusSystem.Enabled v := by
  simp [Rchain.System.Enabled, consensusSystem]

/-- No valid view is stuck: a next block exists from every valid view. -/
theorem a_valid_view_is_not_stuck (v : View) : ¬ consensusSystem.Stuck v := by
  intro h
  exact h ⟨nextView v, rfl⟩

/-- The next-block existence theorem, stated directly. -/
theorem next_block_exists (v : View) : ∃ w : View, consensusSystem.Step v w :=
  ⟨nextView v, rfl⟩

/-- The 133a mutation: the old same-layer floor refuses the race resolution. -/
def law133a_mutant : Prop := oldFloorMerge raceView = none

/-- Law 133a's proposition: total conflict resolution with a reason-carrying rejection ledger,
    and the race resolving instead of the old same-layer floor refusing it. -/
def law133a_statement : Prop :=
  (∀ (cs : List Chain) (c : Chain), c ∈ cs →
      c ∈ (resolve cs).kept ∨ ∃ r ∈ (resolve cs).rejected, r.chain = c) ∧
  (∀ (cs : List Chain) (r : Rejection), r ∈ (resolve cs).rejected → r.reason.text ≠ "") ∧
  ((resolve raceView).kept = [raceB] ∧
    (resolve raceView).rejected.map (·.chain) = [raceA]) ∧
  law133a_mutant

theorem law133a_falsifier : law133a_mutant := old_floor_merge_is_stuck_on_the_race

theorem law133a : law133a_statement := by
  refine ⟨?_, ?_, a_conflicting_pair_in_the_finalising_layer_resolves, law133a_falsifier⟩
  · intro cs c hc
    exact kept_or_rejected cs c hc
  · intro cs r hr
    exact no_silent_drop cs r hr

/-- The 133b mutation: a valid view is stuck (has no next block). -/
def law133b_mutant : Prop := ∃ v : View, consensusSystem.Stuck v

theorem law133b_falsifier : ¬ law133b_mutant := by
  rintro ⟨v, hv⟩
  exact a_valid_view_is_not_stuck v hv

/-- Law 133b's proposition: every valid stored view has an enabled next block, no valid view is
    stuck, only local faults can fail a merge, and the stuck-view mutation is refuted. -/
def law133b_statement : Prop :=
  (∀ v : View, ∃ w : View, consensusSystem.Step v w) ∧
  (∀ v : View, ¬ consensusSystem.Stuck v) ∧
  (∀ cs : List Chain, ¬ ∃ f : LocalFault, merge cs = .localFault f) ∧
  ¬ law133b_mutant

theorem law133b : law133b_statement := by
  refine ⟨?_, ?_, ?_, law133b_falsifier⟩
  · intro v
    exact next_block_exists v
  · intro v
    exact a_valid_view_is_not_stuck v
  · intro cs
    exact only_local_faults_fail cs

/-- A finalized rejected deploy is never confirmed settlement (Law 126). -/
theorem a_rejected_deploy_is_not_settlement :
    Rchain.DeploySettlement.confirmed .success (some true) .finalized = false ∧
    Rchain.DeploySettlement.stage .success true (some true) .finalized =
      .finalizedRejected :=
  Rchain.DeploySettlement.a_rejected_deploy_is_not_settled

end MergeProgress
end Rchain
