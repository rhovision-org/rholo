import Mathlib.Tactic

/-!
# Law 136 — a cold leaf absent from the store is a named read error, never an empty channel

**Why this file exists.** A history reader resolves a channel key through the history trie to a
**leaf** (the cold-store key), then loads the persisted datum / waiting continuation / join list from
the cold store (`rspace/src/history/instances/rspace_history_reader_impl.rs`, `fetch_data`). The two
"nothing there" facts are different:

* the trie holds **no pointer** for the key — the channel has no data, and an empty result is the
  right answer; and
* the trie holds a **pointer** to a leaf that the cold store does not contain — the state is
  incomplete (a lost write, a partial import, a pruned store, a corrupt disk), and answering
  `Ok(Vec::new())` hides it: replay, merge and the API read an empty channel and compute a state
  root the peers do not have.

f1r3node-rust made this opt-in (`enable-strict-missing-leaf`, issue #1225) and added a checked read
on the rev-stack path (`#1487` decision 3). rholo's `fetch_data` returns `Ok(None)` for both facts
and the reader turns it into an empty list, while already refusing a wrong-kind leaf
(`RSpaceError::UnexpectedLeaf`). This law states the strict rule and the `Strict`/`Permissive`
distinction; the Rust default is `Strict`.

The model is three functions: `trie`, `cold` and `kindOf`. `read` resolves the pointer, distinguishes
absence from a missing leaf, and checks the leaf kind.
-/

namespace Rchain

namespace Sync
namespace LeafRead

/-- A channel key (in the Rust, the 32-byte Blake2b256 hash of the channel or join key). -/
abbrev Key := Nat

/-- The leaf pointer a history trie stores for a key (the Rust's trie value bytes hashed). -/
abbrev LeafRef := Nat

/-- Persisted bytes of a cold leaf, modelled as a list of bytes. -/
abbrev Bytes := List Nat

/-- The kind of a cold leaf: the reader's `PREFIX_DATUM` / `PREFIX_KONT` / `PREFIX_JOINS` / native
    prefix and the `PersistedData` variant it decodes to (`RSpaceError::UnexpectedLeaf` when wrong). -/
inductive LeafKind where
  | datum
  | continuation
  | joins
  | native (pfx : Nat)
  deriving DecidableEq, Repr

/-- Whether a missing cold leaf is an error (`strict`) or an empty read (`permissive`). The Rust
    carries this as `LeafReadPolicy` on `RSpaceHistoryReaderImpl`; `Strict` is the only production
    constructor (`HistoryRepository::get_history_reader` / `get_native_reader`). -/
inductive Policy where
  | strict
  | permissive
  deriving DecidableEq, Repr

/-- What a read answers. `empty` is "the trie has no pointer for the key" — a legitimate answer;
    `missingLeaf` is "the trie names a leaf the cold store does not hold" — an error under `strict`. -/
inductive ReadOutcome where
  | empty
  | data (bytes : Bytes)
  | missingLeaf (key : Key) (leaf : LeafRef)
  | wrongKind (key : Key) (leaf : LeafRef) (expected actual : LeafKind)
  deriving DecidableEq, Repr

/-- The three stores a reader consults: the trie's key → leaf pointer table, the cold store's
    leaf → bytes table, and the persisted kind of each leaf. -/
structure Store where
  trie : Key → Option LeafRef
  cold : LeafRef → Option Bytes
  kindOf : LeafRef → LeafKind

/-- The reader, mirroring `fetch_data` + the `PersistedData` match in
    `RSpaceHistoryReaderImpl::get_data` / `get_continuations` / `get_joins` / `get_native`. -/
def read (policy : Policy) (expectedKind : LeafKind) (s : Store) (k : Key) : ReadOutcome :=
  match s.trie k with
  | none => .empty
  | some ref =>
      match s.cold ref with
      | none =>
          match policy with
          | .strict => .missingLeaf k ref
          | .permissive => .empty
      | some bytes =>
          if s.kindOf ref = expectedKind then .data bytes
          else .wrongKind k ref expectedKind (s.kindOf ref)

/-- **Law 136's proposition.** Under `strict`: a trie pointer whose cold leaf is absent is a named
    `missingLeaf` outcome; an `empty` read happens exactly when there is no pointer; and a leaf of a
    different kind is refused by name. Under `permissive` the missing leaf reads as `empty` — the
    state the Rust had. -/
def law136_statement : Prop :=
  (∀ (s : Store) (k : Key) (ref : LeafRef) (kind : LeafKind),
    s.trie k = some ref → s.cold ref = none → read .strict kind s k = .missingLeaf k ref) ∧
  (∀ (s : Store) (k : Key) (kind : LeafKind),
    read .strict kind s k = .empty ↔ s.trie k = none) ∧
  (∀ (s : Store) (k : Key) (ref : LeafRef) (kind : LeafKind) (bytes : Bytes),
    s.trie k = some ref → s.cold ref = some bytes → s.kindOf ref ≠ kind →
      read .strict kind s k = .wrongKind k ref kind (s.kindOf ref)) ∧
  (∀ (s : Store) (k : Key) (kind : LeafKind) (ref : LeafRef),
    s.trie k = some ref → s.cold ref = none → read .permissive kind s k = .empty)

/-- **Law 136 — the strict read boundary.** -/
theorem law136 : law136_statement := by
  refine ⟨?_, ?_, ?_, ?_⟩
  · intro s k ref kind ht hc
    simp [read, ht, hc]
  · intro s k kind
    cases ht : s.trie k with
    | none => simp [read, ht]
    | some ref =>
        cases hc : s.cold ref with
        | none => simp [read, ht, hc]
        | some bytes =>
            by_cases hk : s.kindOf ref = kind
            · simp [read, ht, hc, hk]
            · simp [read, ht, hc, hk]

  · intro s k ref kind bytes ht hc hk
    simp [read, ht, hc, hk]
  · intro s k kind ref ht hc
    simp [read, ht, hc]

/-- The named strict error, as the Rust return: `Err(RSpaceError::MissingLeaf { prefix, key, leaf })`
    — never `Ok(Vec::new())`. -/
theorem strict_missing_leaf_is_error (s : Store) (k : Key) (ref : LeafRef) (kind : LeafKind)
    (ht : s.trie k = some ref) (hc : s.cold ref = none) :
    read .strict kind s k = .missingLeaf k ref := by
  simp [read, ht, hc]

/-- An empty read is legitimate exactly when the trie has no pointer for the key. -/
theorem empty_iff_no_pointer (s : Store) (k : Key) (kind : LeafKind) :
    read .strict kind s k = .empty ↔ s.trie k = none := by
  have h := law136.2.1 s k kind
  exact h

theorem wrong_kind_is_error (s : Store) (k : Key) (ref : LeafRef) (kind : LeafKind) (bytes : Bytes)
    (ht : s.trie k = some ref) (hc : s.cold ref = some bytes) (hk : s.kindOf ref ≠ kind) :
    read .strict kind s k = .wrongKind k ref kind (s.kindOf ref) := by
  simp [read, ht, hc, hk]

/-- The strict reader never answers an empty channel for a pointer the cold store cannot fulfil. -/
theorem strict_never_reads_an_absent_leaf_as_empty (s : Store) (k : Key) (kind : LeafKind)
    (hk : ∃ ref, s.trie k = some ref ∧ s.cold ref = none) :
    read .strict kind s k ≠ .empty := by
  obtain ⟨ref, ht, hc⟩ := hk
  rw [strict_missing_leaf_is_error s k ref kind ht hc]
  simp

/-- **The mutant: the permissive rule of the old `fetch_data`**, where a pointer to a cold leaf the
    store lacks is answered as an empty channel. -/
def permissiveMissingLeafIsEmpty : Prop :=
  read .permissive LeafKind.datum
    { trie := fun _ => some 7, cold := fun _ => none, kindOf := fun _ => LeafKind.datum }
    42 = .empty

/-- **The falsifier**: the permissive rule reaches the empty outcome for a key the trie resolves to
    a leaf the cold store does not hold. The strict rule on the same store answers `missingLeaf`. -/
theorem law136_falsifier : permissiveMissingLeafIsEmpty := by
  simp [permissiveMissingLeafIsEmpty, read]

end LeafRead
end Sync

end Rchain
