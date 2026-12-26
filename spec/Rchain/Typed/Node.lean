import Rchain.Typed.State

/-!
# Law 132a/c — the shard's lifecycle as typed state

The node's shard phase is the first slice of Law 132. The existing code gives one phase cell to
every shard and publishes readiness and admission from it, but `NodePhase` itself is a constructible
enum and its cell accepts any phase from any writer. This model makes the phase family indexed and
carries the catch-up witness in the state type:

* `catchingUp` exists only at coordinates that are outside the liveness window, so a
  `CatchingUp { own = 10, peerTip = 10 }` cannot be constructed;
* `blocked` carries a `Reason` with a non-empty proof;
* `health` is a function of the phase state, so a side flag has no place to disagree.

The transition relation is the same one `casper/src/engine/catchup.rs::supervise_phase` implements:
current view stays running, a confirmed stale view enters catching up, and a catching-up view either
returns to running or replaces its coordinates. An observation that changes nothing still returns a
named `observed` outcome, so there is no silent no-op.
-/

set_option autoImplicit false

namespace Rchain
namespace Typed
namespace Node

open Rchain.Typed

/-- The liveness window (`LIVENESS_WINDOW` in `block-storage/src/dag/liveness.rs`). -/
def livenessWindow : Nat := 5

/-- The two consecutive stale observations required before entering catch-up
    (`CATCH_UP_ENTER_TICKS` in `casper/src/engine/catchup.rs`). -/
def catchUpEnterTicks : Nat := 2

/-- Within the window when the peer tip is at most `own + 5`; this matches
    `within_window_i64` for non-negative heights. -/
abbrev withinWindow (own peerTip : Nat) : Prop := peerTip ≤ own + livenessWindow

/-- The shard's phase labels. The phase does not carry the coordinates directly: its `State` family
    does, which is what makes an invalid catch-up state unrepresentable. -/
inductive Phase where
  | starting
  | syncing
  | catchingUp
  | running
  | blocked
deriving DecidableEq, Repr

/-- A catch-up state carries its coordinates and the proof that they are outside the window. -/
structure CatchUpState where
  supported : Nat
  own : Nat
  peerTip : Nat
  outOfWindow : ¬ withinWindow own peerTip

/-- A blocked state always names why. -/
structure BlockedState where
  reason : Reason

/-- The state family indexed by phase. -/
abbrev State : Phase → Type
  | .starting => Unit
  | .syncing => Unit
  | .catchingUp => CatchUpState
  | .running => Unit
  | .blocked => BlockedState

/-- The events each phase accepts. The table mirrors the production
    `rchain_shared::typed::node::transition` for the events the reducer accepts; a raw event that
    names a phase it is not legal in is a rejection at the boundary rather than a state here.
    `restart` is the one event accepted from every phase (including `blocked`); every other event
    is phase-indexed. -/
inductive Event : Phase → Type where
  | restart : (p : Phase) → Event p
  | beginSync : Event .starting
  | blockStarting (reason : Reason) : Event .starting
  | launchRunningStarting : Event .starting
  | launchCatchingUpStarting (supported own peerTip : Nat)
      (outOfWindow : ¬ withinWindow own peerTip) : Event .starting
  | syncComplete (supported own peerTip : Nat) : Event .syncing
  | blockSyncing (reason : Reason) : Event .syncing
  | launchRunningSyncing : Event .syncing
  | launchCatchingUpSyncing (supported own peerTip : Nat)
      (outOfWindow : ¬ withinWindow own peerTip) : Event .syncing
  | observe (supported own peerTip staleTicks : Nat) : Event .running
  | blockRunning (reason : Reason) : Event .running
  | launchRunningRunning : Event .running
  | launchCatchingUpRunning (supported own peerTip : Nat)
      (outOfWindow : ¬ withinWindow own peerTip) : Event .running
  | observeCatchingUp (supported own peerTip : Nat) : Event .catchingUp
  | blockCatchingUp (reason : Reason) : Event .catchingUp
  | launchRunningCatchingUp : Event .catchingUp
  | launchCatchingUpCatchingUp (supported own peerTip : Nat)
      (outOfWindow : ¬ withinWindow own peerTip) : Event .catchingUp

/-- The health projection. A running shard names nothing; a blocked shard publishes its reason; a
    catching-up shard publishes the coordinates it is behind by. -/
def health : (p : Phase) → State p → List String
  | .starting, () => ["starting"]
  | .syncing, () => ["syncing"]
  | .catchingUp, s => ["catching-up", toString s.own, toString s.peerTip]
  | .running, () => []
  | .blocked, s => [s.reason.text]

/-- The named outcomes of an observation that did not advance. -/
def currentReason : Reason := ⟨"peer-current", by decide⟩
def staleHysteresisReason : Reason := ⟨"stale-hysteresis", by decide⟩

/-- The transition function. `reduce` is total on every phase state and returns an indexed outcome. -/
def reduce : (p : Phase) → (s : State p) → True → Event p → Outcome Phase State
  | _, _, _, .restart _ => .advance .starting ()
  | .starting, (), _, .beginSync => .advance .syncing ()
  | .starting, (), _, .blockStarting r => .advance .blocked ⟨r⟩
  | .starting, (), _, .launchRunningStarting => .advance .running ()
  | .starting, (), _, .launchCatchingUpStarting supported own peerTip h =>
      .advance .catchingUp ⟨supported, own, peerTip, h⟩
  | .syncing, (), _, .syncComplete supported own peerTip =>
      if h : withinWindow own peerTip then
        .advance .running ()
      else
        .advance .catchingUp ⟨supported, own, peerTip, h⟩
  | .syncing, (), _, .blockSyncing r => .advance .blocked ⟨r⟩
  | .syncing, (), _, .launchRunningSyncing => .advance .running ()
  | .syncing, (), _, .launchCatchingUpSyncing supported own peerTip h =>
      .advance .catchingUp ⟨supported, own, peerTip, h⟩
  | .running, (), _, .observe supported own peerTip staleTicks =>
      if h : withinWindow own peerTip then
        .observed .running () currentReason
      else if catchUpEnterTicks ≤ staleTicks then
        .advance .catchingUp ⟨supported, own, peerTip, h⟩
      else
        .observed .running () staleHysteresisReason
  | .running, (), _, .blockRunning r => .advance .blocked ⟨r⟩
  | .running, (), _, .launchRunningRunning => .advance .running ()
  | .running, (), _, .launchCatchingUpRunning supported own peerTip h =>
      .advance .catchingUp ⟨supported, own, peerTip, h⟩
  | .catchingUp, _, _, .observeCatchingUp supported own peerTip =>
      if h : withinWindow own peerTip then
        .advance .running ()
      else
        .advance .catchingUp ⟨supported, own, peerTip, h⟩
  | .catchingUp, _, _, .blockCatchingUp r => .advance .blocked ⟨r⟩
  | .catchingUp, _, _, .launchRunningCatchingUp => .advance .running ()
  | .catchingUp, _, _, .launchCatchingUpCatchingUp supported own peerTip h =>
      .advance .catchingUp ⟨supported, own, peerTip, h⟩

/-- The shard machine satisfies the Law-132 kernel: its state family is indexed by phase and every
    state an outcome carries is trivially well formed because the payload invariants live in the
    state types themselves. -/
def machine : Machine where
  Phase := Phase
  State := State
  Inv := fun _ _ => True
  Event := Event
  reduce := reduce
  sound := by
    intro p s hs e
    cases reduce p s hs e <;> trivial

/-- The proven invariant of a catch-up state: it really is outside the window. -/
theorem catching_up_is_out_of_window (s : CatchUpState) :
    ¬ withinWindow s.own s.peerTip :=
  s.outOfWindow

/-- The checked constructor for a catch-up state. It returns `none` when the coordinates are
    within the window, so the invalid value is not constructible. -/
def mkCatchUp (supported own peerTip : Nat) : Option CatchUpState :=
  if h : withinWindow own peerTip then none else some ⟨supported, own, peerTip, h⟩

theorem within_window_cannot_be_catching_up (supported own peerTip : Nat)
    (h : withinWindow own peerTip) :
    mkCatchUp supported own peerTip = none := by
  simp [mkCatchUp, h]

theorem outside_window_can_be_catching_up (supported own peerTip : Nat)
    (h : ¬ withinWindow own peerTip) :
    ∃ s : CatchUpState, s.own = own ∧ s.peerTip = peerTip :=
  ⟨⟨supported, own, peerTip, h⟩, rfl, rfl⟩

/-- Health is read from the state, and a blocked state's health is exactly its non-empty reason. -/
theorem blocked_health_names_its_reason (s : BlockedState) :
    health .blocked s = [s.reason.text] := rfl

theorem blocked_reason_is_nonempty (s : BlockedState) : s.reason.text ≠ "" :=
  s.reason.nonempty

/-- An observation that leaves a running shard running still returns a named outcome. -/
theorem a_current_observation_is_named (supported own : Nat) :
    (reduce .running () trivial (.observe supported own own 0)).advancing = false := by
  simp [reduce, withinWindow, livenessWindow, Outcome.advancing]

/-- A stale observation below the confirmation bound is a named wait, not a silent no-op. -/
theorem a_hysteresis_observation_is_named (supported own _peerTip : Nat) :
    (reduce .running () trivial (.observe supported own (own + livenessWindow + 1) 0)).advancing = false := by
  simp [reduce, withinWindow, livenessWindow, catchUpEnterTicks, Outcome.advancing]

end Node
end Typed
end Rchain
