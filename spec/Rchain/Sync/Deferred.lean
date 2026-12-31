import Mathlib.Data.List.Basic
import Mathlib.Tactic

/-!
# Law 135 — an oversized state value is deferred as validated parts and imported only when whole

**Why this file exists.** f1r3node-rust `master` (`#1503`, `#1506`;
`rspace++/src/rspace/state/exporters/rspace_exporter_items.rs`,
`casper/src/rust/engine/deferred_values.rs`) lets a state-export page stay within its byte budget
by **deferring** data items that would exceed it and serving each deferred value in bounded parts.
The requester buffers parts only in offset order, validates the reassembled bytes against the
leaf key and kind before importing them, and holds the page until every deferred value is present.
rholo has no deferred-value mechanism: a page that a single oversized value overflows cannot be
served (its responder drops or truncates and the requester's `validate_state_items` rejects a
short page), so a state with one large value can make LFS sync unfinishable.

**What the model states.**
* **135a — deferral is a lossless partition.** `defer` keeps data items while the page fits the
  budget and records each removed item's key in the deferred list: kept is a subset of the input,
  every input item is kept or its key is deferred, kept keys and deferred keys are disjoint (for a
  key-distinct input), and a non-empty kept list fits the budget with the history bytes.
* **135b — reassembly and import.** `receive` mirrors `ValueFetch::receive`: a part is accepted only
  when its key is the head deferred key, its offset equals the bytes already buffered, its size is
  consistent and positive, it fits inside the claimed size and it is non-empty; anything else is
  ignored without changing the state. A value is imported (`.complete`) only when the buffer
  reaches the claimed size **and** the validation predicate accepts the bytes. `split` splits a
  value into consecutive parts, and feeding the split parts to the fetch state reassembles the
  value exactly.

**What is not claimed.** The model's validation predicate `valid` is the hash/kind check
(`validate_data_item` in the Rust); the model takes it as a parameter rather than re-proving the
Blake2b256 content addressing (Law 10). The bounded no-progress deadline is Law 131a's vocabulary
and is cited in the row's note, not re-modelled here.
-/

namespace Rchain

namespace Sync
namespace Deferred

/-- A channel/leaf key (the Blake2b256 leaf hash in the Rust). -/
abbrev Key := Nat

/-- Bytes, modelled as a list of bytes. -/
abbrev Bytes := List Nat

/-- One data item on a page: its leaf key and the bytes of its value. -/
structure Item where
  key : Key
  bytes : Nat
  deriving DecidableEq, Repr

/-- The byte cost of a data item. -/
def itemBytes (it : Item) : Nat := it.bytes

/-- The byte cost of a list of data items. -/
def itemsBytes (xs : List Item) : Nat := (xs.map itemBytes).sum

/-! ## 135a — deferral is a lossless partition of the page -/

/-- `defer budget historyBytes data` walks `data`, keeping an item when it fits the page budget
    with what is already kept and otherwise recording its key in the deferred list. History items
    are never deferred (they are not an argument here). The Rust removes the largest items first
    (`defer_large_values`); any partition with these invariants is sound and the Rust's choice is
    one such. -/
def defer (budget historyBytes : Nat) : List Item → List Item × List Key
  | [] => ([], [])
  | d :: ds =>
      if historyBytes + d.bytes + itemsBytes (defer budget historyBytes ds).1 ≤ budget then
        (d :: (defer budget historyBytes ds).1, (defer budget historyBytes ds).2)
      else
        ((defer budget historyBytes ds).1, d.key :: (defer budget historyBytes ds).2)

theorem defer_subset_kept (budget historyBytes : Nat) :
    ∀ (data : List Item) (x : Item), x ∈ (defer budget historyBytes data).1 → x ∈ data := by
  intro data
  induction data with
  | nil => intro x hx; simp [defer] at hx
  | cons d ds ih =>
      intro x hx
      by_cases h : historyBytes + d.bytes + itemsBytes (defer budget historyBytes ds).1 ≤ budget
      · simp only [defer, h, if_true] at hx
        rcases List.mem_cons.mp hx with rfl | hmem
        · exact List.mem_cons_self _ _
        · exact List.mem_cons_of_mem d (ih x hmem)
      · simp only [defer, h, if_false] at hx
        exact List.mem_cons_of_mem d (ih x hx)

theorem defer_covered (budget historyBytes : Nat) :
    ∀ (data : List Item) (x : Item), x ∈ data →
      x ∈ (defer budget historyBytes data).1 ∨ x.key ∈ (defer budget historyBytes data).2 := by
  intro data
  induction data with
  | nil => intro x hx; simp at hx
  | cons d ds ih =>
      intro x hx
      by_cases h : historyBytes + d.bytes + itemsBytes (defer budget historyBytes ds).1 ≤ budget
      · simp only [defer, h, if_true]
        rcases List.mem_cons.mp hx with rfl | hmem
        · left; exact List.mem_cons_self _ _
        · rcases ih x hmem with hk | hd
          · left; exact List.mem_cons_of_mem d hk
          · right; exact hd
      · simp only [defer, h, if_false]
        rcases List.mem_cons.mp hx with rfl | hmem
        · right; exact List.mem_cons_self _ _
        · rcases ih x hmem with hk | hd
          · left; exact hk
          · right; exact List.mem_cons_of_mem d.key hd

theorem defer_deferred_is_key (budget historyBytes : Nat) :
    ∀ (data : List Item) (k : Key), k ∈ (defer budget historyBytes data).2 →
      ∃ x ∈ data, x.key = k := by
  intro data
  induction data with
  | nil => intro k hk; simp [defer] at hk
  | cons d ds ih =>
      intro k hk
      by_cases h : historyBytes + d.bytes + itemsBytes (defer budget historyBytes ds).1 ≤ budget
      · simp only [defer, h, if_true] at hk
        obtain ⟨x, hx, hkx⟩ := ih k hk
        exact ⟨x, List.mem_cons_of_mem d hx, hkx⟩
      · simp only [defer, h, if_false] at hk
        rcases List.mem_cons.mp hk with rfl | hmem
        · exact ⟨d, List.mem_cons_self _ _, rfl⟩
        · obtain ⟨x, hx, hkx⟩ := ih k hmem
          exact ⟨x, List.mem_cons_of_mem d hx, hkx⟩

/-- The keys of a page's data items are distinct — the shape a keyed page has (one leaf per key).
    Stated as the hypothesis of disjointness so duplicate inputs are not over-claimed. -/
def KeyedDistinct (data : List Item) : Prop := (data.map Item.key).Nodup

theorem defer_disjoint (budget historyBytes : Nat) :
    ∀ (data : List Item), KeyedDistinct data →
      ∀ x ∈ (defer budget historyBytes data).1, x.key ∉ (defer budget historyBytes data).2 := by
  intro data
  induction data with
  | nil => intro _ x hx; simp [defer] at hx
  | cons d ds ih =>
      intro hnd x hx
      have hnd' : KeyedDistinct ds := by
        unfold KeyedDistinct at hnd ⊢
        simp only [List.map_cons] at hnd
        exact (List.nodup_cons.mp hnd).2
      have hdnot : d.key ∉ ds.map Item.key := by
        unfold KeyedDistinct at hnd
        simp only [List.map_cons] at hnd
        exact (List.nodup_cons.mp hnd).1
      by_cases h : historyBytes + d.bytes + itemsBytes (defer budget historyBytes ds).1 ≤ budget
      · simp only [defer, h, if_true] at hx ⊢
        rcases List.mem_cons.mp hx with rfl | hmem
        · intro hdefer
          obtain ⟨y, hy, hyk⟩ := defer_deferred_is_key budget historyBytes ds x.key hdefer
          have hykey : x.key ∈ ds.map Item.key := List.mem_map.mpr ⟨y, hy, hyk⟩
          exact hdnot hykey
        · exact ih hnd' x hmem
      · simp only [defer, h, if_false] at hx ⊢
        intro hdefer
        rcases List.mem_cons.mp hdefer with hk | hmem'
        · have hxds : x ∈ ds := defer_subset_kept budget historyBytes ds x hx
          have hkey : x.key ∈ ds.map Item.key := List.mem_map.mpr ⟨x, hxds, rfl⟩
          rw [hk] at hkey
          exact hdnot hkey
        · exact ih hnd' x hx hmem'

theorem defer_page_bounded (budget historyBytes : Nat) :
    ∀ (data : List Item), (defer budget historyBytes data).1 ≠ [] →
      historyBytes + itemsBytes (defer budget historyBytes data).1 ≤ budget := by
  intro data
  induction data with
  | nil => intro h; simp [defer] at h
  | cons d ds ih =>
      intro hne
      by_cases h : historyBytes + d.bytes + itemsBytes (defer budget historyBytes ds).1 ≤ budget
      · simp only [defer, h, if_true]
        have hsum : itemsBytes (d :: (defer budget historyBytes ds).1) =
            d.bytes + itemsBytes (defer budget historyBytes ds).1 := by
          simp [itemsBytes, itemBytes]
        rw [hsum]
        omega
      · simp only [defer, h, if_false] at hne ⊢
        exact ih hne

/-- **A deferral is a partition**: kept is a subset of the page's data, every data item is kept or
    its key is deferred, and a non-empty kept list fits the budget. -/
theorem defer_is_a_partition (budget historyBytes : Nat) (data : List Item) :
    (∀ x ∈ (defer budget historyBytes data).1, x ∈ data) ∧
    (∀ x ∈ data, x ∈ (defer budget historyBytes data).1 ∨
      x.key ∈ (defer budget historyBytes data).2) ∧
    (KeyedDistinct data →
      ∀ x ∈ (defer budget historyBytes data).1,
        x.key ∉ (defer budget historyBytes data).2) ∧
    ((defer budget historyBytes data).1 ≠ [] →
      historyBytes + itemsBytes (defer budget historyBytes data).1 ≤ budget) :=
  ⟨defer_subset_kept budget historyBytes data, defer_covered budget historyBytes data,
    defer_disjoint budget historyBytes data, defer_page_bounded budget historyBytes data⟩

/-- **Law 135a's proposition.** -/
def law135a_statement : Prop :=
  ∀ (budget historyBytes : Nat) (data : List Item),
    (∀ x ∈ (defer budget historyBytes data).1, x ∈ data) ∧
    (∀ x ∈ data, x ∈ (defer budget historyBytes data).1 ∨
      x.key ∈ (defer budget historyBytes data).2) ∧
    (KeyedDistinct data →
      ∀ x ∈ (defer budget historyBytes data).1,
        x.key ∉ (defer budget historyBytes data).2) ∧
    ((defer budget historyBytes data).1 ≠ [] →
      historyBytes + itemsBytes (defer budget historyBytes data).1 ≤ budget)

/-- **Law 135a — deferral is a lossless partition.** -/
theorem law135a : law135a_statement :=
  fun budget historyBytes data => defer_is_a_partition budget historyBytes data

/-- The mutant rule: drop an over-budget data item **without recording its key** in the deferred
    list. -/
def deferDrops (budget historyBytes : Nat) : List Item → List Item × List Key
  | [] => ([], [])
  | d :: ds =>
      if historyBytes + d.bytes + itemsBytes (deferDrops budget historyBytes ds).1 ≤ budget then
        (d :: (deferDrops budget historyBytes ds).1, (deferDrops budget historyBytes ds).2)
      else
        ((deferDrops budget historyBytes ds).1, (deferDrops budget historyBytes ds).2)

/-- **The mutant's reached state**: a data item is neither kept nor its key deferred. -/
def deferDropsKey : Prop :=
  ∃ (data : List Item) (d : Item), d ∈ data ∧
    d ∉ (deferDrops 0 0 data).1 ∧ d.key ∉ (deferDrops 0 0 data).2

/-- **The falsifier for 135a**: the mutant drops a value silently; the law's partition rules it
    out on the same input. -/
theorem law135a_falsifier : deferDropsKey :=
  ⟨[⟨1, 4⟩], ⟨1, 4⟩, by simp, by simp [deferDrops], by simp [deferDrops]⟩

/-! ## 135b — parts are reassembled in offset order and validated before import -/

/-- `MAX_VALUE_BYTES = u32::MAX` in f1r3node `deferred_values.rs`. -/
def MAX_VALUE_BYTES : Nat := 4294967295

/-- One part of a deferred value: its leaf key, the offset it starts at, its bytes, and the full
    value size the sender claims. -/
structure Part where
  key : Key
  offset : Nat
  content : Bytes
  size : Nat
  deriving DecidableEq, Repr

/-- The fetch state: the queue of deferred keys (the head is being fetched), the bytes accumulated
    so far, the claimed size (once a part has been accepted), and the furthest offset reached. -/
structure FetchState where
  pending : List Key
  buffer : Bytes
  size : Option Nat
  furthest : Nat
  deriving DecidableEq, Repr

/-- The state after one complete value: no pending keys, empty buffer. -/
def emptyState : FetchState :=
  { pending := [], buffer := [], size := none, furthest := 0 }

/-- The fetch outcome, mirroring `PartOutcome` in `deferred_values.rs`. -/
inductive Outcome where
  | ignored (s : FetchState)
  | repeated (s : FetchState)
  | advanced (s : FetchState)
  | complete (s : FetchState)
  deriving DecidableEq

/-- A part fits the current head of the queue: right key, offset equal to the bytes already
    buffered, non-empty, claimed size consistent with the one already fixed and positive, and the
    part ends inside that size. -/
abbrev fits (s : FetchState) (k : Key) (p : Part) : Prop :=
  p.key = k ∧ p.offset = s.buffer.length ∧ p.content ≠ [] ∧
    p.size = s.size.getD p.size ∧ s.size.getD p.size ≠ 0 ∧
      s.buffer.length + p.content.length ≤ s.size.getD p.size

/-- One part offered to the fetch, mirroring `ValueFetch::receive`. `valid key bytes` is the
    hash-and-kind check (`validate_data_item`); a value is imported only when it returns true. -/
def receive (valid : Key → Bytes → Bool) (s : FetchState) (p : Part) : Outcome :=
  match s.pending with
  | [] => .ignored s
  | k :: ks =>
      if fits s k p then
        let size := s.size.getD p.size
        let buf := s.buffer ++ p.content
        if buf.length < size then
          (if buf.length > s.furthest then Outcome.advanced else Outcome.repeated)
            { pending := k :: ks, buffer := buf, size := some size,
              furthest := max buf.length s.furthest }
        else
          if valid k buf then
            match ks with
            | [] => .complete emptyState
            | _ :: ks' => .advanced { pending := ks', buffer := [], size := none, furthest := 0 }
          else
            .repeated { pending := k :: ks, buffer := [], size := none, furthest := s.furthest }
      else .ignored s

theorem ignored_part_does_not_advance (valid : Key → Bytes → Bool) (s s' : FetchState) (p : Part)
    (h : receive valid s p = .ignored s') : s' = s := by
  rcases s with ⟨pend, buf, sz, fur⟩
  cases pend with
  | nil =>
      simp only [receive] at h
      exact (Outcome.ignored.inj h).symm
  | cons k ks =>
      simp only [receive] at h
      by_cases hf : fits ⟨k :: ks, buf, sz, fur⟩ k p
      · rw [if_pos hf] at h
        by_cases h1 : (buf ++ p.content).length < sz.getD p.size
        · rw [if_pos h1] at h
          by_cases h3 : (buf ++ p.content).length > fur
          · rw [if_pos h3] at h
            cases h
          · rw [if_neg h3] at h
            cases h
        · rw [if_neg h1] at h
          by_cases h2 : valid k (buf ++ p.content) = true
          · rw [if_pos h2] at h
            cases ks <;> cases h
          · rw [if_neg h2] at h
            cases h
      · rw [if_neg hf] at h
        exact (Outcome.ignored.inj h).symm

/-- A completion is only ever an import of the whole claimed value whose bytes passed validation. -/
theorem complete_implies_full_and_valid (valid : Key → Bytes → Bool) (s s' : FetchState) (p : Part)
    (h : receive valid s p = .complete s') :
    ∃ k, s.pending = [k] ∧ (s.buffer ++ p.content).length = s.size.getD p.size ∧
      valid k (s.buffer ++ p.content) = true := by
  rcases s with ⟨pend, buf, sz, fur⟩
  cases pend with
  | nil =>
      simp only [receive] at h
      cases h
  | cons k ks =>
      simp only [receive] at h
      by_cases hf : fits ⟨k :: ks, buf, sz, fur⟩ k p
      · rw [if_pos hf] at h
        by_cases hlt : (buf ++ p.content).length < sz.getD p.size
        · rw [if_pos hlt] at h
          by_cases h3 : (buf ++ p.content).length > fur
          · rw [if_pos h3] at h
            cases h
          · rw [if_neg h3] at h
            cases h
        · rw [if_neg hlt] at h
          by_cases hv : valid k (buf ++ p.content) = true
          · rw [if_pos hv] at h
            cases ks with
            | nil =>
                dsimp only
                have hle : buf.length + p.content.length ≤ sz.getD p.size := hf.2.2.2.2.2
                have hge : sz.getD p.size ≤ (buf ++ p.content).length := Nat.le_of_not_lt hlt
                have heq : (buf ++ p.content).length = sz.getD p.size := by
                  simp only [List.length_append] at hle hge ⊢
                  omega
                exact ⟨k, by simp, heq, hv⟩
            | cons k' ks' =>
                cases h
          · rw [if_neg hv] at h
            cases h
      · rw [if_neg hf] at h
        cases h

/-! ### Splitting a value into parts and feeding them -/

/-- Split `v` into consecutive parts of at most `partSize` bytes, starting at `offset`; `size` is
    the full value size carried on every part and `fuel` bounds the recursion by `v.length`. -/
def splitAux (partSize : Nat) (key : Key) (size : Nat) : Nat → Nat → Bytes → List Part
  | 0, _, _ => []
  | _, _, [] => []
  | fuel + 1, offset, v =>
      let chunk := v.take partSize
      { key := key, offset := offset, content := chunk, size := size } ::
        splitAux partSize key size fuel (offset + chunk.length) (v.drop partSize)

/-- Split a value into parts, offsets ascending from 0. -/
def split (partSize : Nat) (key : Key) (v : Bytes) : List Part :=
  splitAux partSize key v.length v.length 0 v

/-- The fetch state after `pre` bytes of a value of `size` have been accepted: pending is the one
    key, the buffer is the prefix, and the size is fixed once at least one part has arrived. -/
def stateAt (key : Key) (size : Nat) (pre : Bytes) : FetchState :=
  { pending := [key], buffer := pre,
    size := if pre = [] then none else some size, furthest := pre.length }

/-- Feed a list of parts through `receive`, returning the final state and — if a value completed —
    the imported bytes (the buffer before the accept plus the completing part's content). -/
def feed (valid : Key → Bytes → Bool) : FetchState → List Part → FetchState × Option Bytes
  | s, [] => (s, none)
  | s, p :: ps =>
      match receive valid s p with
      | .ignored s' => feed valid s' ps
      | .repeated s' => feed valid s' ps
      | .advanced s' => feed valid s' ps
      | .complete s' => (s', some (s.buffer ++ p.content))

theorem splitAux_flatten (partSize : Nat) (hps : 1 ≤ partSize) (key size offset : Nat) :
    ∀ (fuel : Nat) (v : Bytes), v.length ≤ fuel →
      ((splitAux partSize key size fuel offset v).map Part.content).join = v := by
  intro fuel
  induction fuel generalizing offset with
  | zero =>
      intro v hv
      have hv' : v = [] := List.length_eq_zero.mp (Nat.le_zero.mp hv)
      subst hv'
      simp [splitAux]
  | succ fuel ih =>
      intro v hv
      cases v with
      | nil => simp [splitAux]
      | cons a rest =>
          have hdrop : ((a :: rest).drop partSize).length ≤ fuel := by
            simp only [List.length_drop, List.length_cons] at hv ⊢
            omega
          have ih' := ih (offset + ((a :: rest).take partSize).length)
            ((a :: rest).drop partSize) hdrop
          simp only [splitAux, List.map_cons, List.join_cons]
          rw [ih']
          exact List.take_append_drop _ _

theorem stateAt_getD (key : Key) (size : Nat) (pre : Bytes) :
    (stateAt key size pre).size.getD size = size := by
  by_cases hp : pre = []
  · simp [stateAt, hp]
  · simp [stateAt, hp]

/-- **A part that completes a single-key fetch**: the state is `stateAt key size pre` and the
    offered part is the remainder `v` at `pre.length` — then `receive` completes with the value
    `pre ++ v` validated. -/
theorem receive_completes_one (valid : Key → Bytes → Bool) (key : Key) (size : Nat)
    (pre v : Bytes) (hsize : pre.length + v.length = size) (hne : v ≠ [])
    (hvalid : valid key (pre ++ v) = true) :
    receive valid (stateAt key size pre) ⟨key, pre.length, v, size⟩ = .complete emptyState := by
  have hsize0 : size ≠ 0 := by
    have : 0 < v.length := List.length_pos_of_ne_nil hne
    omega
  have hget := stateAt_getD key size pre
  have hfit : fits (stateAt key size pre) key ⟨key, pre.length, v, size⟩ := by
    unfold fits
    refine ⟨rfl, ?_, hne, ?_, ?_, ?_⟩
    · simp [stateAt]
    · rw [hget]
    · rw [hget]; exact hsize0
    · rw [hget]; simp [stateAt]; omega
  have hfit' : fits { pending := [key], buffer := pre, size := (if pre = [] then none else some size), furthest := pre.length } key ⟨key, pre.length, v, size⟩ := hfit
  have hget' : (if pre = [] then none else some size).getD size = size := hget
  unfold receive
  simp only [stateAt]
  dsimp only
  rw [if_pos hfit']
  rw [hget']
  rw [if_neg (by rw [List.length_append, hsize]; exact Nat.lt_irrefl size)]
  rw [if_pos hvalid]

/-- **A part that advances a single-key fetch**: the state is `stateAt key size pre` and the
    offered part is a chunk `chunk` with `pre ++ chunk` still shorter than `size` — then `receive`
    buffers it and advances to `stateAt key size (pre ++ chunk)`. -/
theorem receive_advances_one (valid : Key → Bytes → Bool) (key : Key) (size : Nat)
    (pre chunk : Bytes) (hchunk_ne : chunk ≠ [])
    (hpre_ne : pre ++ chunk ≠ [])
    (hlt : (pre ++ chunk).length < size) :
    receive valid (stateAt key size pre) ⟨key, pre.length, chunk, size⟩ =
      .advanced (stateAt key size (pre ++ chunk)) := by
  have hsize0 : size ≠ 0 := by omega
  have hget := stateAt_getD key size pre
  have hfit : fits (stateAt key size pre) key ⟨key, pre.length, chunk, size⟩ := by
    unfold fits
    refine ⟨rfl, ?_, hchunk_ne, ?_, ?_, ?_⟩
    · simp [stateAt]
    · rw [hget]
    · rw [hget]; exact hsize0
    · rw [hget]; simp [stateAt]; rw [List.length_append] at hlt; omega
  have hfit' : fits { pending := [key], buffer := pre, size := (if pre = [] then none else some size), furthest := pre.length } key ⟨key, pre.length, chunk, size⟩ := hfit
  have hget' : (if pre = [] then none else some size).getD size = size := hget
  have hgt : (pre ++ chunk).length > pre.length := by
    rw [List.length_append]
    have : 0 < chunk.length := List.length_pos_of_ne_nil hchunk_ne
    omega
  unfold receive
  simp only [stateAt]
  dsimp only
  rw [if_pos hfit']
  rw [hget']
  rw [if_pos hlt]
  rw [if_pos hgt]
  congr 1
  simp [stateAt, hpre_ne, Nat.max_eq_left (Nat.le_of_lt hgt)]

/-- **135b's reassembly**: feeding the parts of `split partSize key v` (partSize ≥ 1, v non-empty)
    from the initial single-key state completes with exactly the value whose bytes pass
    validation. -/
theorem splitAux_feeds (valid : Key → Bytes → Bool) (partSize : Nat) (hps : 1 ≤ partSize)
    (key : Key) (size : Nat) :
    ∀ (pre : Bytes) (v : Bytes) (fuel : Nat),
      v.length ≤ fuel →
      v ≠ [] →
      pre.length + v.length = size →
      valid key (pre ++ v) = true →
      feed valid (stateAt key size pre)
        (splitAux partSize key size fuel pre.length v) = (emptyState, some (pre ++ v)) := by
  intro pre v fuel
  induction fuel generalizing pre v with
  | zero =>
      intro hv hne _ _
      have : v = [] := List.length_eq_zero.mp (Nat.le_zero.mp hv)
      exact absurd this hne
  | succ fuel ih =>
      intro hv hne hsize hvalid
      cases v with
      | nil => exact absurd rfl hne
      | cons a rest =>
          by_cases hle : (a :: rest).length ≤ partSize
          · have hchunk : (a :: rest).take partSize = a :: rest := List.take_of_length_le hle
            have hdrop0 : (a :: rest).drop partSize = [] := List.drop_eq_nil_of_le hle
            have hsplit : splitAux partSize key size (fuel + 1) pre.length (a :: rest) =
                [⟨key, pre.length, a :: rest, size⟩] := by
              simp only [splitAux, hchunk, hdrop0]
              have hz : splitAux partSize key size fuel (pre.length + (a :: rest).length) [] = [] := by
                cases fuel <;> simp [splitAux]
              rw [hz]
            rw [hsplit]
            simp only [feed]
            rw [receive_completes_one valid key size pre (a :: rest) hsize (by simp) hvalid]
            rfl
          · have hlt : partSize < (a :: rest).length := by omega
            let chunk := (a :: rest).take partSize
            let v' := (a :: rest).drop partSize
            have hchunk_len : chunk.length = partSize := by
              simp only [chunk, List.length_take]
              rw [Nat.min_eq_left (le_of_lt hlt)]
            have hchunk_ne : chunk ≠ [] := by
              intro h0
              have hlen : chunk.length = 0 := by rw [h0]; rfl
              rw [hchunk_len] at hlen
              omega
            have hdrop_def : chunk ++ v' = a :: rest := List.take_append_drop _ _
            have hv'_len : v'.length = (a :: rest).length - partSize := by
              simp only [v', List.length_drop]
            have hv'_ne : v' ≠ [] := by
              intro h0
              have hlen : v'.length = 0 := by rw [h0]; rfl
              rw [hv'_len] at hlen
              omega
            have hpre_len : (pre ++ chunk).length = pre.length + partSize := by
              rw [List.length_append, hchunk_len]
            have hcat : (pre ++ chunk) ++ v' = pre ++ (a :: rest) := by
              rw [List.append_assoc, hdrop_def]
            have hsize' : (pre ++ chunk).length + v'.length = size := by
              have := congrArg List.length hcat
              rw [List.length_append] at this
              omega
            have hvalid' : valid key ((pre ++ chunk) ++ v') = true := by
              rw [hcat]; exact hvalid
            have hpre_ne : pre ++ chunk ≠ [] := by
              intro h0
              have hlen : (pre ++ chunk).length = 0 := by rw [h0]; rfl
              rw [hpre_len] at hlen
              omega
            have hstep : splitAux partSize key size (fuel + 1) pre.length (a :: rest) =
                ⟨key, pre.length, chunk, size⟩ ::
                  splitAux partSize key size fuel (pre ++ chunk).length v' := by
              simp only [splitAux]
              rw [show pre.length + ((a :: rest).take partSize).length = (pre ++ chunk).length from by
                rw [hpre_len]; exact congrArg (fun x => pre.length + x) hchunk_len]
            rw [hstep]
            simp only [feed]
            have hadv := receive_advances_one valid key size pre chunk hchunk_ne hpre_ne
              (by omega)
            rw [hadv]
            simp only [feed]
            rw [← hcat]
            exact ih (pre ++ chunk) v' (by rw [hv'_len]; omega) hv'_ne hsize' hvalid'

theorem split_reassembles (valid : Key → Bytes → Bool) (partSize : Nat) (hps : 1 ≤ partSize)
    (key : Key) (v : Bytes) (hne : v ≠ []) (hvalid : valid key v = true) :
    feed valid (stateAt key v.length []) (split partSize key v) = (emptyState, some v) := by
  have h := splitAux_feeds valid partSize hps key v.length [] v v.length
    (Nat.le_refl _) hne (by simp) (by simpa)
  simpa [split, stateAt] using h

/-- **Law 135b's proposition.** -/
def law135b_statement : Prop :=
  (∀ (valid : Key → Bytes → Bool) (s s' : FetchState) (p : Part),
    receive valid s p = .complete s' →
      ∃ k, s.pending = [k] ∧ (s.buffer ++ p.content).length = s.size.getD p.size ∧
        valid k (s.buffer ++ p.content) = true) ∧
  (∀ (valid : Key → Bytes → Bool) (s s' : FetchState) (p : Part),
    receive valid s p = .ignored s' → s' = s) ∧
  (∀ (valid : Key → Bytes → Bool) (partSize : Nat) (key : Key) (v : Bytes),
    1 ≤ partSize → v ≠ [] → valid key v = true →
      feed valid (stateAt key v.length []) (split partSize key v) = (emptyState, some v))

/-- **Law 135b — parts reassemble in offset order and only a full, validated value is
    imported.** -/
theorem law135b : law135b_statement := by
  refine ⟨?_, ?_, ?_⟩
  · intro valid s s' p h
    exact complete_implies_full_and_valid valid s s' p h
  · intro valid s s' p h
    exact ignored_part_does_not_advance valid s s' p h
  · intro valid partSize key v hps hne hvalid
    exact split_reassembles valid partSize hps key v hne hvalid

/-- The mutant: the fit check with the offset condition removed. -/
abbrev fitsWithoutOffset (s : FetchState) (k : Key) (p : Part) : Prop :=
  p.key = k ∧ p.content ≠ [] ∧ p.size = s.size.getD p.size ∧ s.size.getD p.size ≠ 0 ∧
    s.buffer.length + p.content.length ≤ s.size.getD p.size

/-- **The mutant's reached state**: a part whose offset skips ahead of the buffer fits under the
    weakened rule. -/
def acceptGap : Prop :=
  fitsWithoutOffset { pending := [7], buffer := [1], size := some 3, furthest := 1 }
    7 ⟨7, 2, [3], 3⟩

/-- **The falsifier for 135b**: the mutant accepts a part that starts past the buffered bytes; the
    law's `fits` refuses it, so the gap part is ignored and no import can occur. -/
theorem law135b_falsifier : acceptGap ∧
    ¬ fits { pending := [7], buffer := [1], size := some 3, furthest := 1 } 7
      ⟨7, 2, [3], 3⟩ := by
  constructor
  · simp [acceptGap, fitsWithoutOffset]
  · simp [fits]

end Deferred
end Sync

end Rchain
