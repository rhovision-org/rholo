import Rchain.Progress
import Rchain.OwnSeq
import Rchain.RecoveryPreservation
import Rchain.Stop

/-!
# Law 131 — no silent stoppage; safe fallback and reset

**Why this module exists.** Three failures arrived at the same shape in December 2026: a restarted
validator whose own record was ahead of its snapshot waited and then had its record retired without
waking the proposer (#788); the public Testnet stopped proposing at height 17 while deploys sat in
the pool and a restart did not help (#789); and the ERTP branch-accounting drill read a finalized
block that did not yet contain the reconnected branch (#785). In each, a node or harness could sit
with admitted work, make no progress, and name nothing.

**The law.** A non-progressing supervisor step always carries a named reason and a fallback, and no
reachable state with pending work is silent. A refusal or wait is bounded: at its bound a fallback
step is enabled. The default fallback is safe — it resets local unfinalized state to the last
finalized anchor, returns accepted unfinalized deploys to the pool (`RecoveryPreservation.reset`),
never re-signs at or below the own record (`OwnSeq.nextSeq`), and is attempted at most once per
stall episode. A second refusal in the same episode escalates to a loud operator halt that names
its reason and from which no automatic step leaves (`Stop`).

**What is unrepresentable.** There is no `refused` constructor without a name and a fallback: a
`Phase.refused` carries a `Stall`, and every non-progress phase names its reason in `health`. The
three pre-fix shapes are the mutants below: a retired record with no wake-up, a refusal with no
recovery, and a merge refusal whose deterministic error left the supervisor idle.

**What is not claimed.** As in Law 51, a transition relation fixes no schedule: the law states that
a fallback step is *enabled* at the bound and that no silent state is reachable, not that a
particular fair scheduler takes it. `Fair` remains a named hypothesis.
-/

namespace Rchain
namespace Supervisor

/-- A recovery the supervisor can take after a refusal or a wait. -/
inductive Fallback where
  /-- The next attempt is due immediately. -/
  | retryNow
  /-- The durable own record is retired, then the next attempt is due. -/
  | retireRecordAndRepropose
  /-- Local unfinalized state is reset to the last finalized anchor, then the next attempt is due. -/
  | resetToAnchor
  /-- The episode escalates to a loud operator halt that names its reason. -/
  | operatorHalt (reason : String)
  deriving DecidableEq, Repr

/-- A non-progressing state always names its reason and its fallback. There is no idle refusal. -/
structure Stall where
  reason : String
  fallback : Fallback
  deriving DecidableEq, Repr

/-- What the supervisor's progress phase is. Every non-progress phase carries a named `Stall`
    (except `halted`, which names its halt reason), so an unnamed stall is not constructible. -/
inductive Phase where
  | idle
  | created (block : Nat)
  | ready (stall : Stall)
  | refused (stall : Stall)
  | resetting (stall : Stall)
  | halted (reason : String)
  deriving DecidableEq, Repr

/-- A tick is 2 s in the own-record reconciler; the model's bounds are in ticks. -/
def retryBound : Nat := 0

/-- `OWN_RECORD_ATTEMPTS` — 30 ticks of 2 s (60 s). -/
def retireBound : Nat := 30

/-- The supervisor's reset bound. The implementation derives it from measurement; the model only
    needs it finite. -/
def resetBound : Nat := 1

/-- How long a fallback may wait before its step is enabled. -/
def boundFor : Fallback → Nat
  | .retryNow => retryBound
  | .retireRecordAndRepropose => retireBound
  | .resetToAnchor => resetBound
  | .operatorHalt _ => resetBound

/-- The supervisor's state: pending admitted work, the phase, the stall clock, whether the one
    automatic reset of this episode has been spent, the health reasons it publishes, the durable
    own record, the last finalized anchor, and the recovery-preservation deploy state. -/
structure Sup where
  pending : Bool
  phase : Phase
  stall : Nat
  resetUsed : Bool
  health : List String
  record : Option OwnSeq.Record
  anchor : List Nat
  work : RecoveryPreservation.State

/-- The health reasons a phase names. Only `idle` and a produced block name nothing. -/
def namesReason : Phase → List String
  | .idle => []
  | .created _ => []
  | .ready st => [st.reason]
  | .refused st => [st.reason]
  | .resetting st => [st.reason]
  | .halted r => [r]

/-- A produced block is progress. -/
def Progressing (s : Sup) : Prop := ∃ b, s.phase = .created b

/-- **A silent state**: pending work, no block produced, and no reason named. -/
def Silent (s : Sup) : Prop :=
  s.pending = true ∧ ¬ Progressing s ∧ s.health = []

/-- The escalation rule: one automatic reset per episode; the next refusal is the loud halt. -/
def chosenFallback (resetUsed : Bool) (reason : String) (fb : Fallback) : Fallback :=
  if resetUsed then .operatorHalt reason
  else
    match fb with
    | .operatorHalt _ => .operatorHalt reason
    | other => other

/-- The supervisor invariant: health matches the phase, pending work is never left `idle`, and a
    reset fallback is only armed while the episode's reset is still fresh. -/
def Escalated (s : Sup) (st : Stall) : Prop :=
  match st.fallback with
  | .resetToAnchor => s.resetUsed = false
  | .operatorHalt r => r = st.reason
  | _ => True

def WellFormed (s : Sup) : Prop :=
  s.health = namesReason s.phase ∧
  (s.pending = true → s.phase ≠ .idle) ∧
  (∀ st, s.phase = .refused st → Escalated s st)

/-- The supervisor's step relation. A refusal is a named `Stall` with a fallback; a wait ticks
    only below its fallback bound; at the bound the fallback step is the move; a reset is taken
    at most once per episode; a second refusal escalates to `halted`. -/
inductive Step : Sup → Sup → Prop where
  | attemptCreated (s : Sup) (st : Stall) (b : Nat) (hp : s.phase = .ready st) :
      Step s ({ s with pending := false, phase := .created b, stall := 0,
                       resetUsed := false, health := [] })
  | attemptRefused (s : Sup) (st : Stall) (reason : String) (fb : Fallback)
      (hp : s.phase = .ready st) :
      Step s ({ s with
                 phase := .refused ⟨reason, chosenFallback s.resetUsed reason fb⟩,
                 stall := 0,
                 health := [reason] })
  | tick (s : Sup) (st : Stall) (hp : s.phase = .refused st)
      (hbound : s.stall < boundFor st.fallback) :
      Step s ({ s with stall := s.stall + 1 })
  | fallbackRetry (s : Sup) (st : Stall) (hp : s.phase = .refused st)
      (hfb : st.fallback = .retryNow) (hready : boundFor st.fallback ≤ s.stall) :
      Step s ({ s with phase := .ready st, stall := 0, health := [st.reason] })
  | fallbackRetire (s : Sup) (st : Stall) (hp : s.phase = .refused st)
      (hfb : st.fallback = .retireRecordAndRepropose) (hready : boundFor st.fallback ≤ s.stall) :
      Step s ({ s with phase := .ready st, stall := 0, record := none, health := [st.reason] })
  | fallbackReset (s : Sup) (st : Stall) (hp : s.phase = .refused st)
      (hfb : st.fallback = .resetToAnchor) (hready : boundFor st.fallback ≤ s.stall)
      (hfresh : s.resetUsed = false) :
      Step s ({ s with phase := .resetting st, stall := 0, resetUsed := true,
                         work := RecoveryPreservation.reset s.work s.anchor,
                         health := [st.reason] })
  | resumeReady (s : Sup) (st : Stall) (hp : s.phase = .resetting st) :
      Step s ({ s with phase := .ready st, stall := 0, health := [st.reason] })
  | fallbackHalt (s : Sup) (st : Stall) (hp : s.phase = .refused st)
      (hfb : st.fallback = .operatorHalt st.reason) (hready : boundFor st.fallback ≤ s.stall) :
      Step s ({ s with phase := .halted st.reason, stall := 0, health := [st.reason] })

/-- No step leaves the state. -/
def Stuck (s : Sup) : Prop := ¬ ∃ s', Step s s'

/-- The initial state: no work, nothing pending, healthy, no record. -/
def init : Sup :=
  { pending := false
    phase := .idle
    stall := 0
    resetUsed := false
    health := []
    record := none
    anchor := []
    work := { accepted := [], pooled := [], included := [], finalized := [] } }

/-! ## The invariant is preserved -/

theorem wellFormed_init : WellFormed init := by
  simp [WellFormed, init, namesReason]

theorem wellFormed_step {s s' : Sup} (hs : Step s s') (hwf : WellFormed s) : WellFormed s' := by
  cases hs with
  | attemptCreated st b hp =>
      refine ⟨rfl, ?_, ?_⟩
      · intro h; cases h
      · intro st' hst'; cases hst'
  | attemptRefused st reason fb hp =>
      refine ⟨rfl, ?_, ?_⟩
      · intro _ h; cases h
      · intro st' hst'
        simp only at hst'
        injection hst' with hst'
        subst hst'
        cases hru : s.resetUsed <;> cases fb <;>
          simp [Escalated, chosenFallback, hru]
  | tick st hp hbound =>
      exact hwf
  | fallbackRetry st hp hfb hready =>
      refine ⟨by simp [namesReason], ?_, ?_⟩
      · intro _ h; cases h
      · intro st' hst'; cases hst'
  | fallbackRetire st hp hfb hready =>
      refine ⟨by simp [namesReason], ?_, ?_⟩
      · intro _ h; cases h
      · intro st' hst'; cases hst'
  | fallbackReset st hp hfb hready hfresh =>
      refine ⟨by simp [namesReason], ?_, ?_⟩
      · intro _ h; cases h
      · intro st' hst'; cases hst'
  | resumeReady st hp =>
      refine ⟨by simp [namesReason], ?_, ?_⟩
      · intro _ h; cases h
      · intro st' hst'; cases hst'
  | fallbackHalt st hp hfb hready =>
      refine ⟨by simp [namesReason], ?_, ?_⟩
      · intro _ h; cases h
      · intro st' hst'; cases hst'

theorem reachable_wellFormed {s : Sup} (hr : Relation.ReflTransGen Step init s) : WellFormed s := by
  induction hr with
  | refl => exact wellFormed_init
  | tail _ hstep ih => exact wellFormed_step hstep ih

/-! ## 131a — no silent stoppage is reachable; the bound has an enabled fallback -/

theorem wellFormed_not_silent {s : Sup} (hwf : WellFormed s) : ¬ Silent s := by
  rcases hwf with ⟨hhealth, hpending, _⟩
  rintro ⟨hpend, hnotprog, hempty⟩
  have hphase := hhealth
  rw [hempty] at hphase
  cases h : s.phase with
  | idle =>
      exact hpending hpend h
  | created b =>
      exact hnotprog ⟨b, h⟩
  | ready st =>
      rw [h] at hphase
      simp only [namesReason] at hphase
      cases hphase
  | refused st =>
      rw [h] at hphase
      simp only [namesReason] at hphase
      cases hphase
  | resetting st =>
      rw [h] at hphase
      simp only [namesReason] at hphase
      cases hphase
  | halted r =>
      rw [h] at hphase
      simp only [namesReason] at hphase
      cases hphase

/-- **No silent stoppage**: from the initial state no reachable state has pending work, no produced
    block, and an empty health reason set. -/
theorem no_silent_stoppage {s : Sup} (hr : Relation.ReflTransGen Step init s) : ¬ Silent s :=
  wellFormed_not_silent (reachable_wellFormed hr)

/-- **At the bound a fallback step is enabled**: a reachable refused state whose stall has reached
    its fallback bound has a next step. -/
theorem fallback_at_bound_enabled {s : Sup} (hr : Relation.ReflTransGen Step init s)
    {st : Stall} (hp : s.phase = .refused st) (hready : boundFor st.fallback ≤ s.stall) :
    ∃ s', Step s s' := by
  have hwf := reachable_wellFormed hr
  have hesc : Escalated s st := hwf.2.2 st hp
  cases hfb : st.fallback with
  | retryNow =>
      exact ⟨_, Step.fallbackRetry s st hp hfb (by simpa [hfb] using hready)⟩
  | retireRecordAndRepropose =>
      exact ⟨_, Step.fallbackRetire s st hp hfb (by simpa [hfb] using hready)⟩
  | resetToAnchor =>
      have hfresh : s.resetUsed = false := by
        simpa [Escalated, hfb] using hesc
      exact ⟨_, Step.fallbackReset s st hp hfb (by simpa [hfb] using hready) hfresh⟩
  | operatorHalt r =>
      have hr' : r = st.reason := by
        simpa [Escalated, hfb] using hesc
      refine ⟨_, Step.fallbackHalt s st hp ?_ (by simpa [hfb] using hready)⟩
      rw [hfb, hr']

/-- A tick is only enabled below the bound, so no step increases the stall past it. -/
theorem tick_only_below_bound {s s' : Sup} {st : Stall}
    (hs : Step s s') (hp : s.phase = .refused st) (hstall : s'.stall = s.stall + 1) :
    s.stall < boundFor st.fallback := by
  cases hs <;> simp_all

/-- **No drift at the bound**: once the stall reaches the bound, no step is another tick of the
    same refused phase. The next step is a fallback. -/
theorem no_tick_at_bound {s s' : Sup} {st : Stall}
    (hs : Step s s') (hp : s.phase = .refused st)
    (hbound : boundFor st.fallback ≤ s.stall) :
    ¬ (s'.phase = s.phase ∧ s'.stall = s.stall + 1) := by
  rintro ⟨_, hstall⟩
  have := tick_only_below_bound hs hp hstall
  omega

/-! ## 131b — the fallback is safe, bounded to one reset, and then loud -/

/-- **The reset preserves accepted work** (composes Law 128). -/
theorem reset_preserves_accepted_work {s s' : Sup} {st : Stall}
    (hs : Step s s') (hp : s.phase = .refused st)
    (hfb : st.fallback = .resetToAnchor) (hwf : RecoveryPreservation.wellFormed s.work) :
    RecoveryPreservation.preserves s.work s'.work := by
  cases hs with
  | attemptCreated _ _ _ => exact hwf
  | attemptRefused _ _ _ _ => exact hwf
  | tick _ _ _ => exact hwf
  | fallbackRetry _ _ _ _ => exact hwf
  | fallbackRetire _ _ _ _ => exact hwf
  | fallbackReset st' hp' hfb' hready hfresh =>
      have hst : st' = st := by
        have := hp.symm.trans hp'
        injection this with h
        exact h.symm
      subst hst
      simpa using RecoveryPreservation.a_reset_preserves s.work s.anchor hwf
  | resumeReady _ _ => exact hwf
  | fallbackHalt _ _ _ _ => exact hwf

/-- **The fallback never re-signs a sequence at or below the own record** (composes Law 122). -/
theorem fallback_never_re_signs (record : Option OwnSeq.Record) (snapshot : OwnSeq.Snapshot)
    (n : OwnSeq.Seq) (h : OwnSeq.nextSeq record snapshot = .proceed n)
    (r : OwnSeq.Record) (hr : record = some r) : r.signed < n := by
  rw [hr] at h
  cases snapshot with
  | none => simp [OwnSeq.nextSeq] at h
  | some s =>
      by_cases hs : r.signed ≤ s
      · have h' : OwnSeq.Decision.proceed (s + 1) = OwnSeq.Decision.proceed n := by
          simpa [OwnSeq.nextSeq, hs] using h
        injection h' with hn
        rw [← hn]
        exact Nat.lt_succ_of_le hs
      · simp [OwnSeq.nextSeq, hs] at h

/-- **At most one automatic reset per episode**: a reset step requires the episode's reset to be
    fresh, and `resetUsed` stays true until a block is created. -/
theorem reset_used_stays_until_progress {s s' : Sup} (hs : Step s s')
    (hused : s.resetUsed = true) :
    s'.resetUsed = true ∨ ∃ b, s'.phase = .created b := by
  cases hs with
  | attemptCreated => exact Or.inr ⟨_, rfl⟩
  | attemptRefused st reason fb hp => exact Or.inl hused
  | tick st hp hbound => exact Or.inl hused
  | fallbackRetry st hp hfb hready => exact Or.inl hused
  | fallbackRetire st hp hfb hready => exact Or.inl hused
  | fallbackReset st hp hfb hready hfresh => simp_all
  | resumeReady st hp => exact Or.inl hused
  | fallbackHalt st hp hfb hready => exact Or.inl hused

/-- A second refusal after the one automatic reset carries the loud-halt fallback. -/
theorem escalated_refusal_halts {s : Sup} {st : Stall} (hp : s.phase = .ready st)
    (reason : String) (fb : Fallback) (hused : s.resetUsed = true) :
    ∃ s'', Step s s'' ∧ ∀ (st' : Stall), s''.phase = .refused st' →
      st'.fallback = .operatorHalt reason ∧ st'.reason = reason := by
  refine ⟨{ s with phase := .refused ⟨reason, chosenFallback s.resetUsed reason fb⟩, stall := 0,
                   health := [reason] }, Step.attemptRefused s st reason fb hp, ?_⟩
  intro st' hst'
  simp only at hst'
  injection hst' with hst'
  subst hst'
  simp [chosenFallback, hused]

/-- A halted state is loud (it names its reason) and final (no automatic step leaves it). -/
theorem halted_named_and_final {s : Sup} {r : String} (hp : s.phase = .halted r)
    (hwf : WellFormed s) : s.health = [r] ∧ Stuck s := by
  refine ⟨?_, ?_⟩
  · have := hwf.1
    rw [hp] at this
    simpa [namesReason] using this
  · rintro ⟨s', hs⟩
    cases hs with
    | attemptCreated _ _ hp' => rw [hp] at hp'; cases hp'
    | attemptRefused _ _ _ hp' => rw [hp] at hp'; cases hp'
    | tick _ hp' _ => rw [hp] at hp'; cases hp'
    | fallbackRetry _ hp' _ _ => rw [hp] at hp'; cases hp'
    | fallbackRetire _ hp' _ _ => rw [hp] at hp'; cases hp'
    | fallbackReset _ hp' _ _ _ => rw [hp] at hp'; cases hp'
    | resumeReady _ hp' => rw [hp] at hp'; cases hp'
    | fallbackHalt _ hp' _ _ => rw [hp] at hp'; cases hp'

/-! ## The falsifiers: the three pre-fix shapes are silent stoppages -/

/-- A pre-fix shape's step relation: the three observed transitions that leave the node silent. -/
inductive MutantStep : Sup → Sup → Prop where
  /-- #788: the own record is retired, the proposer is not woken, and the phase falls to idle. -/
  | ownRecordRetiredNoWake (s : Sup) (hp : s.pending = true) :
      MutantStep s ({ s with record := none, phase := .idle, health := [] })
  /-- A refusal with no recovery is recorded as a halt that names nothing. -/
  | refusedNoRecovery (s : Sup) (hp : s.pending = true) :
      MutantStep s ({ s with phase := .halted "", health := [] })
  /-- #789: a deterministic merge refusal returns an error, leaves the supervisor idle with
      nothing due, and its log-only refusal is not a health reason. -/
  | silentMergeRefusal (s : Sup) (hp : s.pending = true) :
      MutantStep s ({ s with phase := .idle, health := [], resetUsed := true })

/-- A node with pending work and no phase to take: the silent-stuck witness. -/
def SilentStuck (s : Sup) : Prop := Silent s ∧ Stuck s

theorem idle_state_is_stuck (s : Sup) (h : s.phase = .idle) : Stuck s := by
  rintro ⟨s', hs⟩
  cases hs with
  | attemptCreated _ _ hp' => rw [h] at hp'; cases hp'
  | attemptRefused _ _ _ hp' => rw [h] at hp'; cases hp'
  | tick _ hp' _ => rw [h] at hp'; cases hp'
  | fallbackRetry _ hp' _ _ => rw [h] at hp'; cases hp'
  | fallbackRetire _ hp' _ _ => rw [h] at hp'; cases hp'
  | fallbackReset _ hp' _ _ _ => rw [h] at hp'; cases hp'
  | resumeReady _ hp' => rw [h] at hp'; cases hp'
  | fallbackHalt _ hp' _ _ => rw [h] at hp'; cases hp'

theorem halted_state_is_stuck (s : Sup) (h : s.phase = .halted "") : Stuck s := by
  rintro ⟨s', hs⟩
  cases hs with
  | attemptCreated _ _ hp' => rw [h] at hp'; cases hp'
  | attemptRefused _ _ _ hp' => rw [h] at hp'; cases hp'
  | tick _ hp' _ => rw [h] at hp'; cases hp'
  | fallbackRetry _ hp' _ _ => rw [h] at hp'; cases hp'
  | fallbackRetire _ hp' _ _ => rw [h] at hp'; cases hp'
  | fallbackReset _ hp' _ _ _ => rw [h] at hp'; cases hp'
  | resumeReady _ hp' => rw [h] at hp'; cases hp'
  | fallbackHalt _ hp' _ _ => rw [h] at hp'; cases hp'

/-- The pre-fix start: pending work, a ready proposer, and a named reason. -/
def workStart : Sup :=
  { init with pending := true
              phase := .ready ⟨"pending-work", .retryNow⟩
              health := ["pending-work"] }

theorem ownRecordRetiredNoWake_is_silent_stuck :
    ∃ s, Relation.ReflTransGen MutantStep workStart s ∧ SilentStuck s := by
  let state : Sup := { workStart with record := none, phase := .idle, health := [] }
  have hreach : Relation.ReflTransGen MutantStep workStart state :=
    Relation.ReflTransGen.single (MutantStep.ownRecordRetiredNoWake workStart rfl)
  have hsilent : Silent state := by
    refine ⟨rfl, ?_, rfl⟩
    simp [Progressing, state]
  have hstuck : Stuck state := idle_state_is_stuck state rfl
  exact ⟨state, hreach, hsilent, hstuck⟩

theorem refusedNoRecovery_is_silent_stuck :
    ∃ s, Relation.ReflTransGen MutantStep workStart s ∧ SilentStuck s := by
  let state : Sup := { workStart with phase := .halted "", health := [] }
  have hreach : Relation.ReflTransGen MutantStep workStart state :=
    Relation.ReflTransGen.single (MutantStep.refusedNoRecovery workStart rfl)
  have hsilent : Silent state := by
    refine ⟨rfl, ?_, rfl⟩
    simp [Progressing, state]
  have hstuck : Stuck state := halted_state_is_stuck state rfl
  exact ⟨state, hreach, hsilent, hstuck⟩

theorem silentMergeRefusal_is_silent_stuck :
    ∃ s, Relation.ReflTransGen MutantStep workStart s ∧ SilentStuck s := by
  let state : Sup := { workStart with phase := .idle, health := [], resetUsed := true }
  have hreach : Relation.ReflTransGen MutantStep workStart state :=
    Relation.ReflTransGen.single (MutantStep.silentMergeRefusal workStart rfl)
  have hsilent : Silent state := by
    refine ⟨rfl, ?_, rfl⟩
    simp [Progressing, state]
  have hstuck : Stuck state := idle_state_is_stuck state rfl
  exact ⟨state, hreach, hsilent, hstuck⟩

/-! ## The register's propositions -/

/-- **Law 131a**: no reachable state is silent; at the bound a fallback step is enabled; and the
    three pre-fix shapes are silent stoppages. -/
def law131a_statement : Prop :=
  (∀ s, Relation.ReflTransGen Step init s → ¬ Silent s) ∧
  (∀ s st, Relation.ReflTransGen Step init s → s.phase = .refused st →
      boundFor st.fallback ≤ s.stall → ∃ s', Step s s') ∧
  (∃ s, Relation.ReflTransGen MutantStep workStart s ∧ SilentStuck s)

theorem law131a : law131a_statement := by
  refine ⟨?_, ?_, ownRecordRetiredNoWake_is_silent_stuck⟩
  · intro s hr
    exact no_silent_stoppage hr
  · intro s st hr hp hready
    exact fallback_at_bound_enabled hr hp hready

/-- The mutant for 131a: the pre-fix rules reach a silent stoppage. -/
def law131a_mutant : Prop :=
  ∃ s, Relation.ReflTransGen MutantStep workStart s ∧ SilentStuck s

theorem law131a_falsifier : law131a_mutant :=
  ownRecordRetiredNoWake_is_silent_stuck

/-- **Law 131b**: the reset preserves accepted work, the fallback never re-signs at or below the
    own record, an episode takes at most one automatic reset, and the escalation is a loud,
    final halt. -/
def law131b_statement : Prop :=
  (∀ s s' st, Step s s' → s.phase = .refused st → st.fallback = .resetToAnchor →
      RecoveryPreservation.wellFormed s.work →
      RecoveryPreservation.preserves s.work s'.work) ∧
  (∀ record snapshot n r, OwnSeq.nextSeq record snapshot = .proceed n →
      record = some r → r.signed < n) ∧
  (∀ s s', Step s s' → s.resetUsed = true →
      s'.resetUsed = true ∨ ∃ b, s'.phase = .created b) ∧
  (∀ s r, s.phase = .halted r → WellFormed s → s.health = [r] ∧ Stuck s)

theorem law131b : law131b_statement := by
  refine ⟨?_, ?_, ?_, ?_⟩
  · intro s s' st hs hp hfb hwf
    exact reset_preserves_accepted_work hs hp hfb hwf
  · intro record snapshot n r h hr
    exact fallback_never_re_signs record snapshot n h r hr
  · intro s s' hs hused
    exact reset_used_stays_until_progress hs hused
  · intro s r hp hwf
    exact halted_named_and_final hp hwf

/-- The mutant for 131b: the pre-fix derivation signs a sequence at or below the record, and the
    silent drop loses accepted work. -/
def law131b_mutant : Prop :=
  (∃ (r : OwnSeq.Record) (s : OwnSeq.Seq),
      s < r.signed ∧ OwnSeq.nextSeqUnchecked (some s) = s + 1 ∧ s + 1 ≤ r.signed) ∧
  (∃ (st : RecoveryPreservation.State) (d : Nat),
      d ∈ st.accepted ∧ ¬ RecoveryPreservation.preserves st (RecoveryPreservation.silentDrop st))

theorem law131b_falsifier : law131b_mutant := by
  refine ⟨?_, ?_⟩
  · refine ⟨{ height := 155, signed := 152 }, 151, ?_, ?_, ?_⟩ <;> decide
  · refine ⟨{ accepted := [1], pooled := [], included := [], finalized := [] }, 1, ?_, ?_⟩
    · simp
    · exact RecoveryPreservation.a_silent_drop_does_not_preserve _ 1 (by simp)

end Supervisor
end Rchain
