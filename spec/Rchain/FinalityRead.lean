import Mathlib.Data.List.Basic

/-!
# Law 125 — the finalized read is the certified fringe's seen closure

Every finalized answer a surface gives — `/health.finalizedHeight`, `/api/last-finalized-block`,
`/api/is-finalized/{hash}`, and the inclusion check behind `/api/v1/deploy-settlement/{id}` — derives
from one node-local value: `DagRepresentation.finalized_blocks_set`, the union of the `seen` sets of
the latest fringe's members (`block-storage/src/dag/representation.rs:57-83,141-143`). The register
had no model of that read. This module is the model.

Three facts are load-bearing:

* **The read is the seen closure, not the fringe's ids.** A block finalized at an earlier layer is
  still finalized because every later fringe member has seen it; reading only the fringe members
  would drop the history.
* **A fringe member is finalized when its own `seen` contains itself.** The Rust constructs a
  message's `seen` as the union of its justifications' seen sets plus its own hash
  (`casper/src/dag.rs:91-105`), so this hypothesis is the derivation's, not an assumption about an
  arbitrary value.
* **The observation is node-local.** The finality-observation endpoint reports `scope: nodeLocal`
  and `availability: unknown`; a local read is not a quorum claim, and the model keeps that label
  separate from the read.

The mutant is the read that trusts the fringe's ids without their `seen` sets: it reports a block as
finalized only while it is a fringe member, and the witness shows a seen-but-not-member block that
the law finalizes and the mutant does not. That is the shape a surface would produce if it read the
fringe instead of the closure.
-/

namespace Rchain
namespace FinalityRead

/-- A DAG message as the finalized read sees it: the `seen` cache is the set of message ids this
    message's ancestry covers, including itself (`block-storage/src/dag/finalizer.rs:24-46`). -/
structure Msg where
  id : Nat
  height : Nat
  seen : List Nat
  deriving DecidableEq

/-- The union of the fringe members' seen sets. -/
def fringeSeen (fringe : List Msg) : List Nat :=
  (fringe.map (fun m => m.seen)).join

/-- **The local finalized read.** A block is finalized exactly when it is in the seen closure of the
    latest fringe. -/
def isFinalized (fringe : List Msg) (h : Nat) : Prop :=
  h ∈ fringeSeen fringe

/-- The read that trusts only the fringe's own ids — the mutant. -/
def isFinalizedUnchecked (fringe : List Msg) (h : Nat) : Prop :=
  h ∈ fringe.map (fun m => m.id)

/-- The read is an existential over the fringe: a block is finalized when some fringe member has
    seen it. -/
theorem is_finalized_iff_exists_seen (fringe : List Msg) (h : Nat) :
    isFinalized fringe h ↔ ∃ m ∈ fringe, h ∈ m.seen := by
  simp [isFinalized, fringeSeen, List.mem_join, List.mem_map]

/-- A block that a fringe member has seen is finalized. -/
theorem a_seen_member_is_finalized (fringe : List Msg) (m : Msg) (hm : m ∈ fringe)
    (h : Nat) (hh : h ∈ m.seen) : isFinalized fringe h :=
  (is_finalized_iff_exists_seen fringe h).mpr ⟨m, hm, hh⟩

/-- **Every fringe member is finalized.** The Rust constructs `seen` with the message's own hash
    (`casper/src/dag.rs:95`), so this is the read's derivation, not a property of arbitrary data. -/
theorem a_fringe_member_is_finalized (fringe : List Msg)
    (hself : ∀ m ∈ fringe, m.id ∈ m.seen) :
    ∀ m ∈ fringe, isFinalized fringe m.id := by
  intro m hm
  exact a_seen_member_is_finalized fringe m hm m.id (hself m hm)

/-- The observation's availability, kept separate from the local read. -/
inductive Availability where
  | unknown
  | finalized
  | unfinalized
  deriving DecidableEq

/-- A finality observation: the endpoint's `scope` and `availability`. -/
structure Observation where
  scope : String
  availability : Availability

/-- The node-local observation the endpoint serves. -/
def localObservation : Observation :=
  { scope := "nodeLocal", availability := .unknown }

/-- **A node-local observation does not claim finality.** The local read is not a quorum verdict;
    the endpoint says so, and the model makes the label a value that cannot be `finalized`. -/
theorem a_local_observation_does_not_claim_finality :
    localObservation.availability ≠ Availability.finalized := by
  decide

/-- The mutant: the read trusts the fringe's ids and drops the seen closure. The witness is a block
    seen by the tip but not itself a fringe member. -/
def law125_mutant : Prop :=
  ∃ (fringe : List Msg) (h : Nat), isFinalized fringe h ∧ ¬ isFinalizedUnchecked fringe h

/-- The falsifier: a two-layer chain whose tip has seen height 0; the law finalizes 0, the
    ids-only read does not. -/
theorem law125_falsifier : law125_mutant := by
  refine ⟨[{ id := 2, height := 2, seen := [0, 1, 2] }], 0, ?_, ?_⟩
  · simp [isFinalized, fringeSeen]
  · simp [isFinalizedUnchecked]

/-- **Law 125's statement.** The read is the seen closure; each fringe member is finalized under the
    self-seen construction; the observation is node-local and does not claim finality; and the
    ids-only read is refuted by a seen-but-not-member block. -/
def law125_statement : Prop :=
  (∀ (fringe : List Msg) (h : Nat), isFinalized fringe h ↔ ∃ m ∈ fringe, h ∈ m.seen) ∧
  (∀ (fringe : List Msg), (∀ m ∈ fringe, m.id ∈ m.seen) →
      ∀ m ∈ fringe, isFinalized fringe m.id) ∧
  (localObservation.availability ≠ Availability.finalized) ∧
  law125_mutant

theorem law125 : law125_statement := by
  refine ⟨?_, ?_, ?_, ?_⟩
  · intro fringe h
    exact is_finalized_iff_exists_seen fringe h
  · intro fringe hself m hm
    exact a_fringe_member_is_finalized fringe hself m hm
  · exact a_local_observation_does_not_claim_finality
  · exact law125_falsifier


/-! ## The sole-validator frontier (C415)

Since C415 the finalized frontier has one more member when a view's height map holds an unbroken
run up from genesis in which each height holds one block, that block names exactly one
positive-stake validator as its whole post-state active set, and (above genesis) the block is
signed by it. The run counts once it holds three of that validator's own blocks; a shorter one can
still be decided in one layer with a joiner's concurrent blocks. This section models `sole_validator_tip` and the frontier read. The mutants are the
pre-C415 fringe-only read, a read that takes a sole-validator block without requiring the run from
genesis, and a read that takes the newest block of a run too short to count.
-/

/-- A block as the sole-validator walk reads it: its id and height, the sender its header names,
    the positive-stake validators its post-state bonds name (`bonds_map`), and its `seen` cache. A
    view is a height map: `view[k]` lists the blocks the view holds at height `k`. -/
structure Block where
  id : Nat
  height : Nat
  sender : Nat
  active : List Nat
  seen : List Nat
  deriving DecidableEq

/-- The one active validator a block names, if it names exactly one. -/
def soleActive (b : Block) : Option Nat :=
  match b.active with
  | [v] => some v
  | _ => none

/-- The step condition at height `expected` with validator `sole` so far: the height has one block,
    its height is the expected one, it names exactly one active validator `v`, that is the run's
    validator, and above genesis it is signed by `v` (genesis is the ceremony's block, whoever
    signed it). Returns `v` on success. -/
def stepValidator (expected : Nat) (sole : Option Nat) (atHeight : List Block) : Option Nat :=
  match atHeight with
  | [b] =>
    if b.height = expected then
      match soleActive b with
      | some v =>
        if (sole = none ∨ sole = some v) ∧ (expected = 0 ∨ b.sender = v) then some v else none
      | none => none
    else none
  | _ => none

/-- The walk's state: the next expected height, the run's validator, and the newest block the run
    has accepted. -/
abbrev WalkState := Nat × Option Nat × Option Block

/-- One step of the walk (`sole_validator_tip`'s loop body): `none` breaks the walk; `some st'`
    advances it, replacing the tip above genesis (the genesis block is never the answer). -/
def soleStep (st : WalkState) (atHeight : List Block) : Option WalkState :=
  match atHeight with
  | [b] =>
    (stepValidator st.1 st.2.1 atHeight).map fun v =>
      (st.1 + 1, some v, if st.1 = 0 then st.2.2 else some b)
  | _ => none

/-- The walk over the height map from genesis: it breaks at the first height that fails
    `stepValidator` and keeps the tip it had. -/
def soleWalk (view : List (List Block)) (st : WalkState) : WalkState :=
  match view with
  | [] => st
  | atHeight :: rest =>
    match soleStep st atHeight with
    | some st' => soleWalk rest st'
    | none => st

/-- The newest block of the run, however short the run is. -/
def runTip (view : List (List Block)) : Option Block :=
  (soleWalk view (0, none, none)).2.2

/-- How many blocks of the run its validator signed: every one above genesis, and genesis when the
    validator signed that too. -/
def runVotes (view : List (List Block)) : Nat :=
  let st := soleWalk view (0, none, none)
  st.1 - 1 +
    match view with
    | [g] :: _ => if st.2.1 = some g.sender then 1 else 0
    | _ => 0

/-- **The newest block only one validator could ever have voted on** (C415), once the run holds
    three of that validator's blocks (`SOLE_RUN_MIN_VOTES`). -/
def soleValidatorTip (view : List (List Block)) : Option Block :=
  if 3 ≤ runVotes view then runTip view else none

/-- The finalized frontier: the latest fringe, plus the sole validator's newest block when the
    walk names one (the model of `DagRepresentation::finalized_frontier`). -/
def finalizedFrontier (fringe : List Msg) (tip : Option Block) : List Msg :=
  match tip with
  | some t => fringe ++ [Msg.mk t.id t.height t.seen]
  | none => fringe

/-- The finalized read over the frontier. -/
abbrev isFinalizedWith (fringe : List Msg) (tip : Option Block) (h : Nat) : Prop :=
  h ∈ fringeSeen (finalizedFrontier fringe tip)

/-- The pre-C415 read that trusts only the recorded fringe (the fringe-only mutant's read). -/
abbrev readWithoutSoleTip (fringe : List Msg) (h : Nat) : Prop := isFinalized fringe h

theorem fringeSeen_append (a b : List Msg) :
    fringeSeen (a ++ b) = fringeSeen a ++ fringeSeen b := by
  simp [fringeSeen, List.map_append]

/-- **The frontier read is the fringe read plus what the tip has seen.** -/
theorem isFinalizedWith_iff (fringe : List Msg) (tip : Option Block) (h : Nat) :
    isFinalizedWith fringe tip h ↔
      isFinalized fringe h ∨ ∃ t, tip = some t ∧ h ∈ t.seen := by
  cases tip with
  | none => simp [isFinalizedWith, finalizedFrontier, isFinalized]
  | some t =>
    simp [isFinalizedWith, finalizedFrontier, isFinalized, fringeSeen_append, fringeSeen,
      List.mem_append]

/-- Without a sole-validator tip the read is exactly the old fringe read: a chain with two or more
    validators at genesis is unaffected. -/
theorem read_without_a_tip_is_the_old_read (fringe : List Msg) (h : Nat) :
    isFinalizedWith fringe none h ↔ isFinalized fringe h := by
  simp [isFinalizedWith, finalizedFrontier, isFinalized]

/-- The sole validator's newest block is finalized under the self-seen construction (the same
    hypothesis `a_fringe_member_is_finalized` uses). -/
theorem the_sole_tip_is_finalized (fringe : List Msg) (view : List (List Block)) (t : Block)
    (htip : soleValidatorTip view = some t) (hself : t.id ∈ t.seen) :
    isFinalizedWith fringe (soleValidatorTip view) t.id := by
  rw [htip]
  simp [isFinalizedWith, finalizedFrontier, fringeSeen, fringeSeen_append, List.mem_append, hself]

/-- Everything the tip has seen is final with it. -/
theorem the_sole_tip_finalizes_what_it_has_seen (fringe : List Msg) (t : Block) (h : Nat)
    (hh : h ∈ t.seen) :
    isFinalizedWith fringe (some t) h := by
  simp [isFinalizedWith, finalizedFrontier, fringeSeen, fringeSeen_append, List.mem_append, hh]

/-- Genesis alone is no answer: a view holding only the genesis block names no tip. -/
theorem a_genesis_block_alone_is_no_tip (g : Block) : soleValidatorTip [[g]] = none := by
  have h : runTip [[g]] = none := by
    simp only [runTip, soleWalk, soleStep]
    cases h : stepValidator 0 none [g] with
    | none => simp [h]
    | some v => simp [h]
  simp [soleValidatorTip, h]

/-- **A short run has no tip**: whatever the read returns, its validator signed three blocks of the
    run. -/
theorem a_tip_has_three_votes (view : List (List Block)) (t : Block)
    (h : soleValidatorTip view = some t) : 3 ≤ runVotes view := by
  by_cases hv : 3 ≤ runVotes view
  · exact hv
  · simp [soleValidatorTip, hv] at h

/-- A view whose first height names no single active validator has no sole-validator tip: a chain
    with two or more validators at genesis is unchanged. -/
theorem a_shared_genesis_has_no_sole_validator_tip (g : Block) (rest : List (List Block))
    (hshared : ∀ v, soleActive g ≠ some v) :
    soleValidatorTip ([g] :: rest) = none := by
  have hstep : stepValidator 0 none [g] = none := by
    simp only [stepValidator]
    split
    · cases h : soleActive g with
      | none => rfl
      | some v => exact absurd h (hshared v)
    · rfl
  have h : runTip ([g] :: rest) = none := by
    simp only [runTip, soleWalk, soleStep, hstep]
    simp
  simp [soleValidatorTip, h]

/-- **The walk never resumes after a failing height.** If walking the prefix `pre` ends in state
    `st'` and the next height fails the step, appending any heights after it leaves the walk's
    answer unchanged: once another validator is named the run is not re-entered. -/
theorem soleWalk_stops_at_first_failure (pre : List (List Block)) :
    ∀ (x : List Block) (rest : List (List Block)) (st st' : WalkState),
      soleWalk pre st = st' → soleStep st' x = none →
        soleWalk (pre ++ x :: rest) st = st' := by
  induction pre with
  | nil =>
    intro x rest st st' hpre hfail
    simp only [List.nil_append, soleWalk] at hpre ⊢
    rw [hpre, hfail]
  | cons a as ih =>
    intro x rest st st' hpre hfail
    rw [List.cons_append]
    simp only [soleWalk] at hpre ⊢
    cases hstep : soleStep st a with
    | none =>
      simp only [hstep] at hpre ⊢
      exact hpre
    | some st1 =>
      simp only [hstep] at hpre ⊢
      exact ih x rest st1 st' hpre hfail

/-- **The tip is a block of the view.** The walk only ever returns a block it read from the view
    (or the accumulator it started with, which is `none` at the top level). -/
theorem soleWalk_returns_only_a_block_of_the_view (view : List (List Block)) :
    ∀ (st : WalkState) (b : Block), (soleWalk view st).2.2 = some b →
      st.2.2 = some b ∨ ∃ hs ∈ view, b ∈ hs := by
  induction view with
  | nil =>
    intro st b hb
    simp only [soleWalk] at hb
    left
    exact hb
  | cons x xs ih =>
    intro st b hb
    cases x with
    | nil =>
      simp only [soleWalk, soleStep] at hb
      left
      exact hb
    | cons a x' =>
      cases x' with
      | cons a2 x'' =>
        simp only [soleWalk, soleStep, stepValidator] at hb
        left
        exact hb
      | nil =>
        cases hstep : stepValidator st.1 st.2.1 [a] with
        | none =>
          simp only [soleWalk, soleStep, hstep] at hb
          left
          exact hb
        | some v =>
          have hwalk : (soleWalk ([a] :: xs) st).2.2 =
              (soleWalk xs (st.1 + 1, some v, if st.1 = 0 then st.2.2 else some a)).2.2 := by
            simp [soleWalk, soleStep, hstep]
          rw [hwalk] at hb
          rcases ih _ b hb with h | ⟨hs, hhs, hmem⟩
          · by_cases h0 : st.1 = 0
            · left
              simpa [h0] using h
            · right
              refine ⟨[a], by simp, ?_⟩
              have h' : (if st.1 = 0 then st.2.2 else some a) = some b := h
              rw [if_neg h0] at h'
              simp only [Option.some.injEq] at h'
              simp [h']
          · right
            exact ⟨hs, List.mem_cons.mpr (Or.inr hhs), hmem⟩

/-- The falsifier of the fringe-only mutant: a four-block sole-validator view with the recorded
    fringe at genesis; the law finalizes the tip, the mutant does not. -/
def sole_validator_mutant : Prop :=
  ∃ (fringe : List Msg) (view : List (List Block)) (t : Block),
    soleValidatorTip view = some t ∧ t.id ∈ t.seen ∧
      isFinalizedWith fringe (soleValidatorTip view) t.id ∧ ¬ readWithoutSoleTip fringe t.id

/-- The mutant: a read that takes the last block of the view whenever it names one sole active
    validator, without requiring the unbroken run from genesis — the shape that would finalize a
    block after a second validator was added and later removed. -/
def lastSoleViewBlock (view : List (List Block)) : Option Block :=
  match view.getLast? with
  | some [b] => match soleActive b with
    | some _ => some b
    | none => none
  | _ => none

def sole_validator_resume_mutant : Prop :=
  ∃ (view : List (List Block)) (t s : Block),
    lastSoleViewBlock view = some t ∧ soleValidatorTip view = some s ∧ t.id ≠ s.id

/-- The mutant: the newest block of any run, without the three-vote gate. -/
def sole_validator_short_run_mutant : Prop :=
  ∃ (view : List (List Block)) (t : Block), runTip view = some t ∧ soleValidatorTip view = none

/-- A run of validator 1 up to height 3, on a genesis signed by another key. -/
def exampleRun : List (List Block) :=
  [[⟨0, 0, 9, [1], [0]⟩], [⟨1, 1, 1, [1], [0, 1]⟩], [⟨2, 2, 1, [1], [0, 1, 2]⟩],
    [⟨3, 3, 1, [1], [0, 1, 2, 3]⟩]]

theorem sole_validator_falsifier : sole_validator_mutant := by
  have htip : soleValidatorTip exampleRun = some ⟨3, 3, 1, [1], [0, 1, 2, 3]⟩ := by decide
  refine ⟨[Msg.mk 0 0 [0]], exampleRun, ⟨3, 3, 1, [1], [0, 1, 2, 3]⟩, htip, by decide, ?_, ?_⟩
  · rw [htip]
    simp [isFinalizedWith, finalizedFrontier, fringeSeen, List.mem_append]
  · simp [readWithoutSoleTip, isFinalized, fringeSeen]

theorem sole_validator_resume_falsifier : sole_validator_resume_mutant := by
  refine ⟨exampleRun ++ [[⟨4, 4, 1, [1, 2], [0, 1, 2, 3, 4]⟩],
    [⟨5, 5, 2, [1, 2], [0, 1, 2, 3, 4, 5]⟩], [⟨6, 6, 1, [1], [0, 1, 2, 3, 4, 5, 6]⟩]],
    ⟨6, 6, 1, [1], [0, 1, 2, 3, 4, 5, 6]⟩, ⟨3, 3, 1, [1], [0, 1, 2, 3]⟩, ?_, ?_, ?_⟩
  · decide
  · decide
  · decide

theorem sole_validator_short_run_falsifier : sole_validator_short_run_mutant :=
  ⟨exampleRun.take 3, ⟨2, 2, 1, [1], [0, 1, 2]⟩, by decide, by decide⟩

/-- **Law 125's amended statement, sole-validator part.** The frontier read is the fringe read
    plus what the tip has seen; without a tip it is the old read; the tip is finalized under
    self-seen and finalizes what it has seen; genesis alone is no tip; a shared genesis gives no
    tip; a failing height ends the walk and appending after it changes nothing; the tip is a block
    of the view and its run holds three of the validator's blocks; and the fringe-only, the
    run-ignoring and the short-run reads are refuted. -/
def sole_validator_statement : Prop :=
  (∀ (fringe : List Msg) (tip : Option Block) (h : Nat),
      isFinalizedWith fringe tip h ↔ isFinalized fringe h ∨ ∃ t, tip = some t ∧ h ∈ t.seen) ∧
  (∀ (fringe : List Msg) (h : Nat), isFinalizedWith fringe none h ↔ isFinalized fringe h) ∧
  (∀ (fringe : List Msg) (view : List (List Block)) (t : Block),
      soleValidatorTip view = some t → t.id ∈ t.seen →
        isFinalizedWith fringe (soleValidatorTip view) t.id) ∧
  (∀ (fringe : List Msg) (t : Block) (h : Nat), h ∈ t.seen → isFinalizedWith fringe (some t) h) ∧
  (∀ g, soleValidatorTip [[g]] = none) ∧
  (∀ (g : Block) (rest : List (List Block)), (∀ v, soleActive g ≠ some v) →
      soleValidatorTip ([g] :: rest) = none) ∧
  (∀ (pre : List (List Block)) (x : List Block) (rest : List (List Block)) (st st' : WalkState),
      soleWalk pre st = st' → soleStep st' x = none → soleWalk (pre ++ x :: rest) st = st') ∧
  (∀ (view : List (List Block)) (b : Block),
      soleValidatorTip view = some b → ∃ hs ∈ view, b ∈ hs) ∧
  (∀ (view : List (List Block)) (b : Block),
      soleValidatorTip view = some b → 3 ≤ runVotes view) ∧
  sole_validator_mutant ∧ sole_validator_resume_mutant ∧ sole_validator_short_run_mutant

theorem sole_validator : sole_validator_statement := by
  refine ⟨isFinalizedWith_iff, read_without_a_tip_is_the_old_read, the_sole_tip_is_finalized,
    the_sole_tip_finalizes_what_it_has_seen, a_genesis_block_alone_is_no_tip,
    a_shared_genesis_has_no_sole_validator_tip, soleWalk_stops_at_first_failure, ?_,
    a_tip_has_three_votes, sole_validator_falsifier, sole_validator_resume_falsifier,
    sole_validator_short_run_falsifier⟩
  intro view b hb
  rcases soleWalk_returns_only_a_block_of_the_view view (0, none, none) b
    (by
      have hv := a_tip_has_three_votes view b hb
      simpa [soleValidatorTip, runTip, hv] using hb) with h | h
  · simp at h
  · exact h

/-! ### Why nothing can be added beside the run

The two facts the read leans on, over any view of valid blocks. `sees` is ancestry, and `parent` is the
pair of validation rules about a block above genesis: its height is one more than its highest
justification's, and a highest justification names its sender as active (C416). -/

/-- **Every block above the tip descends from it**, when the tip is the only block at its height. -/
theorem every_later_block_descends_from_the_tip {β : Type} (view : β → Prop) (height : β → Nat)
    (sees : β → β → Prop) (trans : ∀ a b c, sees a b → sees b c → sees a c)
    (parent : ∀ b, view b → height b ≠ 0 → ∃ p, view p ∧ height p + 1 = height b ∧ sees b p)
    (tip : β) (alone : ∀ b, view b → height b = height tip → b = tip) :
    ∀ b, view b → height tip < height b → sees b tip := by
  have main : ∀ n b, height b = height tip + 1 + n → view b → sees b tip := by
    intro n
    induction n with
    | zero =>
      intro b hb hv
      obtain ⟨p, hp, hh, hs⟩ := parent b hv (by omega)
      rw [alone p hp (by omega)] at hs
      exact hs
    | succ n ih =>
      intro b hb hv
      obtain ⟨p, hp, hh, hs⟩ := parent b hv (by omega)
      exact trans b p tip hs (ih p (by omega) hp)
  intro b hv hlt
  exact main (height b - height tip - 1) b (by omega) hv

/-- **Only the sole validator can sign on top of the run**: when every block at a height names `v`
    alone, every block one higher is signed by `v`. So a second block at a run height is `v`'s own
    equivocation, never a joiner's or an outsider's. -/
theorem only_the_sole_validator_signs_on_the_run {β : Type} (view : β → Prop) (height : β → Nat)
    (sender : β → Nat) (active : β → List Nat)
    (parent : ∀ b, view b → height b ≠ 0 →
      ∃ p, view p ∧ height p + 1 = height b ∧ sender b ∈ active p)
    (v h : Nat) (sole : ∀ p, view p → height p = h → active p = [v]) :
    ∀ b, view b → height b = h + 1 → sender b = v := by
  intro b hv hb
  obtain ⟨p, hp, hh, hs⟩ := parent b hv (by omega)
  rw [sole p hp (by omega)] at hs
  simpa using hs

end FinalityRead
end Rchain
