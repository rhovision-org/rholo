import Rchain.AmountMath

/-!
# The `amount` corpus: ERTP amount math, model against node

Each row names a kind, an operation and two amounts, and gives the answer of the generic model in
`Rchain/AmountMath.lean`: `ℕ`, `Finset String` with disjoint union, and `Multiset String` (a
copy-bag). `rholang/tests/lean_amount_corpus.rs` runs the node's own amount math on the same
amounts and reports every row where the two disagree.

The cases are exhaustive over small universes, so every overlap, subset and count relation shows
up, plus nats at the `i64` edge, where the model is unbounded and the node is not.

**A row's columns**: `amount`, the kind (`nat`, `set`, `copyBag`), the operation (`add`, `subtract`,
`isGTE`), `x`, `y`, and the model's answer: an amount, `none` where the operation isn't defined, or
`true`/`false` for `isGTE x y`. A set is `{a,b}`; a bag is `{a:2,b:1}`, with zero counts left out;
`{}` is empty.
-/

set_option autoImplicit false

namespace Rchain
namespace Corpus
namespace AmountLayer

open Rchain.Amounts

instance : Infinite String :=
  Infinite.of_injective (fun n : ℕ => String.mk (List.replicate n 'a')) (by
    intro m n h
    simpa using congrArg String.length h)

/-- The elements the set and bag cases draw from. -/
def labels : List String := ["a", "b", "c"]

/-- Every subset of `labels`. -/
def allSets : List (Finset String) :=
  labels.sublists.map (fun l => l.toFinset)

/-- Every bag over `a` and `b` with counts up to 2. -/
def allBags : List (Multiset String) :=
  (List.range 3).bind fun i => (List.range 3).map fun j =>
    Multiset.replicate i "a" + Multiset.replicate j "b"

/-- `i64::MAX`. -/
def i64Max : ℕ := 2 ^ 63 - 1

/-- Small nats, and nats at the `i64` edge. -/
def allNats : List ℕ := [0, 1, 2, 5, i64Max - 1, i64Max]

def showSet (s : Finset String) : String :=
  "{" ++ String.intercalate "," (labels.filter (· ∈ s)) ++ "}"

def showBag (m : Multiset String) : String :=
  "{" ++ String.intercalate ","
    ((labels.filter (fun a => m.count a ≠ 0)).map fun a => s!"{a}:{m.count a}") ++ "}"

/-- The rows for one kind: `add`, `subtract` and `isGTE` on every pair. -/
def rows {V : Type} [A : AmountMath V] (kind : String) (fmt : V → String) (vs : List V) :
    List String :=
  vs.bind fun x => vs.bind fun y =>
    let opt : Option V → String := fun o => (o.map fmt).getD "none"
    let row (op answer : String) :=
      String.intercalate "\t" ["amount", kind, op, fmt x, fmt y, answer]
    [ row "add" (opt (A.add x y)),
      row "subtract" (opt (A.subtract x y)),
      row "isGTE" (toString (decide (A.le y x))) ]

/-- The layer's lines. -/
def lines : List String :=
  rows "nat" toString allNats ++ rows "set" showSet allSets ++ rows "copyBag" showBag allBags

/-- The layer carries exactly this many cases: three operations on every pair of each kind. -/
def caseCount : Nat := 3 * (6 * 6 + 8 * 8 + 9 * 9)

end AmountLayer
end Corpus
end Rchain
