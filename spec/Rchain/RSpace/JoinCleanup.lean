import Mathlib.Data.List.Basic

/-!
# Law 130 — waiting continuations and the reverse join index

Issue #765 is a Rholang execution defect: two peeks on one channel waited, one send arrived, and
only one peek fired. In `rspace/src/rspace.rs` a COMM removed the matched continuation from its
ordinary row and then removed the row's reverse join from every matched channel unconditionally.
The second waiter was still in the row but the reverse join index no longer named its group, so
the next produce could not find it. PR #767 adds `JoinCleanupMode`: under `PreserveWaiting` a
join is removed only when the ordinary continuation row is empty; `Legacy` keeps the old rule.

The Lean register had no model of this table:

* Law 7 models the join **key** (hash of sorted channels);
* Law 8 and Law 11 model COMM identity and replay agreement;
* Law 9 models the merge-time state-change join map (`join_last_wins`);
* Law 95 models replay-record order and whether one datum survives a fire;
* Law 4a's peek witness covers a single peek (`rholang/tests/execution.rs:peek_and_persistent_work`);
* the flat process model's `Receive` has a persistent flag and no peek flag (`Surface.lean` names
  that boundary).

This module models the RSpace machine's **waiting table and reverse join index** at the level the
fix changes. It is deliberately small: one produced datum at a time, patterns abstracted to
"matches", channels `Nat`, and kinds `linear`, `peek`, `persistent`. The transition mirrors
`RSpace::process_match_found` / `ReplayRSpace::handle_match` through the shared
`RSpace::settle_ordinary_match` and `HotStore::settle_ordinary_continuation`, and models the
reducer's `ProducePeeks` re-produce as the next produce of the same datum. The two cleanup rules differ only in the guard that calls
`removeOrdinaryJoin`.

The Rust anchors are `rspace/src/rspace.rs` (`JoinCleanupMode`, `settle_ordinary_match`),
`rspace/src/hot_store.rs` (`settle_ordinary_continuation`, `joins` / `installed_joins`),
`rspace/src/replay_rspace.rs` (`handle_match`), and `casper/src/runtime_manager.rs` (the release
schedule `join_cleanup_for_version`).
-/

namespace Rchain
namespace JoinCleanup

/-- A channel in this table model. -/
abbrev Chan := Nat

/-- A join key: the channel set a continuation waits on. -/
abbrev JoinKey := List Chan

/-- The three kinds of continuation the table distinguishes. A persistent continuation is the
    #21/#22 control; a peek is a linear continuation whose datum the reducer re-produces. -/
inductive Kind where
  | linear
  | peek
  | persistent
deriving DecidableEq, BEq, Repr

/-- The join-cleanup rule the protocol selects at a height (`JoinCleanupMode` in Rust). -/
inductive JoinCleanupMode where
  | legacy
  | preserveWaiting
deriving DecidableEq, Repr

/-- The RSpace table state this law talks about. `joins` is the ordinary reverse join index
    (`joins : BTreeMap<C, Vec<Vec<C>>>` in `HotStoreState`); `installedJoins` is the separate
    index for installed continuations. The two are kept apart because an ordinary match removes
    from `joins` only. -/
structure Space where
  waits : JoinKey → List Kind
  installed : JoinKey → Option Kind
  data : Chan → Nat
  joins : Chan → List JoinKey
  installedJoins : Chan → List JoinKey

/-- Remove one occurrence of `k` from a waiter row (the row is a multiset of kinds). -/
def removeKind (k : Kind) : List Kind → List Kind
  | [] => []
  | x :: xs => if x = k then xs else x :: removeKind k xs

@[simp] theorem removeKind_nil (k : Kind) : removeKind k [] = [] := rfl

theorem removeKind_cons_of_ne {k x : Kind} (h : x ≠ k) (xs : List Kind) :
    removeKind k (x :: xs) = x :: removeKind k xs := by
  simp [removeKind, h]

@[simp] theorem removeKind_replicate_succ (k : Kind) (n : Nat) :
    removeKind k (List.replicate (n + 1) k) = List.replicate n k := by
  simp [List.replicate_succ, removeKind]

theorem removeKind_eq_nil_iff (k : Kind) : ∀ l : List Kind,
    removeKind k l = [] ↔ l = [] ∨ l = [k] := by
  intro l
  cases l with
  | nil => simp
  | cons x xs =>
      by_cases h : x = k
      · subst h
        simp [removeKind]
      · rw [removeKind_cons_of_ne h]
        simp [h]

/-- Remove one waiter of kind `k` from the ordinary row at `J`. -/
def removeWaiter (J : JoinKey) (k : Kind) (s : Space) : Space :=
  { s with
    waits := fun K => if K = J then removeKind k (s.waits K) else s.waits K }

@[simp] theorem removeWaiter_waits_self (J : JoinKey) (k : Kind) (s : Space) :
    (removeWaiter J k s).waits J = removeKind k (s.waits J) := by
  simp [removeWaiter]

@[simp] theorem removeWaiter_waits_ne {J K : JoinKey} (h : K ≠ J) (k : Kind) (s : Space) :
    (removeWaiter J k s).waits K = s.waits K := by
  simp [removeWaiter, h]

@[simp] theorem removeWaiter_joins (J : JoinKey) (k : Kind) (s : Space) :
    (removeWaiter J k s).joins = s.joins := rfl

@[simp] theorem removeWaiter_installed (J : JoinKey) (k : Kind) (s : Space) :
    (removeWaiter J k s).installed = s.installed := rfl

@[simp] theorem removeWaiter_installedJoins (J : JoinKey) (k : Kind) (s : Space) :
    (removeWaiter J k s).installedJoins = s.installedJoins := rfl

@[simp] theorem removeWaiter_data (J : JoinKey) (k : Kind) (s : Space) :
    (removeWaiter J k s).data = s.data := rfl

/-- Remove `J` from the ordinary reverse join index of every channel in `J`. -/
def removeOrdinaryJoin (J : JoinKey) (s : Space) : Space :=
  { s with
    joins := fun c =>
      if c ∈ J then (s.joins c).filter (fun K => decide (K ≠ J)) else s.joins c }

theorem mem_removeOrdinaryJoin_joins {J K : JoinKey} {c : Chan} (s : Space) :
    K ∈ (removeOrdinaryJoin J s).joins c ↔
      (c ∈ J ∧ K ∈ s.joins c ∧ K ≠ J) ∨ (c ∉ J ∧ K ∈ s.joins c) := by
  by_cases hc : c ∈ J
  · simp [removeOrdinaryJoin, hc, List.mem_filter, decide_eq_true_eq]
  · simp [removeOrdinaryJoin, hc]

theorem removeOrdinaryJoin_joins_mem_of_ne {J K : JoinKey} (hK : K ≠ J) (c : Chan) (s : Space) :
    K ∈ (removeOrdinaryJoin J s).joins c ↔ K ∈ s.joins c := by
  rw [mem_removeOrdinaryJoin_joins]
  by_cases hc : c ∈ J <;> simp [hc, hK]

theorem removeOrdinaryJoin_self_not_mem {J : JoinKey} {c : Chan} (s : Space) (hc : c ∈ J) :
    J ∉ (removeOrdinaryJoin J s).joins c := by
  simp [removeOrdinaryJoin, hc, List.mem_filter]

theorem removeOrdinaryJoin_waits (J : JoinKey) (s : Space) :
    (removeOrdinaryJoin J s).waits = s.waits := rfl

theorem removeOrdinaryJoin_installed (J : JoinKey) (s : Space) :
    (removeOrdinaryJoin J s).installed = s.installed := rfl

theorem removeOrdinaryJoin_installedJoins (J : JoinKey) (s : Space) :
    (removeOrdinaryJoin J s).installedJoins = s.installedJoins := rfl

theorem removeOrdinaryJoin_nodup (J : JoinKey) (s : Space) (c : Chan)
    (h : (s.joins c).Nodup) : ((removeOrdinaryJoin J s).joins c).Nodup := by
  by_cases hc : c ∈ J
  · simp [removeOrdinaryJoin, hc]
    exact h.filter _
  · simp [removeOrdinaryJoin, hc, h]

/-- The cleanup decision of the shared settlement operation: `Legacy` always drops the reverse
    join; `PreserveWaiting` drops it exactly when the ordinary row is empty. -/
def cleanupJoin (mode : JoinCleanupMode) (J : JoinKey) (s : Space) : Space :=
  if mode = .legacy ∨ s.waits J = [] then removeOrdinaryJoin J s else s

theorem cleanupJoin_preserve_waits_eq (J : JoinKey) (s : Space) (h : s.waits J ≠ []) :
    (cleanupJoin .preserveWaiting J s).waits = s.waits := by
  simp [cleanupJoin, h]

theorem cleanupJoin_preserve_joins_eq (J : JoinKey) (s : Space) (h : s.waits J ≠ []) :
    (cleanupJoin .preserveWaiting J s).joins = s.joins := by
  simp [cleanupJoin, h]

theorem cleanupJoin_preserve_joins_empty (J : JoinKey) (s : Space) (h : s.waits J = []) :
    (cleanupJoin .preserveWaiting J s).joins = (removeOrdinaryJoin J s).joins := by
  simp [cleanupJoin, h]

theorem cleanupJoin_preserve_waits_empty (J : JoinKey) (s : Space) (h : s.waits J = []) :
    (cleanupJoin .preserveWaiting J s).waits = s.waits := by
  simp [cleanupJoin, h, removeOrdinaryJoin]

theorem cleanupJoin_legacy_joins (J : JoinKey) (s : Space) :
    (cleanupJoin .legacy J s).joins = (removeOrdinaryJoin J s).joins := by
  simp [cleanupJoin]

/-- The replay path's cleanup function. The law states it is the same function as play's. -/
def replayCleanup (mode : JoinCleanupMode) (J : JoinKey) (s : Space) : Space :=
  cleanupJoin mode J s

/-- A hypothetical one-sided rule: never remove a reverse join (the leak mutant). -/
def cleanupNever (_J : JoinKey) (s : Space) : Space := s

/-- Store an in-hand datum on `c` (the produce found no waiting join). -/
def storeDatum (c : Chan) (s : Space) : Space :=
  { s with data := fun x => if x = c then s.data x + 1 else s.data x }

/-- The index invariant the table must maintain: the ordinary index names a group on each of its
    channels exactly while the group has an ordinary waiter; the installed index names a group on
    each channel exactly while that group has an installed continuation; both indexes are sets. -/
def WellIndexed (s : Space) : Prop :=
  (∀ c J, J ∈ s.joins c ↔ c ∈ J ∧ s.waits J ≠ []) ∧
  (∀ c J, J ∈ s.installedJoins c ↔ c ∈ J ∧ (s.installed J).isSome) ∧
  (∀ c, (s.joins c).Nodup) ∧
  (∀ c, (s.installedJoins c).Nodup)

/-- A produce run (`locked_produce` + `process_match_found`, with the reducer's `ProducePeeks`
    re-produce represented by the recursive `peek` arm). `c` is the channel of the in-hand
    datum. A `store` step ends the run when no join names a waiter on `c`; a `persistent` step
    consumes the datum and keeps the continuation and its join; `linear` and `peek` remove one
    ordinary waiter and clean the join according to `mode`. A `peek` step re-produces the same
    datum, so it continues with another `Run`. -/
inductive Run (mode : JoinCleanupMode) (c : Chan) : Space → Space → Prop where
  | store (s : Space) (h : s.joins c = [] ∧ s.installedJoins c = []) :
      Run mode c s (storeDatum c s)
  | persistent (s : Space) (J : JoinKey) (k : Kind) (hj : J ∈ s.joins c)
      (hk : k ∈ s.waits J) (h : k = Kind.persistent) :
      Run mode c s s
  | linear (s : Space) (J : JoinKey) (k : Kind) (hj : J ∈ s.joins c)
      (hk : k ∈ s.waits J) (h : k = Kind.linear) :
      Run mode c s (cleanupJoin mode J (removeWaiter J k s))
  | peek (s : Space) (J : JoinKey) (k : Kind) (hj : J ∈ s.joins c)
      (hk : k ∈ s.waits J) (h : k = Kind.peek)
      {s' : Space} (hr : Run mode c (cleanupJoin mode J (removeWaiter J k s)) s') :
      Run mode c s s'

/-- The same run with the number of peek continuations it served: `store`, `persistent` and
    `linear` add zero; each `peek` adds one. -/
inductive RunN (mode : JoinCleanupMode) (c : Chan) : Nat → Space → Space → Prop where
  | store (s : Space) (h : s.joins c = [] ∧ s.installedJoins c = []) :
      RunN mode c 0 s (storeDatum c s)
  | persistent (s : Space) (J : JoinKey) (k : Kind) (hj : J ∈ s.joins c)
      (hk : k ∈ s.waits J) (h : k = Kind.persistent) :
      RunN mode c 0 s s
  | linear (s : Space) (J : JoinKey) (k : Kind) (hj : J ∈ s.joins c)
      (hk : k ∈ s.waits J) (h : k = Kind.linear) :
      RunN mode c 0 s (cleanupJoin mode J (removeWaiter J k s))
  | peek (s : Space) (J : JoinKey) (k : Kind) (hj : J ∈ s.joins c)
      (hk : k ∈ s.waits J) (h : k = Kind.peek)
      {n : Nat} {s' : Space} (hr : RunN mode c n (cleanupJoin mode J (removeWaiter J k s)) s') :
      RunN mode c (n + 1) s s'

/-! ## The index invariant under the two rules -/

/-- `PreserveWaiting` keeps the ordinary join iff the row still has a waiter. -/
theorem join_removed_iff_row_empty {s : Space} (hw : WellIndexed s) (J : JoinKey) :
    ∀ c, c ∈ J →
      (J ∈ (cleanupJoin .preserveWaiting J s).joins c ↔ s.waits J ≠ []) := by
  intro c hc
  by_cases hempty : s.waits J = []
  · have hnot : J ∉ (cleanupJoin .preserveWaiting J s).joins c := by
      rw [cleanupJoin_preserve_joins_empty J s hempty]
      exact removeOrdinaryJoin_self_not_mem s hc
    simp [hempty, hnot]
  · have hmem : J ∈ s.joins c := (hw.1 c J).mpr ⟨hc, hempty⟩
    rw [cleanupJoin_preserve_joins_eq J s hempty]
    simp [hempty, hmem]

/-- Removing one waiter and applying `PreserveWaiting` cleanup preserves `WellIndexed`. -/
theorem ordinaryMatch_preserves_wellIndexed {s : Space} {J : JoinKey} {k : Kind}
    (hw : WellIndexed s) (hk : k ∈ s.waits J) :
    WellIndexed (cleanupJoin .preserveWaiting J (removeWaiter J k s)) := by
  set s0 : Space := removeWaiter J k s with hs0
  have hwaits_self0 : s0.waits J = removeKind k (s.waits J) := by
    simp [s0, removeWaiter]
  have hwaits_ne0 : ∀ K, K ≠ J → s0.waits K = s.waits K := by
    intro K hK
    simp [s0, removeWaiter, hK]
  have hjoins0 : s0.joins = s.joins := by simp [s0, removeWaiter]
  have hinst0 : s0.installed = s.installed := by simp [s0, removeWaiter]
  have hinstJoins0 : s0.installedJoins = s.installedJoins := by simp [s0, removeWaiter]
  by_cases hempty : s0.waits J = []
  · -- the ordinary row became empty: cleanup removes the join
    have hs1eq : cleanupJoin .preserveWaiting J s0 = removeOrdinaryJoin J s0 := by
      simp [cleanupJoin, hempty]
    have hs1joins : (cleanupJoin .preserveWaiting J s0).joins =
        (removeOrdinaryJoin J s0).joins := by rw [hs1eq]
    have hs1waits : (cleanupJoin .preserveWaiting J s0).waits = s0.waits := by
      rw [hs1eq]; rfl
    have hs1inst : (cleanupJoin .preserveWaiting J s0).installed = s.installed := by
      rw [hs1eq]; simp [removeOrdinaryJoin, hinst0]
    have hs1instJ : (cleanupJoin .preserveWaiting J s0).installedJoins =
        s.installedJoins := by
      rw [hs1eq]; simp [removeOrdinaryJoin, hinstJoins0]
    refine ⟨?_, ?_, ?_, ?_⟩
    · intro c K
      by_cases hKJ : K = J
      · subst hKJ
        have hs1waitsJ : (cleanupJoin .preserveWaiting K s0).waits K = [] := by
          rw [hs1waits, hempty]
        by_cases hc : c ∈ K
        · have hnot : K ∉ (cleanupJoin .preserveWaiting K s0).joins c := by
            rw [hs1joins]
            exact removeOrdinaryJoin_self_not_mem s0 hc
          simp [hs1waitsJ, hnot]
        · have hold : K ∉ s.joins c := by
            intro hmem
            exact hc ((hw.1 c K).mp hmem).1
          have hnot : K ∉ (cleanupJoin .preserveWaiting K s0).joins c := by
            rw [hs1joins, mem_removeOrdinaryJoin_joins]
            simp [hc, hold, hjoins0]
          simp [hs1waitsJ, hc, hnot]
      · have hs1waitsK : (cleanupJoin .preserveWaiting J s0).waits K = s.waits K := by
          rw [hs1waits, hwaits_ne0 K hKJ]
        rw [hs1joins]
        rw [removeOrdinaryJoin_joins_mem_of_ne hKJ c s0]
        rw [hjoins0, hs1waitsK]
        exact hw.1 c K
    · intro c K
      rw [hs1instJ, hs1inst]
      exact hw.2.1 c K
    · intro c
      rw [hs1joins]
      exact removeOrdinaryJoin_nodup J s0 c (by rw [hjoins0]; exact hw.2.2.1 c)
    · intro c
      rw [hs1instJ]
      exact hw.2.2.2 c
  · -- the entry row still has a waiter: cleanup leaves the state unchanged
    have hs1eq : cleanupJoin .preserveWaiting J s0 = s0 := by
      simp [cleanupJoin, hempty]
    rw [hs1eq]
    have hrow_nonempty : s.waits J ≠ [] := by
      intro hnil
      apply hempty
      rw [hwaits_self0, hnil]
      simp
    refine ⟨?_, ?_, ?_, ?_⟩
    · intro c K
      by_cases hKJ : K = J
      · rw [hKJ]
        have hrem_nonempty : s0.waits J ≠ [] := hempty
        rw [hjoins0]
        constructor
        · intro hmem
          exact ⟨((hw.1 c J).mp hmem).1, hrem_nonempty⟩
        · rintro ⟨hcJ, _⟩
          exact (hw.1 c J).mpr ⟨hcJ, hrow_nonempty⟩
      · rw [hjoins0, hwaits_ne0 K hKJ]
        exact hw.1 c K
    · intro c K
      rw [hinst0, hinstJoins0]
      exact hw.2.1 c K
    · intro c
      rw [hjoins0]
      exact hw.2.2.1 c
    · intro c
      rw [hinstJoins0]
      exact hw.2.2.2 c

theorem cleanupJoin_installed_eq (mode : JoinCleanupMode) (J : JoinKey) (s : Space) :
    (cleanupJoin mode J s).installed = s.installed ∧
      (cleanupJoin mode J s).installedJoins = s.installedJoins := by
  unfold cleanupJoin
  split_ifs
  · simp [removeOrdinaryJoin]
  · exact ⟨rfl, rfl⟩

/-- `PreserveWaiting` preserves the index invariant across a whole produce/re-produce run. -/
theorem preserve_waiting_preserves_wellIndexed {c : Chan} {s s' : Space}
    (hw : WellIndexed s) (hr : Run .preserveWaiting c s s') : WellIndexed s' := by
  revert hw
  induction hr with
  | store s _ =>
      intro hw
      simpa [storeDatum, WellIndexed] using hw
  | persistent s _ _ _ _ _ =>
      intro hw
      exact hw
  | linear s _ _ _ hk _ =>
      intro hw
      exact ordinaryMatch_preserves_wellIndexed hw hk
  | peek s _ _ _ hk _ _ ih =>
      intro hw
      exact ih (ordinaryMatch_preserves_wellIndexed hw hk)

/-- An ordinary match never mutates the installed row or the installed join index (the #21/#22
    invariant; installed joins live in their own map and are never reached by ordinary cleanup). -/
theorem match_leaves_installed_untouched {mode : JoinCleanupMode} {c : Chan} {s s' : Space}
    (hr : Run mode c s s') :
    s'.installed = s.installed ∧ s'.installedJoins = s.installedJoins := by
  induction hr with
  | store s _ =>
      simp [storeDatum]
  | persistent s _ _ _ _ _ => exact ⟨rfl, rfl⟩
  | linear s J k _ _ _ =>
      have hc := cleanupJoin_installed_eq mode J (removeWaiter J k s)
      constructor
      · rw [hc.1]; simp [removeWaiter]
      · rw [hc.2]; simp [removeWaiter]
  | peek s J k _ _ _ _ ih =>
      have hc := cleanupJoin_installed_eq mode J (removeWaiter J k s)
      constructor
      · rw [ih.1, hc.1]; simp [removeWaiter]
      · rw [ih.2, hc.2]; simp [removeWaiter]

/-! ## The #765 witness: peeks on one channel -/

/-- `n` peeks waiting on channel `0`, indexed by the ordinary reverse join when `n > 0`. -/
def peeksState (n : Nat) : Space where
  waits := fun K => if K = [0] then List.replicate n Kind.peek else []
  installed := fun _ => none
  data := fun _ => 0
  joins := fun c => if c = 0 then (if n = 0 then [] else [[0]]) else []
  installedJoins := fun _ => []

/-- The final state after all peeks and the datum have settled: empty row, empty join, one
    datum stored on channel `0`. -/
def storedPeeksState : Space := storeDatum 0 (peeksState 0)

theorem peeksState_wellIndexed (n : Nat) : WellIndexed (peeksState n) := by
  unfold WellIndexed
  refine ⟨?_, ?_, ?_, ?_⟩
  · intro c J
    by_cases hc : c = 0
    · subst hc
      by_cases hn : n = 0
      · subst hn
        simp [peeksState]
      · have hrep : List.replicate n Kind.peek ≠ [] := by
          intro hnil
          exact hn (by simpa [List.replicate_eq_nil] using hnil)
        by_cases hJ : J = [0]
        · subst hJ
          simp [peeksState, hn, hrep]
        · simp [peeksState, hn, hJ, hrep]
    · by_cases hJ : J = [0]
      · subst hJ
        simp [peeksState, hc]
      · simp [peeksState, hc, hJ]
  · intro c J
    simp [peeksState]
  · intro c
    by_cases hc : c = 0
    · subst hc
      by_cases hn : n = 0 <;> simp [peeksState, hn]
    · simp [peeksState, hc]
  · intro _
    simp [peeksState]

theorem space_ext {s t : Space}
    (h1 : s.waits = t.waits) (h2 : s.installed = t.installed)
    (h3 : s.data = t.data) (h4 : s.joins = t.joins)
    (h5 : s.installedJoins = t.installedJoins) : s = t := by
  cases s
  cases t
  simp_all

theorem cleanupJoin_preserve_waits (J : JoinKey) (s : Space) :
    (cleanupJoin .preserveWaiting J s).waits = s.waits := by
  by_cases h : s.waits J = []
  · exact cleanupJoin_preserve_waits_empty J s h
  · exact cleanupJoin_preserve_waits_eq J s h

theorem cleanupJoin_data (mode : JoinCleanupMode) (J : JoinKey) (s : Space) :
    (cleanupJoin mode J s).data = s.data := by
  unfold cleanupJoin
  split_ifs <;> rfl

theorem cleanupJoin_installed (mode : JoinCleanupMode) (J : JoinKey) (s : Space) :
    (cleanupJoin mode J s).installed = s.installed :=
  (cleanupJoin_installed_eq mode J s).1

theorem cleanupJoin_installedJoins (mode : JoinCleanupMode) (J : JoinKey) (s : Space) :
    (cleanupJoin mode J s).installedJoins = s.installedJoins :=
  (cleanupJoin_installed_eq mode J s).2

/-- Removing one peek from `n + 1` waiting peeks and applying `PreserveWaiting` cleanup is
    exactly the state with `n` waiting peeks. -/
theorem peek_step_peeksState (n : Nat) :
    cleanupJoin .preserveWaiting [0] (removeWaiter [0] Kind.peek (peeksState (n + 1))) =
      peeksState n := by
  apply space_ext
  · funext K
    rw [cleanupJoin_preserve_waits]
    by_cases hK : K = [0]
    · subst hK
      simp [removeWaiter, peeksState, removeKind]
    · simp [removeWaiter, peeksState, hK]
  · funext K
    rw [cleanupJoin_installed]
    simp [removeWaiter, peeksState]
  · funext x
    rw [cleanupJoin_data]
    simp [removeWaiter, peeksState]
  · funext c
    have hrow : (removeWaiter [0] Kind.peek (peeksState (n + 1))).waits [0] =
        List.replicate n Kind.peek := by
      simp [removeWaiter, peeksState, removeKind]
    by_cases hc : c = 0
    · subst hc
      by_cases hn : n = 0
      · subst hn
        have hempty : (removeWaiter [0] Kind.peek (peeksState (0 + 1))).waits [0] = [] := by
          simpa using hrow
        rw [cleanupJoin_preserve_joins_empty _ _ hempty]
        simp [removeOrdinaryJoin, removeWaiter, peeksState, List.mem_filter]
      · have hnon : (removeWaiter [0] Kind.peek (peeksState (n + 1))).waits [0] ≠ [] := by
          rw [hrow]; simp [hn]
        rw [cleanupJoin_preserve_joins_eq _ _ hnon]
        simp [removeWaiter, peeksState, hn]
    · by_cases hn : n = 0
      · subst hn
        have hempty : (removeWaiter [0] Kind.peek (peeksState (0 + 1))).waits [0] = [] := by
          simpa using hrow
        rw [cleanupJoin_preserve_joins_empty _ _ hempty]
        simp [removeOrdinaryJoin, removeWaiter, peeksState, hc, List.mem_filter]
      · have hnon : (removeWaiter [0] Kind.peek (peeksState (n + 1))).waits [0] ≠ [] := by
          rw [hrow]; simp [hn]
        rw [cleanupJoin_preserve_joins_eq _ _ hnon]
        simp [removeWaiter, peeksState, hc]
  · funext c
    rw [cleanupJoin_installedJoins]
    simp [removeWaiter, peeksState]

/-- The legacy cleanup state after serving one peek from `n + 1` waiting peeks. -/
theorem legacyStepState_waits (n : Nat) :
    (cleanupJoin .legacy [0] (removeWaiter [0] Kind.peek (peeksState (n + 1)))).waits [0] =
      List.replicate n Kind.peek := by
  have hc : cleanupJoin .legacy [0] (removeWaiter [0] Kind.peek (peeksState (n + 1))) =
      removeOrdinaryJoin [0] (removeWaiter [0] Kind.peek (peeksState (n + 1))) := by
    simp [cleanupJoin]
  rw [hc, removeOrdinaryJoin_waits, removeWaiter_waits_self]
  simp [peeksState, removeKind]

theorem legacyStepState_joins (n : Nat) :
    (cleanupJoin .legacy [0] (removeWaiter [0] Kind.peek (peeksState (n + 1)))).joins 0 = [] := by
  have hc : cleanupJoin .legacy [0] (removeWaiter [0] Kind.peek (peeksState (n + 1))) =
      removeOrdinaryJoin [0] (removeWaiter [0] Kind.peek (peeksState (n + 1))) := by
    simp [cleanupJoin]
  rw [hc]
  simp [removeOrdinaryJoin, removeWaiter, peeksState, List.mem_filter]

/-- **Every matching peek is served once and the datum survives.** Starting with `n` waiting
    peeks on channel `0` and one in-hand datum, the `PreserveWaiting` run serves exactly `n`
    peeks and ends with the datum stored, the row and join empty. -/
theorem peeks_all_served_once_and_datum_survives :
    ∀ n : Nat, RunN .preserveWaiting 0 n (peeksState n) storedPeeksState := by
  intro n
  induction n with
  | zero =>
      have hstore : (peeksState 0).joins 0 = [] ∧ (peeksState 0).installedJoins 0 = [] := by
        simp [peeksState]
      simpa [storedPeeksState] using RunN.store (mode := .preserveWaiting) (c := 0)
        (peeksState 0) hstore
  | succ n ih =>
      have hj : [0] ∈ (peeksState (n + 1)).joins 0 := by
        simp [peeksState]
      have hk : Kind.peek ∈ (peeksState (n + 1)).waits [0] := by
        simp [peeksState, List.mem_replicate]
      have ih' : RunN .preserveWaiting 0 n
          (cleanupJoin .preserveWaiting [0] (removeWaiter [0] Kind.peek (peeksState (n + 1))))
          storedPeeksState := by
        rw [peek_step_peeksState]
        exact ih
      have hstep : RunN .preserveWaiting 0 (n + 1) (peeksState (n + 1)) storedPeeksState :=
        RunN.peek (mode := .preserveWaiting) (c := 0)
          (s := peeksState (n + 1)) (J := [0]) (k := Kind.peek)
          hj hk rfl ih'
      exact hstep

/-- A run from a state whose ordinary join index at `c` is empty serves no peek: only `store`
    can apply. -/
theorem runN_no_join_serves_zero {mode : JoinCleanupMode} {c} {n : Nat} {s s' : Space}
    (hjoin : s.joins c = []) (hr : RunN mode c n s s') : n = 0 := by
  cases hr with
  | store s h => rfl
  | persistent s J k hj hk h =>
      simp [hjoin] at hj
  | linear s J k hj hk h =>
      simp [hjoin] at hj
  | peek s J k hj hk h hr =>
      simp [hjoin] at hj

/-- The legacy rule cannot serve both peeks in the #765 witness: after the first match it has
    removed the shared join, and a run without a join serves nothing further. -/
theorem legacy_two_peeks_cannot_serve_both :
    ¬ ∃ s' : Space, RunN .legacy 0 2 (peeksState 2) s' := by
  rintro ⟨s', hr⟩
  cases hr with
  | peek s J k hj' hk' h hr' =>
      have hJ : J = [0] := by simpa [peeksState] using hj'
      subst hJ
      have hk : k = Kind.peek := by
        have h' : k = Kind.peek ∨ k = Kind.peek := by simpa [peeksState] using hk'
        exact h'.elim id id
      subst hk
      have hjoins : (cleanupJoin .legacy [0] (removeWaiter [0] Kind.peek (peeksState 2))).joins 0
          = [] := legacyStepState_joins 1
      have hzero := runN_no_join_serves_zero (mode := .legacy) (c := 0) hjoins hr'
      omega

/-- The legacy rule serves only one of the two peeks and strands the other. -/
theorem legacy_two_peeks_serves_only_one :
    ∃ s' : Space, RunN .legacy 0 1 (peeksState 2) s' ∧
      s'.waits [0] = [Kind.peek] ∧ s'.joins 0 = [] := by
  let s1 := cleanupJoin .legacy [0] (removeWaiter [0] Kind.peek (peeksState 2))
  have hj : [0] ∈ (peeksState 2).joins 0 := by simp [peeksState]
  have hk : Kind.peek ∈ (peeksState 2).waits [0] := by
    simp [peeksState, List.mem_replicate]
  have hstore : s1.joins 0 = [] ∧ s1.installedJoins 0 = [] := by
    constructor
    · simpa [s1] using legacyStepState_joins 1
    · simp [s1, cleanupJoin, removeOrdinaryJoin, removeWaiter, peeksState]
  refine ⟨storeDatum 0 s1, ?_, ?_, ?_⟩
  · have hstep : RunN .legacy 0 1 (peeksState 2) (storeDatum 0 s1) :=
      RunN.peek (mode := .legacy) (c := 0) (s := peeksState 2)
        (J := [0]) (k := Kind.peek) hj hk rfl
        (RunN.store (mode := .legacy) (c := 0) s1 hstore)
    exact hstep
  · simpa [storeDatum, s1] using legacyStepState_waits 1
  · simpa [storeDatum, s1] using legacyStepState_joins 1

/-! ## Mutants and the release schedule -/

/-- The legacy rule breaks the index invariant on the #765 witness: a waiter remains in the row
    while its reverse join is gone. -/
theorem legacy_orphans_a_remaining_waiter :
    ∃ s s' : Space, WellIndexed s ∧ Run .legacy 0 s s' ∧ ¬ WellIndexed s' := by
  let s1 := cleanupJoin .legacy [0] (removeWaiter [0] Kind.peek (peeksState 2))
  have hj : [0] ∈ (peeksState 2).joins 0 := by simp [peeksState]
  have hk : Kind.peek ∈ (peeksState 2).waits [0] := by
    simp [peeksState, List.mem_replicate]
  have hstore : s1.joins 0 = [] ∧ s1.installedJoins 0 = [] := by
    constructor
    · simpa [s1] using legacyStepState_joins 1
    · simp [s1, cleanupJoin, removeOrdinaryJoin, removeWaiter, peeksState]
  refine ⟨peeksState 2, storeDatum 0 s1, peeksState_wellIndexed 2, ?_, ?_⟩
  · exact Run.peek (mode := .legacy) (c := 0) (s := peeksState 2) (J := [0])
      (k := Kind.peek) hj hk rfl (Run.store (mode := .legacy) (c := 0) s1 hstore)
  · intro hw
    have hwaits : (storeDatum 0 s1).waits [0] = [Kind.peek] := by
      simpa [storeDatum, s1] using legacyStepState_waits 1
    have hjoins : (storeDatum 0 s1).joins 0 = [] := by
      simpa [storeDatum] using hstore.1
    have hmem := (hw.1 0 [0]).mpr ⟨by simp, by rw [hwaits]; simp⟩
    rw [hjoins] at hmem
    exact absurd hmem (by simp)

/-- A never-drop rule leaks a stale reverse join once the last waiter has left, so the law's
    cleanup is an iff rather than a one-sided "keep". -/
theorem never_drop_leaks :
    ∃ s s' : Space, WellIndexed s ∧
      s' = cleanupNever [0] (removeWaiter [0] Kind.peek (peeksState 1)) ∧
      (s'.waits [0] = [] ∧ [0] ∈ s'.joins 0) ∧ ¬ WellIndexed s' := by
  let s0 := removeWaiter [0] Kind.peek (peeksState 1)
  refine ⟨peeksState 1, s0, peeksState_wellIndexed 1, rfl, ?_, ?_⟩
  · constructor
    · simp [s0, removeWaiter, peeksState, removeKind]
    · simp [s0, removeWaiter, peeksState]
  · intro hw
    have hwaits : s0.waits [0] = [] := by simp [s0, removeWaiter, peeksState, removeKind]
    have hjoins : [0] ∈ s0.joins 0 := by simp [s0, removeWaiter, peeksState]
    have hmem := (hw.1 0 [0]).mp hjoins
    exact hmem.2 hwaits

/-- The release schedule as `join_cleanup_for_version` in `casper/src/runtime_manager.rs`: no
    introduction scheduled means `Legacy`; otherwise the rule turns on at its version. -/
def modeFor (scheduled : Nat) (introduced : Option Nat) : JoinCleanupMode :=
  match introduced with
  | none => .legacy
  | some v => if v ≤ scheduled then .preserveWaiting else .legacy

theorem no_scheduled_introduction_is_legacy (h : Nat) :
    modeFor h none = .legacy := rfl

theorem before_introduction_is_legacy {h v : Nat} (hv : h < v) :
    modeFor h (some v) = .legacy := by
  simp [modeFor, Nat.not_le.mpr hv]

theorem at_or_after_introduction_is_preserve {h v : Nat} (hv : v ≤ h) :
    modeFor h (some v) = .preserveWaiting := by
  simp [modeFor, hv]

theorem modeFor_monotone {h₁ h₂ v : Nat} (hle : h₁ ≤ h₂)
    (h : modeFor h₁ (some v) = .preserveWaiting) :
    modeFor h₂ (some v) = .preserveWaiting := by
  unfold modeFor at h ⊢
  by_cases hv : v ≤ h₁
  · have hv2 : v ≤ h₂ := le_trans hv hle
    simp [hv, hv2]
  · simp [hv] at h

theorem replay_mirrors_play_cleanup (mode : JoinCleanupMode) (J : JoinKey) (s : Space) :
    replayCleanup mode J s = cleanupJoin mode J s := rfl

/-- **Law 130a — reverse joins are dropped only when the last ordinary waiter leaves.** -/
def law130a_statement : Prop :=
  (∀ (c : Chan) (s s' : Space), WellIndexed s → Run .preserveWaiting c s s' →
    WellIndexed s') ∧
  (∀ (s : Space), WellIndexed s → ∀ (J : JoinKey) (c : Chan), c ∈ J →
    (J ∈ (cleanupJoin .preserveWaiting J s).joins c ↔ s.waits J ≠ [])) ∧
  (∀ (mode : JoinCleanupMode) (c : Chan) (s s' : Space), Run mode c s s' →
    s'.installed = s.installed ∧ s'.installedJoins = s.installedJoins) ∧
  (∃ s s' : Space, WellIndexed s ∧ Run .legacy 0 s s' ∧ ¬ WellIndexed s') ∧
  (∃ s s' : Space, WellIndexed s ∧
    s' = cleanupNever [0] (removeWaiter [0] Kind.peek (peeksState 1)) ∧
    (s'.waits [0] = [] ∧ [0] ∈ s'.joins 0) ∧ ¬ WellIndexed s')

def law130a_mutant : Prop :=
  ∀ (c : Chan) (s s' : Space), WellIndexed s → Run .legacy c s s' → WellIndexed s'

theorem law130a_falsifier : ¬ law130a_mutant := by
  intro h
  rcases legacy_orphans_a_remaining_waiter with ⟨s, s', hw, hr, hnot⟩
  exact hnot (h 0 s s' hw hr)

theorem law130a : law130a_statement := by
  refine ⟨?_, ?_, ?_, legacy_orphans_a_remaining_waiter, never_drop_leaks⟩
  · intro c s s' hw hr
    exact preserve_waiting_preserves_wellIndexed hw hr
  · intro s hw J c hc
    exact join_removed_iff_row_empty hw J c hc
  · intro mode c s s' hr
    exact match_leaves_installed_untouched hr

/-- **Law 130b — every matching peek is served once and the datum survives; play and replay use
    the same rule and the release schedule selects it.** -/
def law130b_statement : Prop :=
  (∀ n : Nat, RunN .preserveWaiting 0 n (peeksState n) storedPeeksState) ∧
  (¬ ∃ s' : Space, RunN .legacy 0 2 (peeksState 2) s') ∧
  (∃ s' : Space, RunN .legacy 0 1 (peeksState 2) s' ∧
    s'.waits [0] = [Kind.peek] ∧ s'.joins 0 = []) ∧
  (∀ (mode : JoinCleanupMode) (J : JoinKey) (s : Space),
    replayCleanup mode J s = cleanupJoin mode J s) ∧
  (∀ h : Nat, modeFor h none = .legacy) ∧
  (∀ h v : Nat, h < v → modeFor h (some v) = .legacy) ∧
  (∀ h v : Nat, v ≤ h → modeFor h (some v) = .preserveWaiting) ∧
  (∀ h₁ h₂ v : Nat, h₁ ≤ h₂ → modeFor h₁ (some v) = .preserveWaiting →
    modeFor h₂ (some v) = .preserveWaiting)

def law130b_mutant : Prop :=
  ∀ n : Nat, RunN .legacy 0 n (peeksState n) storedPeeksState

theorem law130b_falsifier : ¬ law130b_mutant := by
  intro h
  exact legacy_two_peeks_cannot_serve_both ⟨storedPeeksState, h 2⟩

theorem law130b : law130b_statement := by
  refine ⟨peeks_all_served_once_and_datum_survives, legacy_two_peeks_cannot_serve_both,
    legacy_two_peeks_serves_only_one, ?_, no_scheduled_introduction_is_legacy, ?_, ?_, ?_⟩
  · intro mode J s
    exact replay_mirrors_play_cleanup mode J s
  · intro h v hv
    exact before_introduction_is_legacy hv
  · intro h v hv
    exact at_or_after_introduction_is_preserve hv
  · intro h₁ h₂ v hle h
    exact modeFor_monotone hle h

/-! ## Finite multi-channel settlements and conditional service fairness

The `Space` above already has a `JoinKey := List Chan` and multiple waiters per row; these lemmas
make the multi-channel and explicit-selection consequences available to the law register and to the
JSONL checker. The executable trace corpus (`spec/conformance/join_cleanup.jsonl`, checked by
`Rchain.JoinCleanupCheck`) exercises the concrete finite states; the kernel theorems here are the
abstract counterpart and are deliberately kept separate from that executable check. -/

/-- Cleanup of one selected join does not disturb another join's reverse index. -/
theorem cleanupJoin_other_joins (mode : JoinCleanupMode) (J K : JoinKey) (hK : K ≠ J)
    (s : Space) (c : Chan) :
    K ∈ (cleanupJoin mode J s).joins c ↔ K ∈ s.joins c := by
  unfold cleanupJoin
  split_ifs
  · exact removeOrdinaryJoin_joins_mem_of_ne hK c s
  · exact Iff.rfl

/-- Cleanup of one selected join does not disturb another waiter row. -/
theorem cleanupJoin_other_waits (mode : JoinCleanupMode) (J K : JoinKey) (_hK : K ≠ J)
    (s : Space) :
    (cleanupJoin mode J s).waits K = s.waits K := by
  unfold cleanupJoin
  split_ifs <;> rfl

/-- A selected ordinary match removes only the selected waiter; every other row is unchanged. -/
theorem selected_match_other_rows (mode : JoinCleanupMode) (J K : JoinKey) (hK : K ≠ J)
    (k : Kind) (s : Space) :
    (cleanupJoin mode J (removeWaiter J k s)).waits K = s.waits K := by
  rw [cleanupJoin_other_waits mode J K hK]
  exact removeWaiter_waits_ne hK k s

/-- A selected ordinary match (linear or peek) never changes stored data: a linear datum is
    consumed in hand, a peek datum is re-produced by the reducer, not left in this table. -/
theorem ordinary_match_preserves_data (mode : JoinCleanupMode) (J : JoinKey) (k : Kind)
    (s : Space) :
    (cleanupJoin mode J (removeWaiter J k s)).data = s.data := by
  rw [cleanupJoin_data]
  simp [removeWaiter]

/-- The selected waiter is removed once, even from a multi-waiter row. -/
theorem selected_match_removes_one_waiter (J : JoinKey) (k : Kind) (s : Space) :
    (cleanupJoin .preserveWaiting J (removeWaiter J k s)).waits J =
      removeKind k (s.waits J) := by
  rw [cleanupJoin_preserve_waits]
  exact removeWaiter_waits_self J k s

/-- A peek is enabled when its join is indexed on the producing channel and its row contains a
    peek waiter. The definition names the condition rather than hiding it in a scheduler. -/
def EnabledPeek (_mode : JoinCleanupMode) (c : Chan) (s : Space) : Prop :=
  ∃ J : JoinKey, J ∈ s.joins c ∧ Kind.peek ∈ s.waits J

/-- One explicitly selected peek settlement: the selected waiter leaves, cleanup follows the mode,
    and the data table is untouched. -/
def PeekServiceStep (mode : JoinCleanupMode) (c : Chan) (s s' : Space) : Prop :=
  ∃ J : JoinKey, J ∈ s.joins c ∧ Kind.peek ∈ s.waits J ∧
    s' = cleanupJoin mode J (removeWaiter J Kind.peek s)

/-- **The explicitly stated fairness assumption.** Every state in which a peek is enabled admits
    its peek service step; a scheduler that keeps choosing enabled actions cannot postpone it
    forever. This is a condition on the environment, not a theorem about an arbitrary scheduler. -/
def ContinuousPeekFairness (mode : JoinCleanupMode) (c : Chan) : Prop :=
  ∀ s : Space, EnabledPeek mode c s → ∃ s' : Space, PeekServiceStep mode c s s'

theorem enabled_peek_has_service_step {mode : JoinCleanupMode} {c : Chan} {s : Space}
    (h : EnabledPeek mode c s) : ∃ s' : Space, PeekServiceStep mode c s s' := by
  rcases h with ⟨J, hj, hk⟩
  exact ⟨cleanupJoin mode J (removeWaiter J Kind.peek s), J, hj, hk, rfl⟩

/-- **Conditional service fairness.** Under `ContinuousPeekFairness`, an enabled peek has a
    service step, and that step preserves the stored data table. In the concrete trace corpus the
    corresponding check is `Rchain.JoinCleanupCheck.peekFairnessOk`. -/
theorem conditional_peek_service_fairness {mode : JoinCleanupMode} {c : Chan} {s : Space}
    (fair : ContinuousPeekFairness mode c) (h : EnabledPeek mode c s) :
    ∃ s' : Space, PeekServiceStep mode c s s' ∧ s'.data = s.data := by
  rcases fair s h with ⟨s', hs'⟩
  refine ⟨s', hs', ?_⟩
  rcases hs' with ⟨J, _hj, _hk, rfl⟩
  exact ordinary_match_preserves_data mode J Kind.peek s

/-- Installed joins are untouched by every ordinary selected settlement, including the multi-channel
    case (the existing `match_leaves_installed_untouched` lifted to an explicit cleanup step). -/
theorem selected_match_preserves_installed (mode : JoinCleanupMode) (J : JoinKey) (k : Kind)
    (s : Space) :
    (cleanupJoin mode J (removeWaiter J k s)).installed = s.installed ∧
      (cleanupJoin mode J (removeWaiter J k s)).installedJoins = s.installedJoins := by
  have hc := cleanupJoin_installed_eq mode J (removeWaiter J k s)
  refine ⟨?_, ?_⟩
  · rw [hc.1]
    simp [removeWaiter]
  · rw [hc.2]
    simp [removeWaiter]

/-- **The strengthened finite-range clauses registered with Law 130b.** Arbitrary finite join keys
    (not only one channel), arbitrary kind selection, and conditional service fairness for an
    explicitly selected peek. The concrete finite traces are checked by `Rchain.JoinCleanupCheck`;
    these are the abstract kernel statements. -/
def law130b_multi_channel_statement : Prop :=
  (∀ (mode : JoinCleanupMode) (J K : JoinKey), K ≠ J → ∀ (s : Space) (c : Chan),
      K ∈ (cleanupJoin mode J s).joins c ↔ K ∈ s.joins c) ∧
  (∀ (mode : JoinCleanupMode) (J K : JoinKey), K ≠ J → ∀ (k : Kind) (s : Space),
      (cleanupJoin mode J (removeWaiter J k s)).waits K = s.waits K) ∧
  (∀ (mode : JoinCleanupMode) (J : JoinKey) (k : Kind) (s : Space),
      (cleanupJoin mode J (removeWaiter J k s)).data = s.data) ∧
  (∀ (mode : JoinCleanupMode) (c : Chan) (s : Space),
      ContinuousPeekFairness mode c → EnabledPeek mode c s →
        ∃ s' : Space, PeekServiceStep mode c s s' ∧ s'.data = s.data) ∧
  (∀ (mode : JoinCleanupMode) (J : JoinKey) (k : Kind) (s : Space),
      (cleanupJoin mode J (removeWaiter J k s)).installed = s.installed ∧
        (cleanupJoin mode J (removeWaiter J k s)).installedJoins = s.installedJoins)

theorem law130b_multi_channel : law130b_multi_channel_statement := by
  refine ⟨?_, ?_, ?_, ?_, ?_⟩
  · intro mode J K hK s c
    exact cleanupJoin_other_joins mode J K hK s c
  · intro mode J K hK k s
    exact selected_match_other_rows mode J K hK k s
  · intro mode J k s
    exact ordinary_match_preserves_data mode J k s
  · intro mode c s fair enabled
    exact conditional_peek_service_fairness fair enabled
  · intro mode J k s
    exact selected_match_preserves_installed mode J k s

/-- The replay path uses the same settlement cleanup, so the strengthened finite statement holds
    for replay as an immediate corollary (Law 130b's existing `replay_mirrors_play_cleanup`). -/
theorem law130b_replay_multi_channel :
    ∀ (mode : JoinCleanupMode) (J K : JoinKey), K ≠ J → ∀ (s : Space) (c : Chan),
      K ∈ (replayCleanup mode J s).joins c ↔ K ∈ s.joins c := by
  intro mode J K hK s c
  rw [replay_mirrors_play_cleanup]
  exact cleanupJoin_other_joins mode J K hK s c

end JoinCleanup
end Rchain
