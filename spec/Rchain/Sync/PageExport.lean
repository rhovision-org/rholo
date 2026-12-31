import Mathlib.Data.List.Basic
import Mathlib.Tactic

/-!
# Law 134 — a byte-bounded state-export page is lossless and the walk makes progress

**Why this file exists.** A state-sync page is cut by node count (`take`) and, in f1r3node-rust
`master` (`#1334` option (b), `rspace++/src/rspace/history/radix_tree.rs:643-646,675-690`), also by
a byte budget: the exporter stops at a node boundary when the next node would exceed `maxBytes`,
reports `pageTake`, and returns a continuation path the next request resumes from. rholo has only
the count cut (`PAGE_SIZE = 4_000`), and its `traverse_history`
(`rspace/src/state/mod.rs:181-240`) post-processes the walk's two lists with `nodes.pop()` and
re-adds the last history node only when `node_keys` is non-empty — a page that ends in leaves (no
history node) drops its last leaf (the shared port bug f1r3node tracks as `#1335`, fixed only in its
unmerged draft PR `#1474`). rholo's C339 responder byte-cap cuts a prefix but derives the
continuation from `included.last().path`, populated only on the synthetic last-history-node.

**What the model states.** A walk listing is a list of node groups (`NodeGroup`), each a history
node with the leaves that belong to it in walk order — the unit at which the Rust cuts. `cut budget`
is the longest prefix within the budget, always including the first group so page production makes
progress. The theorems say: the page is a prefix, page ++ rest is the whole listing (nothing lost,
nothing duplicated), a page of more than one group is within budget, the remainder is strictly
shorter than the input, iterating the cut emits every group exactly once, and the walk terminates.

**The validation half (134b).** A cut page is a *prefix*, so the importer must validate it with the
page's own node count (`page_take`; `0` means the request's `take`, as f1r3node's
`RSpaceImporterInstance::page_take`). Validating with the request `take` instead rejects every cut
page — the mutant `validateWithRequestTake`, which is what rholo's `validate_state_items` does
today when it passes `chunk_size = PAGE_SIZE`.

**What is not claimed.** That the walk terminates in the Rust for any particular store (that is Law
69 / Law 70's hypothesis), or that the continuation *path encoding* round-trips (that is
`create_last_prefix`'s checked constructor and `sequential_export`'s concern). The model keeps the
continuation as the remainder list; the cursor is the last included group, so the continuation
starts strictly after it.
-/

namespace Rchain

namespace Sync
namespace PageExport

/-- One node the export walk emits: its hash, the bytes of its serialized history node, and the
    leaves (hash, bytes) that belong to it in walk order. The cut unit is the node with its leaves
    — a page cuts only between trie nodes. -/
structure NodeGroup where
  node : Nat
  nodeBytes : Nat
  leaves : List (Nat × Nat)
  deriving DecidableEq, Repr

/-- The bytes a group costs on the page: its serialized node plus its leaves' bytes. -/
def groupBytes (g : NodeGroup) : Nat :=
  g.nodeBytes + (g.leaves.map (fun p => p.2)).sum

/-- The bytes a listing costs. -/
def listingBytes (gs : List NodeGroup) : Nat := (gs.map groupBytes).sum

/-- How many leading groups of `rest` fit in `budget` when `used` bytes are already in the page. -/
def countWithin (budget : Nat) : Nat → List NodeGroup → Nat
  | _, [] => 0
  | used, g :: gs =>
      if used + groupBytes g ≤ budget then 1 + countWithin budget (used + groupBytes g) gs else 0

/-- **The bounded page cut.** The longest prefix of the listing that fits the budget — the first
    group is always included, even if it alone exceeds the budget, so a page is never empty. Returns
    the page and the remainder the continuation starts from. -/
def cut (budget : Nat) : List NodeGroup → List NodeGroup × List NodeGroup
  | [] => ([], [])
  | g :: rest =>
      let n := countWithin budget (groupBytes g) rest
      (g :: rest.take n, rest.drop n)

theorem countWithin_le_length (budget used : Nat) (gs : List NodeGroup) :
    countWithin budget used gs ≤ gs.length := by
  induction gs generalizing used with
  | nil => simp [countWithin]
  | cons g gs ih =>
      simp only [countWithin]
      split_ifs with h
      · simp only [List.length_cons]
        have := ih (used + groupBytes g)
        omega
      · simp

/-- The budget holds whenever the scan took at least one group: the running total never passes
    `budget` on an accepted group. -/
theorem countWithin_fits (budget used : Nat) (gs : List NodeGroup) :
    countWithin budget used gs = 0 ∨
      used + ((gs.take (countWithin budget used gs)).map groupBytes).sum ≤ budget := by
  induction gs generalizing used with
  | nil => left; simp [countWithin]
  | cons g gs ih =>
      simp only [countWithin]
      split_ifs with h
      · rcases ih (used + groupBytes g) with hzero | hfit
        · right
          rw [hzero]
          have htake : (g :: gs).take (1 + 0) = [g] := by simp
          rw [htake]
          simp
          exact h
        · right
          have htake : (g :: gs).take (1 + countWithin budget (used + groupBytes g) gs)
              = g :: gs.take (countWithin budget (used + groupBytes g) gs) := by
            rw [show 1 + countWithin budget (used + groupBytes g) gs
                  = countWithin budget (used + groupBytes g) gs + 1 by omega,
                List.take_succ_cons]
          rw [htake]
          simp only [List.map_cons, List.sum_cons]
          omega
      · left
        rfl

/-- **A cut keeps the stream**: page ++ remainder = the listing — nothing lost, nothing duplicated. -/
theorem cut_keeps_stream (budget : Nat) (gs : List NodeGroup) :
    (cut budget gs).1 ++ (cut budget gs).2 = gs := by
  cases gs with
  | nil => simp [cut]
  | cons g rest =>
      simp only [cut, List.cons_append, List.take_append_drop]

/-- **A page of more than one group is within the budget.** A single group may exceed it alone —
    the first node is always emitted so the walk can make progress. -/
theorem cut_bounded (budget : Nat) (gs : List NodeGroup)
    (hlen : 1 < (cut budget gs).1.length) :
    listingBytes (cut budget gs).1 ≤ budget := by
  cases gs with
  | nil => simp [cut] at hlen
  | cons g rest =>
      simp only [cut] at hlen ⊢
      have hkne : countWithin budget (groupBytes g) rest ≠ 0 := by
        intro h0
        simp [h0] at hlen
      rcases countWithin_fits budget (groupBytes g) rest with hzero | hfit
      · exact absurd hzero hkne
      · have hsum : listingBytes (g :: rest.take (countWithin budget (groupBytes g) rest)) =
            groupBytes g + (List.map groupBytes
              (rest.take (countWithin budget (groupBytes g) rest))).sum := by
          simp [listingBytes]
        rw [hsum]
        exact hfit

/-- **Each page strictly advances the walk**: the remainder is shorter than the input. -/
theorem cut_strictly_advances (budget : Nat) (gs : List NodeGroup) (hne : gs ≠ []) :
    (cut budget gs).2.length < gs.length := by
  cases gs with
  | nil => contradiction
  | cons g rest =>
      simp only [cut]
      have hdrop : (rest.drop (countWithin budget (groupBytes g) rest)).length ≤ rest.length := by
        simp only [List.length_drop]
        exact Nat.sub_le _ _
      simp only [List.length_cons]
      omega

/-- Iterating the cut with a fuel equal to the listing length. -/
def pagesFuel (budget : Nat) : Nat → List NodeGroup → List (List NodeGroup)
  | 0, _ => []
  | _ + 1, [] => []
  | n + 1, gs => (cut budget gs).1 :: pagesFuel budget n (cut budget gs).2

/-- The pages the bounded walk visits, in order. -/
def pages (budget : Nat) (gs : List NodeGroup) : List (List NodeGroup) :=
  pagesFuel budget gs.length gs

theorem pagesFuel_join (budget : Nat) : ∀ (n : Nat) (gs : List NodeGroup),
    gs.length ≤ n → (pagesFuel budget n gs).join = gs := by
  intro n
  induction n with
  | zero =>
      intro gs h
      match gs with
      | [] => simp [pagesFuel]
      | g :: rest => simp at h
  | succ n ih =>
      intro gs h
      match gs with
      | [] => simp [pagesFuel]
      | g :: rest =>
          have hlt := cut_strictly_advances budget (g :: rest) (by simp)
          have hrest : (cut budget (g :: rest)).2.length ≤ n := by
            simp only [List.length_cons] at h hlt
            omega
          have h1 := ih (cut budget (g :: rest)).2 hrest
          have h2 := cut_keeps_stream budget (g :: rest)
          show ((cut budget (g :: rest)).1 :: pagesFuel budget n (cut budget (g :: rest)).2).join
              = g :: rest
          simp only [List.join_cons]
          rw [h1, h2]

/-- **The pages emit each group exactly once**, in walk order: cutting changes page boundaries and
    never the stream. -/
theorem pages_emit_each_node_once (budget : Nat) (gs : List NodeGroup) :
    (pages budget gs).join = gs :=
  pagesFuel_join budget gs.length gs (Nat.le_refl _)

/-- **The walk terminates in at most one page per group.** -/
theorem walk_terminates (budget : Nat) (gs : List NodeGroup) :
    (pages budget gs).length ≤ gs.length := by
  have aux : ∀ (n : Nat) (xs : List NodeGroup), (pagesFuel budget n xs).length ≤ n := by
    intro n
    induction n with
    | zero => intro _; simp [pagesFuel]
    | succ n ih =>
        intro xs
        match xs with
        | [] => simp [pagesFuel]
        | g :: rest =>
            simp only [pagesFuel, List.length_cons]
            have h := ih (cut budget (g :: rest)).2
            omega
  exact aux gs.length gs

/-- **The continuation starts strictly after the last included group**: the page is non-empty, its
    last element is the last included group, and the remainder is the suffix that follows it. -/
theorem cursor_is_last_included (budget : Nat) (gs : List NodeGroup) (hne : gs ≠ []) :
    (cut budget gs).1 ≠ [] ∧
      (cut budget gs).1.getLast? = (gs.take (cut budget gs).1.length).getLast? ∧
      (cut budget gs).2 = gs.drop (cut budget gs).1.length := by
  have hstream := cut_keeps_stream budget gs
  have hpne : (cut budget gs).1 ≠ [] := by
    cases gs with
    | nil => contradiction
    | cons g rest => simp [cut]
  have htake : gs.take (cut budget gs).1.length = (cut budget gs).1 := by
    calc gs.take (cut budget gs).1.length
        = ((cut budget gs).1 ++ (cut budget gs).2).take (cut budget gs).1.length := by rw [hstream]
      _ = (cut budget gs).1 := List.take_left _ _
  refine ⟨hpne, ?_, ?_⟩
  · rw [htake]
  · cases gs with
    | nil => contradiction
    | cons g rest =>
        have hle := countWithin_le_length budget (groupBytes g) rest
        show rest.drop (countWithin budget (groupBytes g) rest) =
          (g :: rest).drop (g :: rest.take (countWithin budget (groupBytes g) rest)).length
        simp only [List.length_cons, List.length_take, Nat.min_eq_left hle]
        rw [List.drop_succ_cons]

/-- **A cut page validates as a prefix and resumption equals the uncut walk.** -/
def effectiveTake (requestTake pageTake : Nat) : Nat :=
  if pageTake = 0 then requestTake else pageTake

def validatePage (requestTake pageTake : Nat) (page walk : List NodeGroup) : Prop :=
  page = walk.take (effectiveTake requestTake pageTake)

/-- Validating with the request's `take` and ignoring the page's own count. -/
def validateWithRequestTake (requestTake : Nat) (page walk : List NodeGroup) : Prop :=
  page = walk.take requestTake

/-- **The mutant's reachable state**: a cut page is validated with the request's `take` (ignoring
    the page's own count) and the check fails — the current Rust `process_store_items`, which
    passes `PAGE_SIZE` as `chunk_size`. -/
def validateWithRequestTakeRejectsCutPage : Prop :=
  ∃ (budget requestTake : Nat) (gs : List NodeGroup),
    (cut budget gs).1 ≠ [] ∧ ¬ validateWithRequestTake requestTake (cut budget gs).1 gs

def law134b_statement : Prop :=
  (∀ (budget requestTake : Nat) (gs : List NodeGroup),
    (cut budget gs).1 ≠ [] →
      validatePage requestTake (cut budget gs).1.length (cut budget gs).1 gs) ∧
  (∀ (budget : Nat) (gs : List NodeGroup),
    (pages budget gs).join = gs)

theorem law134b : law134b_statement := by
  refine ⟨?_, ?_⟩
  · intro budget requestTake gs hne
    unfold validatePage effectiveTake
    have hlen : (cut budget gs).1.length ≠ 0 := by
      intro h0
      exact hne (List.length_eq_zero.mp h0)
    simp only [hlen, if_false]
    have hstream := cut_keeps_stream budget gs
    calc (cut budget gs).1
        = ((cut budget gs).1 ++ (cut budget gs).2).take (cut budget gs).1.length :=
            (List.take_left _ _).symm
      _ = gs.take (cut budget gs).1.length := by rw [hstream]
  · intro budget gs
    exact pages_emit_each_node_once budget gs

/-- **Law 134a's proposition.** -/
def law134a_statement : Prop :=
  (∀ (budget : Nat) (gs : List NodeGroup), (cut budget gs).1 ++ (cut budget gs).2 = gs) ∧
  (∀ (budget : Nat) (gs : List NodeGroup), gs ≠ [] →
      (cut budget gs).2.length < gs.length) ∧
  (∀ (budget : Nat) (gs : List NodeGroup), 1 < (cut budget gs).1.length →
      listingBytes (cut budget gs).1 ≤ budget) ∧
  (∀ (budget : Nat) (gs : List NodeGroup), (pages budget gs).join = gs) ∧
  (∀ (budget : Nat) (gs : List NodeGroup), (pages budget gs).length ≤ gs.length)

/-- **Law 134a — the bounded page cut is lossless and progresses.** -/
theorem law134a : law134a_statement :=
  ⟨cut_keeps_stream, cut_strictly_advances, cut_bounded, pages_emit_each_node_once, walk_terminates⟩

/-! ## The mutant: the old `traverse_history` post-processing -/

/-- One entry of the walk's two output lists: the leaf hashes (`leaf_values`) or the history-node
    hashes (`node_keys`) the unbounded `sequential_export` walk produced. -/
structure Entry where
  hash : Nat
  deriving DecidableEq, Repr

/-- The Rust's `traverse_history` post-processing as written
    (`rspace/src/state/mod.rs:207-230`): `construct_nodes` = leaves ++ nodes, then `nodes.pop()`,
    then re-add the last history node only when `node_keys` is non-empty. -/
def staleTraverse (leaves nodes : List Entry) : List Entry :=
  let combined := leaves ++ nodes
  let popped := combined.dropLast
  match nodes.getLast? with
  | some last => popped ++ [last]
  | none => popped

/-- **The mutant**: a leaf-only page (no history node) loses its last leaf under the old
    construction. -/
def staleTraversalLosesTheLastLeaf : Prop :=
  ∃ (l₁ l₂ : Entry), staleTraverse [l₁, l₂] [] = [l₁]

/-- **The falsifier**: the old construction drops the last leaf of a page with no history node —
    the `#1335` shape. -/
theorem law134a_falsifier : staleTraversalLosesTheLastLeaf :=
  ⟨⟨1⟩, ⟨2⟩, by decide⟩

/-- Concrete walks for the 134b falsifier: three groups of four bytes each. -/
def g₁ : NodeGroup := ⟨1, 4, []⟩
def g₂ : NodeGroup := ⟨2, 4, []⟩
def g₃ : NodeGroup := ⟨3, 4, []⟩

/-- **The falsifier**: validating a cut page with the request's `take` rejects it, while the
    page's own count accepts it. -/
theorem law134b_falsifier :
    validateWithRequestTakeRejectsCutPage ∧
      validatePage 3 (cut 10 [g₁, g₂, g₃]).1.length (cut 10 [g₁, g₂, g₃]).1 [g₁, g₂, g₃] := by
  constructor
  · exact ⟨10, 3, [g₁, g₂, g₃], by decide, by unfold validateWithRequestTake; decide⟩
  · unfold validatePage effectiveTake; decide

end PageExport
end Sync

end Rchain
