import Rchain.Typed.State
import Rchain.Typed.Node
import Rchain.Typed.Messaging
import Rchain.Typed.Consensus

/-!
# Law 132 — register statements

Contains the three propositions the register rows cite, together with the falsifier proofs for the
pre-fix shapes. The proofs are assembled from the slice modules; nothing new is assumed here.
-/

set_option autoImplicit false

namespace Rchain
namespace Typed
namespace Law

open Rchain.Typed

/-- **Law 132a** — typed transitions. Every outcome either advances or names a non-empty reason;
    an advancing machine step preserves the invariant; the node's catch-up state requires its
    out-of-window witness; and a waiting ingress state requires a missing parent. -/
def law132a_statement : Prop :=
  (∀ {P : Type} {S : P → Type} (o : Outcome P S),
      o.advancing = true ∨ ∃ r : Reason, o.reason? = some r ∧ r.text ≠ "") ∧
  (∀ (M : Machine) (p : M.Phase) (s : M.State p) (hs : M.Inv p s) (e : M.Event p)
      (q : M.Phase) (s' : M.State q),
      M.reduce p s hs e = .advance q s' → M.Inv q s') ∧
  (∀ (supported own peerTip : Nat),
      Node.withinWindow own peerTip → Node.mkCatchUp supported own peerTip = none) ∧
  (∀ (parents : Consensus.Parents), Consensus.mkWaiting parents [] = none)

theorem law132a : law132a_statement := by
  refine ⟨?_, ?_, ?_, ?_⟩
  · intro P S o
    exact Outcome.advances_or_names_a_reason o
  · intro M p s hs e q s' h
    exact Machine.advance_preserves_invariant M p s hs e q s' h
  · intro supported own peerTip h
    exact Node.within_window_cannot_be_catching_up supported own peerTip h
  · intro parents
    exact Consensus.an_empty_missing_set_is_not_waiting parents

/-- The mutant for 132a: the unchecked phase setter reaches an illegal phase, and the pre-fix
    parallel maps allow an entry that is stored nowhere but is pending validation. -/
def law132a_mutant : Prop :=
  (∃ p : Falsifier.Phase, ¬ Falsifier.Inv p ()) ∧
  (∃ s : Consensus.ParallelMaps, s.inBlocks = false ∧ s.status = "PendingValidation")

theorem law132a_falsifier : law132a_mutant :=
  ⟨Falsifier.unchecked_setter_reaches_illegal_phase,
    Consensus.the_parallel_maps_can_disagree⟩

/-- **Law 132b** — refined ingress. Every rejected wire value names a non-empty reason; an
    over-length receiving state is not constructible; and only a complete stream has a result. -/
def law132b_statement : Prop :=
  (∀ (raw : Messaging.RawWire) (r : Reason),
      Messaging.admitEnvelope raw = .rejected r → r.text ≠ "") ∧
  (∀ (h : Messaging.StreamHeader) (n : Nat),
      h.compressed = false → h.contentLength < n → Messaging.mkReceiving h n = none) ∧
  (∀ (s : Messaging.CompleteState),
      Messaging.completedHeader .complete s = some s.header) ∧
  (Messaging.completedHeader .awaitingHeader () = none)

theorem law132b : law132b_statement := by
  refine ⟨?_, ?_, ?_, ?_⟩
  · intro raw r h
    exact Messaging.a_rejected_envelope_names_its_reason raw r h
  · intro h n notCompressed over
    exact Messaging.bytes_beyond_the_length_cannot_be_receiving h n notCompressed over
  · intro s
    exact Messaging.only_a_complete_stream_has_a_result s
  · exact Messaging.an_awaiting_stream_has_no_result

/-- The mutant for 132b: the pre-fix boundary accepts a raw headerless wire. -/
def legacyAccept (_raw : Messaging.RawWire) : Prop := True

def law132b_mutant : Prop :=
  ∃ raw : Messaging.RawWire,
    raw.header = none ∧ raw.payload = some "x" ∧ legacyAccept raw

theorem law132b_falsifier : law132b_mutant :=
  ⟨⟨none, some "x"⟩, rfl, rfl, trivial⟩

/-- **Law 132c** — health is a projection of state: the projection is definitional, a blocked
    state's health is its non-empty reason, and the state family has no side flag to disagree. -/
def law132c_statement : Prop :=
  (∀ {P : Type} {S : P → Type} (derive : (p : P) → S p → List String) (p : P) (s : S p),
      Machine.health derive p s = derive p s) ∧
  (∀ s : Node.BlockedState, Node.health .blocked s = [s.reason.text]) ∧
  (∀ s : Node.BlockedState, s.reason.text ≠ "")

theorem law132c : law132c_statement := by
  refine ⟨?_, ?_, ?_⟩
  · intro P S derive p s
    exact Machine.health_is_a_projection derive p s
  · intro s
    exact Node.blocked_health_names_its_reason s
  · intro s
    exact Node.blocked_reason_is_nonempty s

/-- The mutant for 132c: a side flag records refused while its state says otherwise. -/
def law132c_mutant : Prop :=
  ∃ s : Falsifier.SideFlagState, s.refused = true ∧ s.flag = false

theorem law132c_falsifier : law132c_mutant :=
  Falsifier.a_side_flag_can_disagree_with_state

end Law
end Typed
end Rchain
