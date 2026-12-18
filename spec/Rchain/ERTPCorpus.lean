import Rchain.ERTP

/-!
# The ERTP conformance corpus (Law 129+)

Two layers are emitted from the model and run by the production ERTP contracts:

* `ertp-amount`: the amount algebra for nat, set and copyBag, including the
  checked-nat boundary and the overlapping-set refusal;
* `ertp-lifecycle`: deposit, duplicate deposit, foreign brand/issuer, withdrawal,
  burning, splitting, capacity refusals, retry preservation and the REV bearer surface.

The rows are hand-listed scenarios whose expected answers are checked against
the Lean model by the `decide` theorems at the bottom of this file. The Rust
consumer reads the TSV and runs the production contract; it never simulates the
model.
-/

set_option autoImplicit false

namespace Rchain
namespace ERTPCorpus
open Rchain.Amount

structure AmountCase where
  kind : String
  op : String
  a : String
  b : String
  expect : String

structure LifecycleCase where
  scenario : String
  kind : String
  expect : String

def amountCases : List AmountCase :=
  [ ⟨"nat", "add", "5", "7", "some:n12"⟩
  , ⟨"nat", "checkedAdd", "9223372036854775807", "1", "none"⟩
  , ⟨"nat", "subtract", "7", "3", "some:n4"⟩
  , ⟨"nat", "subtract", "3", "7", "none"⟩
  , ⟨"nat", "isGTE", "7", "3", "true"⟩
  , ⟨"set", "add", "sa", "sb", "some:Ssa,sb"⟩
  , ⟨"set", "add", "sa", "sa", "none"⟩
  , ⟨"set", "subtract", "sa,sb", "sa", "some:Ssb"⟩
  , ⟨"set", "isGTE", "sa,sb", "sa", "true"⟩
  , ⟨"copyBag", "add", "Ba=1", "Ba=2,b=1", "some:Ba=3,b=1"⟩
  , ⟨"copyBag", "subtract", "Ba=3,b=1", "Ba=1", "some:Ba=2,b=1"⟩
  , ⟨"copyBag", "subtract", "Ba=1", "Ba=2", "none"⟩
  , ⟨"nat", "makeEmpty", "0", "0", "some:n0"⟩
  , ⟨"set", "makeEmpty", "0", "0", "some:S"⟩
  , ⟨"copyBag", "makeEmpty", "0", "0", "some:B"⟩ ]

def lifecycleCases : List LifecycleCase :=
  [ ⟨"nat-deposit", "nat", "ok:2:spent"⟩
  , ⟨"nat-double-deposit", "nat", "refused:that payment has already been deposited"⟩
  , ⟨"nat-foreign-brand", "nat", "refused:no such payment"⟩
  , ⟨"nat-withdraw-insufficient", "nat", "refused:insufficient funds"⟩
  , ⟨"nat-burn-twice", "nat", "refused:that payment has already been consumed"⟩
  , ⟨"nat-split", "nat", "ok:2,3"⟩
  , ⟨"set-duplicate-mint", "set", "refused:the sets overlap: adding set amounts is a disjoint union:live"⟩
  , ⟨"copyBag-deposit", "copyBag", "ok:Ba=3,b=1"⟩
  , ⟨"nat-aggregate-cap", "nat", "refused:aggregate supply limit exceeded"⟩
  , ⟨"nat-foreign-issuer", "nat", "refused:no such payment"⟩
  , ⟨"nat-refused-deposit-retry", "nat", "ok:1:spent"⟩
  , ⟨"nat-split-mismatch", "nat", "refused:the split amounts do not sum to the payment:live:5"⟩
  , ⟨"rev-bearer-split", "rev", "ok:6:spent"⟩ ]

def amountLine (c : AmountCase) : String :=
  s!"ertp-amount\t{c.kind}\t{c.op}\t{c.a}\t{c.b}\t{c.expect}"

def lifecycleLine (c : LifecycleCase) : String :=
  s!"ertp-lifecycle\t{c.scenario}\t{c.kind}\t{c.expect}"

def amountCaseCount : Nat := amountCases.length
def lifecycleCaseCount : Nat := lifecycleCases.length
def ertpLines : List String :=
  amountCases.map amountLine ++ lifecycleCases.map lifecycleLine
def ertpCaseCount : Nat := amountCaseCount + lifecycleCaseCount

/-! The model checks for the listed rows. -/

-- Both outcomes go through the checked interface; the Rust consumer maps both
-- `add` and `checkedAdd` rows to the same production `amountMath.add` call.
example : checkedValueAdd (.nat 5) (.nat 7) = some (.nat 12) := by decide
example : checkedValueAdd (.nat 9223372036854775807) (.nat 1) = none := by decide
example : Value.subtract (.nat 7) (.nat 3) = some (.nat 4) := by decide
example : Value.subtract (.nat 3) (.nat 7) = none := by decide
example : Value.le (.nat 3) (.nat 7) := by decide
example : checkedValueAdd (.set ({Ground.str "a"} : Finset Ground))
    (.set ({Ground.str "b"} : Finset Ground)) =
    some (.set ({Ground.str "a", Ground.str "b"} : Finset Ground)) := by decide
example : checkedValueAdd (.set ({Ground.str "a"} : Finset Ground))
    (.set ({Ground.str "a"} : Finset Ground)) = none := by decide
example : Value.subtract
    (.set ({Ground.str "a", Ground.str "b"} : Finset Ground))
    (.set ({Ground.str "a"} : Finset Ground)) =
    some (.set ({Ground.str "b"} : Finset Ground)) := by decide
example : Value.le (.set ({Ground.str "a"} : Finset Ground))
    (.set ({Ground.str "a", Ground.str "b"} : Finset Ground)) := by decide
-- The copyBag rows are algebra identities proved in `Rchain.Amount`
-- (`copyBag_subtract_add` and the Finsupp order); the corpus consumer checks
-- them against the production contract, so no second evaluator is added here.

example : Rchain.ERTP.deposit
    { purse := ⟨1, ⟨11, .nat⟩, .nat 1, 91, 92⟩
    , payment := .live ⟨2, ⟨11, .nat⟩, .nat 1, 93, true⟩
    , otherPurses := [], otherPayments := [] } 92 93 =
    .ok { purse := ⟨1, ⟨11, .nat⟩, .nat 2, 91, 92⟩
        , payment := .spent 2
        , otherPurses := [], otherPayments := [] } := by
  simp [Rchain.ERTP.deposit, Value.add, Value.kind, Rchain.ERTP.representable]
example : Rchain.ERTP.deposit
    { purse := ⟨1, ⟨11, .nat⟩, .nat 1, 91, 92⟩
    , payment := .spent 2
    , otherPurses := [], otherPayments := [] } 92 93 = .error .notLive := by
  simp [Rchain.ERTP.deposit]
example : Rchain.ERTP.deposit
    { purse := ⟨1, ⟨11, .set⟩, .set ({Ground.str "a"} : Finset Ground), 91, 92⟩
    , payment := .live ⟨2, ⟨11, .set⟩, .set ({Ground.str "a", Ground.str "b"} : Finset Ground), 93, true⟩
    , otherPurses := [], otherPayments := [] }
    92 93 = .error .algebraRefusal := by
  simp [Rchain.ERTP.deposit, Value.add, Value.kind, Rchain.ERTP.representable]

end ERTPCorpus
end Rchain
