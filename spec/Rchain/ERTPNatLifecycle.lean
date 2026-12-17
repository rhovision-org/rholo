import Rchain.ERTPNatSurface

namespace Rchain.ERTPNatLifecycle
open Rchain.ERTPNatSurface

structure TransferWitness where
  left : Nat
  right : Nat
  liveBefore : Bool
  liveAfter : Bool
  duplicateRefused : Bool
  deriving DecidableEq

def slotLive : Slot → Bool
  | .live _ => true
  | _ => false

def candidateNatLifecycle (issued moved : Nat) : Except Refusal TransferWitness := do
  let source : Purse := ⟨1,7,11,31,32,0⟩
  let sink : Purse := ⟨2,7,11,41,42,0⟩
  let initial : Focus := ⟨source,.vacant,[sink],[]⟩
  let bound : IssuerBinding := ⟨7,11,51⟩
  let seeded ← mint initial bound 51 issued 3 53
  let funded ← deposit seeded 32 53
  let next := { funded with payment := .vacant, otherPayments := funded.payment :: funded.otherPayments }
  let intermediate ← withdraw next 31 moved 4 54
  let focused := { intermediate with purse := sink, otherPurses := [intermediate.purse] }
  let final ← deposit focused 42 54
  let duplicate := match deposit final 42 54 with
    | .error .notLive => true
    | _ => false
  return ⟨intermediate.purse.qty, final.purse.qty, slotLive intermediate.payment, slotLive final.payment, duplicate⟩

def ertpNatTransferCases : List (Nat × Nat) := [(5,2),(11,11),(9223372036854775807,1)]
def ertpNatTransferCount : Nat := 3

theorem ertpNatTransferCases_length : ertpNatTransferCases.length = ertpNatTransferCount := by decide

def ertpNatTransferSoundCase (row : Nat × Nat) : Bool :=
  match candidateNatLifecycle row.1 row.2 with
  | .ok w => w.left + w.right == row.1 && w.liveBefore && !w.liveAfter && w.duplicateRefused
  | .error _ => false

theorem ertpNatTransferCases_preserve_supply_and_consume :
    ertpNatTransferCases.all ertpNatTransferSoundCase = true := by decide

def ertpNatTransferLine (row : Nat × Nat) : String :=
  match candidateNatLifecycle row.1 row.2 with
  | .error _ => "invalid-Nat-lifecycle"
  | .ok w => String.intercalate "\t"
      ["ertp-nat-transfer", toString row.1, toString row.2, toString w.left,
       toString w.right, toString w.liveBefore, toString w.liveAfter,
       if w.duplicateRefused then "refused" else "accepted"]

end Rchain.ERTPNatLifecycle
