import Mathlib.Tactic

/-!
# Law 137 — weak references: a WeakMap entry is held by the state, and the sweep is deterministic

**Why this file exists.** Issue #812 asks for weak references for compilers of dynamic languages:
js2rho compiles JavaScript, Smalltalk and Newspeak to Rholang. Rholang has no way to refer to a
name without holding it; js2rho today compiles `new WeakMap()` as a strong map (`docs/subset.md`:
"a cell holding a Rholang map"), so a cache or an observer registry keeps its keys alive in the
tuple space for ever (`rspace/src/native_store.rs`: "there is no genesis content and no garbage
collection").

This law bounds what a weak map may do, so that clearing can be a pure function of the committed
state — no memory collector, no timer:

* **137a — held survives, unheld goes, and the closure is ephemeron.** A key is *held* when it
  occurs in a stored term of the strong state, or in the value of an entry whose key is already
  held (`Reach`, an inductive least fixed point). A sweep keeps exactly the entries whose keys are
  held. A key that occurs nowhere else — even when its own value mentions it — is not held.
* **137b — the sweep is a pure, idempotent function of the state.** It touches only the weak
  table, never the strong state; it never changes which names are held; a second sweep is the
  identity; and a key that is held reads the same value before and after the sweep.
* **137c — the bound on observation.** After a sweep no stored term names an unheld key, so no
  state-resident program can supply it to a keyed read; the interface has only keyed operations
  plus `collect` (no listing). The residual observer is an off-chain holder of the key bytes or a
  later deploy that carries the key — stated, not proved away.

The model keeps the state abstract: a stored term is its set of mentioned names, which is the
only thing the sweep reads of a term (the Rust `names_of` scan is the bridge). A table is a list
of `(key, value names)` rows. Nothing here re-proves the tuple-space trie (Law 10) or the gas
charge (`Costs::native_store_cost`, C301).
-/

namespace Rchain
namespace Weak

/-- A name identity (in the Rust, the 32-byte `GPrivate` id). -/
abbrev Name := Nat

/-- The names a stored term mentions — the only thing the sweep reads of a term. -/
abbrev Names := Finset Name

/-- The strong state: one member per stored term (datum, pattern, continuation body, and every
    native leaf that carries a `Par` or name bytes), abstracted to the names it mentions. The weak
    table's own leaves are **not** members. -/
abbrev Strong := Finset Names

/-- The weak table: `(key, names of the value)` rows. A map sets one value per key; `set`
    replaces the row, and the sweep is defined for any list. -/
abbrev Table := List (Name × Names)

/-- `Reach S W n` — `n` is **held**: it occurs in a stored term of the strong state, or in the
    value of an entry whose key is held. An inductive least fixed point, so an inductive proof is
    the least-fixed-point argument: nothing is held that these two rules do not derive. -/
inductive Reach (S : Strong) (W : Table) : Name → Prop where
  | ofStrong {n : Name} {t : Names} : t ∈ S → n ∈ t → Reach S W n
  | ofValue {k : Name} {v : Names} {n : Name} :
      (k, v) ∈ W → Reach S W k → n ∈ v → Reach S W n

/-- The sweep: keep every entry whose key is held, drop the rest. Noncomputable only because
    reachability is the inductive closure; the Rust computes the same set by a bounded iteration
    (`rholang/src/weak_sweep.rs`, `reach` is reached in at most `|W|` steps). -/
noncomputable def sweep (S : Strong) (W : Table) : Table :=
  W.filter (fun p => @decide (Reach S W p.1) (Classical.propDecidable _))

/-- The whole-state step: the strong state is passed through untouched and the table is swept. -/
noncomputable def sweepState (S : Strong) (W : Table) : Strong × Table := (S, sweep S W)

/-- A keyed read of the table: the value of one key, if the table has a row for it. This is the
    only query shape the interface offers; there is no operation that returns the key set. -/
def get : Table → Name → Option Names
  | [], _ => none
  | (k, v) :: rest, k' => if k = k' then some v else get rest k'

theorem mem_sweep_iff (S : Strong) (W : Table) (p : Name × Names) :
    p ∈ sweep S W ↔ p ∈ W ∧ Reach S W p.1 := by
  simp [sweep]

/-- An entry whose key is held survives every sweep. -/
theorem held_survives (S : Strong) (W : Table) (k : Name) (v : Names)
    (hk : Reach S W k) (hm : (k, v) ∈ W) : (k, v) ∈ sweep S W :=
  (mem_sweep_iff S W (k, v)).2 ⟨hm, hk⟩

/-- An entry whose key occurs nowhere held is dropped by the sweep. -/
theorem unheld_dropped (S : Strong) (W : Table) (k : Name) (v : Names)
    (hk : ¬ Reach S W k) (_hm : (k, v) ∈ W) : (k, v) ∉ sweep S W := by
  intro h
  exact hk ((mem_sweep_iff S W (k, v)).1 h).2

/-- A value of a held key is held (the ephemeron closure direction). -/
theorem value_of_held_key_is_held (S : Strong) (W : Table) (k : Name) (v : Names) (n : Name)
    (hm : (k, v) ∈ W) (hk : Reach S W k) (hn : n ∈ v) : Reach S W n :=
  Reach.ofValue hm hk hn

/-- The sweep's table is a subset of the table it swept. -/
theorem sweep_subset (S : Strong) (W : Table) (p : Name × Names) :
    p ∈ sweep S W → p ∈ W := fun h => ((mem_sweep_iff S W p).1 h).1

/-- One direction of "a sweep never changes reachability": anything still held after the sweep was
    held before it. -/
theorem reach_sweep_down (S : Strong) (W : Table) (n : Name) :
    Reach S (sweep S W) n → Reach S W n := by
  intro h
  induction h with
  | ofStrong ht hn => exact Reach.ofStrong ht hn
  | ofValue hm _hk hn ih => exact Reach.ofValue (sweep_subset S W _ hm) ih hn

/-- The other direction: a held key's entry survives, so its value keeps being held. -/
theorem reach_sweep_up (S : Strong) (W : Table) (n : Name) :
    Reach S W n → Reach S (sweep S W) n := by
  intro h
  induction h with
  | ofStrong ht hn => exact Reach.ofStrong ht hn
  | ofValue hm _hk hn ih =>
      exact Reach.ofValue (held_survives S W _ _ (reach_sweep_down S W _ ih) hm) ih hn

/-- **A sweep never changes which names are held.** If it did, a sweep could make another held
    key's entry unheld, and two sweeps would not agree. -/
theorem reach_sweep_eq (S : Strong) (W : Table) (n : Name) :
    Reach S (sweep S W) n ↔ Reach S W n :=
  ⟨reach_sweep_down S W n, reach_sweep_up S W n⟩

/-- **A sweep is idempotent**: sweeping a swept table changes nothing. -/
theorem sweep_idempotent (S : Strong) (W : Table) : sweep S (sweep S W) = sweep S W := by
  classical
  unfold sweep
  rw [List.filter_eq_self]
  intro p hp
  have hmem : p ∈ W ∧ Reach S W p.1 := (mem_sweep_iff S W p).1 hp
  exact decide_eq_true ((reach_sweep_eq S W p.1).2 hmem.2)

/-- **The sweep never touches the strong state.** The strong component of the whole-state step is
    the state that went in, so no datum, continuation, pattern or native leaf changes. -/
theorem sweep_touches_only_weak (S : Strong) (W : Table) : (sweepState S W).1 = S := rfl

/-- A keyed read over a filtered table is a keyed read over the table, when the filter keeps every
    row with the key searched for. -/
private theorem get_filter_keep (q : (Name × Names) → Bool) (k : Name) (l : Table)
    (h : ∀ r ∈ l, r.1 = k → q r = true) :
    get (l.filter q) k = get l k := by
  induction l with
  | nil => rfl
  | cons p rest ih =>
      have ih' : get (rest.filter q) k = get rest k :=
        ih (fun r hr => h r (by simp [hr]))
      by_cases hk : p.1 = k
      · have hq : q p = true := h p (by simp) hk
        rw [List.filter_cons_of_pos hq]
        simp [get, hk]
      · cases hqp : q p with
        | true =>
            rw [List.filter_cons_of_pos hqp]
            simp only [get, hk, if_false]
            exact ih'
        | false =>
            rw [List.filter_cons_of_neg (by simp [hqp])]
            simp only [get, hk, if_false]
            exact ih'

/-- **A holder of a key reads the same value before and after a sweep.** The sweep is invisible to
    any program that can name the key. -/
theorem holder_read_unchanged (S : Strong) (W : Table) (k : Name) (hk : Reach S W k) :
    get (sweep S W) k = get W k := by
  classical
  unfold sweep
  exact get_filter_keep (fun p => decide (Reach S W p.1)) k W (by
    intro p _ hp
    show decide (Reach S W p.1) = true
    rw [hp]
    exact decide_eq_true hk)

/-- **An unheld key is named by no stored term.** After the sweep, no state-resident program can
    even mention the key — the only observers left are an off-chain holder of the key bytes or a
    later deploy that carries the key. -/
theorem unheld_key_unnameable (S : Strong) (W : Table) (k : Name) (h : ¬ Reach S W k) :
    ∀ t ∈ S, k ∉ t := by
  intro t ht hk
  exact h (Reach.ofStrong ht hk)

/-- No name is held when the strong state holds no terms — the closure is empty without a strong
    occurrence (so a weak entry cannot bootstrap its own key). -/
theorem not_reach_empty_strong (W : Table) (n : Name) : ¬ Reach (∅ : Strong) W n := by
  intro h
  induction h with
  | ofStrong ht _ => exact Finset.not_mem_empty _ ht
  | ofValue _ _ _ ih => exact ih

/-- **The ephemeron case: a value mentioning its own key does not hold the key.** With the key
    occurring nowhere in the strong state, the entry is dropped although `k ∈ {k}`. -/
theorem weak_key_alone_is_not_held (k : Name) :
    ¬ Reach ({(∅ : Names)} : Strong) [(k, {k})] k := by
  intro h
  refine Reach.rec (motive := fun _ _ => False) ?_ ?_ h
  · intro n t ht hn
    rw [Finset.mem_singleton] at ht
    subst ht
    exact Finset.not_mem_empty n hn
  · intro _k _v _n _hm _hk _hn ih
    exact ih

/-- **The status-quo mutant: a WeakMap compiled as a strong map never clears.** This is the rule
    js2rho applies today (`docs/subset.md`: "a cell holding a Rholang map"). -/
def strongMap (_S : Strong) (W : Table) : Table := W

/-- The mutant's bad outcome: an entry whose key occurs nowhere in the strong state is kept by
    the never-clearing sweep. -/
def strongMapKeepsAnUnheldEntry : Prop :=
  ((0 : Name), ({0} : Names)) ∈ strongMap ({(∅ : Names)} : Strong) [((0 : Name), ({0} : Names))]

/-- **Falsifier (137a):** the never-clearing rule keeps the unheld entry, while the lawful sweep on
    the same state drops it (`weak_key_alone_is_not_held`). -/
theorem law137a_falsifier : strongMapKeepsAnUnheldEntry ∧
    ((0 : Name), ({0} : Names)) ∉ sweep ({(∅ : Names)} : Strong) [((0 : Name), ({0} : Names))] := by
  constructor
  · simp [strongMapKeepsAnUnheldEntry, strongMap]
  · exact unheld_dropped ({(∅ : Names)} : Strong) [((0 : Name), ({0} : Names))] 0 ({0} : Names)
      (weak_key_alone_is_not_held 0) (by simp)

/-- **The second mutant: a sweep that clears everything, held or not.** -/
def dropAll (_S : Strong) (_W : Table) : Table := []

/-- The second mutant's bad outcome: a held key's entry is lost by the drop-everything sweep. -/
def dropAllLosesAHeldKey : Prop :=
  ((0 : Name), ({0} : Names)) ∉ dropAll ({({0} : Names)} : Strong) [((0 : Name), ({0} : Names))]

/-- The falsifier of the second mutant: drop-everything loses a held key, while the lawful sweep on
    the same state keeps it. -/
theorem law137a_falsifier_dropAll : dropAllLosesAHeldKey ∧
    ((0 : Name), ({0} : Names)) ∈ sweep ({({0} : Names)} : Strong) [((0 : Name), ({0} : Names))] := by
  constructor
  · simp [dropAllLosesAHeldKey, dropAll]
  · refine held_survives ({({0} : Names)} : Strong) [((0 : Name), ({0} : Names))] 0 ({0} : Names)
      ?_ (by simp)
    exact Reach.ofStrong (t := ({0} : Names)) (by simp) (by simp)

/-- **The 137b mutant: a reach that ignores the ephemeron closure.** It keeps only keys that occur
    in the strong state itself, so an entry whose key is held only through another held entry's
    value is dropped — and the reachable set changes under the sweep. -/
def strongNames (S : Strong) : Finset Name := S.biUnion id

def shallowSweep (S : Strong) (W : Table) : Table :=
  W.filter (fun p => decide (p.1 ∈ strongNames S))

/-- The state the 137b mutant is witnessed on: the strong term `{0}` and two entries — `0 ↦ {1}`
    and `1 ↦ {2}`. Key 1 is held through the value of the held key 0. -/
def shallowStrong : Strong := {({0} : Names)}

def shallowTable : Table := [((0 : Name), ({1} : Names)), ((1 : Name), ({2} : Names))]

/-- The 137b mutant's bad outcome: the shallow sweep drops an entry whose key *is* held (through the
    value of a held key), so reachability is not preserved. -/
def shallowSweepDropsAHeldKey : Prop :=
  ((1 : Name), ({2} : Names)) ∈ shallowTable ∧
  Reach shallowStrong shallowTable 1 ∧
  ((1 : Name), ({2} : Names)) ∉ shallowSweep shallowStrong shallowTable

/-- **Falsifier (137b):** the shallow sweep drops a key that is held through a held entry's value,
    while the lawful sweep keeps it (`reach_sweep_eq`). -/
theorem law137b_falsifier : shallowSweepDropsAHeldKey := by
  refine ⟨by simp [shallowTable], ?_, by simp [shallowSweep, strongNames, shallowStrong, shallowTable]⟩
  exact Reach.ofValue (k := 0) (v := ({1} : Names)) (n := 1) (by simp [shallowTable])
    (Reach.ofStrong (n := 0) (t := ({0} : Names)) (by simp [shallowStrong]) (by simp)) (by simp)

/-- **The 137c mutant: a reach that ignores the strong state** (values only), so a key a stored term
    mentions is treated as unheld. -/
inductive WeakReach (S : Strong) (W : Table) : Name → Prop where
  | ofValue {k : Name} {v : Names} {n : Name} :
      (k, v) ∈ W → WeakReach S W k → n ∈ v → WeakReach S W n

theorem not_weakReach (S : Strong) (W : Table) (n : Name) : ¬ WeakReach S W n := by
  intro h
  refine WeakReach.rec (motive := fun _ _ => False) ?_ h
  intro _k _v _n _hm _hk _hn ih
  exact ih

/-- The 137c mutant's bad outcome: a stored term mentions `k`, and the mutant rule calls `k`
    unheld — so a key a state-resident program can name would be swept. -/
def valueOnlyReachMarksAHeldKeyUnheld : Prop :=
  ∃ (S : Strong) (W : Table) (k : Name) (t : Names),
    t ∈ S ∧ k ∈ t ∧ ¬ WeakReach S W k

/-- **Falsifier (137c):** the value-only reach marks a key that a stored term mentions as unheld;
    the lawful reach holds it (`Reach.ofStrong`), which is `unheld_key_unnameable`. -/
theorem law137c_falsifier : valueOnlyReachMarksAHeldKeyUnheld :=
  ⟨{({0} : Names)}, [], 0, ({0} : Names), by simp, by simp, not_weakReach _ _ _⟩

/-- **Law 137a's proposition.** A held key's entry survives; an unheld key's entry is dropped; and
    the value of a held key is held (the ephemeron closure). -/
def law137a_statement : Prop :=
  (∀ (S : Strong) (W : Table) (k : Name) (v : Names),
    Reach S W k → (k, v) ∈ W → (k, v) ∈ sweep S W) ∧
  (∀ (S : Strong) (W : Table) (k : Name) (v : Names),
    ¬ Reach S W k → (k, v) ∈ W → (k, v) ∉ sweep S W) ∧
  (∀ (S : Strong) (W : Table) (k : Name) (v : Names) (n : Name),
    (k, v) ∈ W → Reach S W k → n ∈ v → Reach S W n)

/-- **Law 137a — held survives, unheld goes; the closure is ephemeron.** -/
theorem law137a : law137a_statement :=
  ⟨held_survives, unheld_dropped, value_of_held_key_is_held⟩

/-- **Law 137b's proposition.** A sweep never changes reachability; a sweep is idempotent; it
    leaves the strong state untouched; and a held key reads the same value after it. -/
def law137b_statement : Prop :=
  (∀ (S : Strong) (W : Table) (n : Name), Reach S (sweep S W) n ↔ Reach S W n) ∧
  (∀ (S : Strong) (W : Table), sweep S (sweep S W) = sweep S W) ∧
  (∀ (S : Strong) (W : Table), (sweepState S W).1 = S) ∧
  (∀ (S : Strong) (W : Table) (k : Name), Reach S W k → get (sweep S W) k = get W k)

/-- **Law 137b — the sweep is a pure, idempotent function of the state that changes only the weak
    table.** -/
theorem law137b : law137b_statement :=
  ⟨reach_sweep_eq, sweep_idempotent, sweep_touches_only_weak, holder_read_unchanged⟩

/-- **Law 137c's proposition.** A key that is not held occurs in no stored term of the strong
    state. -/
def law137c_statement : Prop :=
  ∀ (S : Strong) (W : Table) (k : Name), ¬ Reach S W k → ∀ t ∈ S, k ∉ t

/-- **Law 137c — the bound on observation.** After a sweep no stored term names an unheld key, so
    no state-resident program can supply it to a keyed read (the interface has only keyed
    operations plus `collect`, and no listing). -/
theorem law137c : law137c_statement := unheld_key_unnameable

end Weak
end Rchain
