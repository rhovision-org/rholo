/-
# Generalized 2PC over a gated participant — the model

This module models the protocol implemented by
`examples/transactional-gate/TransactionalGate.rho` and driven by `casper/src/gateway/`. It is a
**model**, not a new numbered law row: the participant is an ordinary deployed contract, so its
rules are application state rather than a consensus rule. The Rust witnesses are
`casper/tests/generalized_txn.rs` (commit, abort, stale version, conflicting reservation, wrong
caller signature, foreign coordinator), `casper/tests/gateway_generalized.rs` (two-shard commit,
conflict, restart re-drive, timed-out prepare) and `node/tests/generalized_txn.rs` (the admin route).

The cryptographic checks are modelled as the hypotheses `callerOk` and `coordinatorOk`; the model
does not claim the signature scheme, only that the participant refuses when the check is false and
applies the reserved effect when it is true.
-/

namespace Rchain
namespace Generalized2PC

inductive Outcome where
  | committed
  | aborted
  deriving DecidableEq, Repr

/-- One prepared intent: the transaction, the version it read, the write it will apply, and the
digest both the caller and the coordinator sign. -/
structure Reservation where
  txn : Nat
  expected : Nat
  delta : Int
  digest : Nat
  deriving DecidableEq, Repr

/-- The participant: one versioned resource, at most one reservation, and the terminal receipts. -/
structure GateState where
  version : Nat
  value : Int
  reservation : Option Reservation
  receipts : List (Nat × Outcome)
  deriving DecidableEq, Repr

def empty : GateState :=
  { version := 0, value := 0, reservation := none, receipts := [] }

/-- PREPARE: verify the caller, refuse a conflicting reservation, refuse a stale read, else
reserve. A repeated prepare for the same transaction and digest is idempotent. -/
def prepare (s : GateState) (r : Reservation) (callerOk : Bool) : Option GateState :=
  if callerOk then
    match s.reservation with
    | some q =>
        if q.txn = r.txn ∧ q.digest = r.digest then some s else none
    | none =>
        if s.version = r.expected then some { s with reservation := some r } else none
  else none

/-- COMMIT: verify the coordinator and the digest, apply the reserved delta once, advance the
version and record the receipt. -/
def commit (s : GateState) (txn : Nat) (digest : Nat) (coordinatorOk : Bool) : Option GateState :=
  match s.reservation with
  | some r =>
      if coordinatorOk ∧ r.txn = txn ∧ r.digest = digest then
        some
          { version := s.version + 1
            value := s.value + r.delta
            reservation := none
            receipts := (txn, Outcome.committed) :: s.receipts }
      else none
  | none => none

/-- ABORT: release the matching reservation and record the receipt; a missing reservation is a
terminal abort too (the prepare may have timed out before its state was stored). -/
def abort (s : GateState) (txn : Nat) : GateState :=
  match s.reservation with
  | some r =>
      if r.txn = txn then
        { s with reservation := none, receipts := (txn, Outcome.aborted) :: s.receipts }
      else s
  | none => { s with receipts := (txn, Outcome.aborted) :: s.receipts }

/-- A prepare without a valid caller signature changes nothing. -/
theorem prepare_requires_caller (s : GateState) (r : Reservation) :
    prepare s r false = none := by
  simp [prepare]

/-- A prepare whose read version is stale is refused when the gate is free. -/
theorem prepare_refuses_stale (s : GateState) (r : Reservation)
    (hfree : s.reservation = none) (hstale : s.version ≠ r.expected) :
    prepare s r true = none := by
  simp [prepare, hfree, hstale]

/-- A prepare while another transaction holds the reservation is refused. -/
theorem prepare_refuses_conflict (s : GateState) (r q : Reservation)
    (hheld : s.reservation = some q) (hother : q.txn ≠ r.txn) :
    prepare s r true = none := by
  simp [prepare, hheld, hother]

/-- A free gate at the expected version takes the reservation. -/
theorem prepare_reserves (s : GateState) (r : Reservation)
    (hfree : s.reservation = none) (hversion : s.version = r.expected) :
    prepare s r true = some { s with reservation := some r } := by
  simp [prepare, hfree, hversion]

/-- A commit without a valid coordinator decision changes nothing. -/
theorem commit_requires_coordinator (s : GateState) (txn digest : Nat) :
    commit s txn digest false = none := by
  cases h : s.reservation <;> simp [commit, h]

/-- A commit with the right coordinator and digest applies the reserved delta once, clears the
reservation and records the receipt. -/
theorem commit_applies_once (s : GateState) (r : Reservation)
    (hheld : s.reservation = some r) :
    commit s r.txn r.digest true =
      some
        { version := s.version + 1
          value := s.value + r.delta
          reservation := none
          receipts := (r.txn, Outcome.committed) :: s.receipts } := by
  simp [commit, hheld]

/-- A second commit for the same transaction is refused: the reservation is gone. -/
theorem commit_twice_is_refused (s : GateState) (r : Reservation) :
    commit
        { version := s.version + 1
          value := s.value + r.delta
          reservation := none
          receipts := (r.txn, Outcome.committed) :: s.receipts }
        r.txn r.digest true = none := by
  simp [commit]

/-- An abort releases its own reservation. -/
theorem abort_releases (s : GateState) (r : Reservation) (hheld : s.reservation = some r) :
    (abort s r.txn).reservation = none := by
  simp [abort, hheld]

/-- An abort does not release another transaction's reservation. -/
theorem abort_does_not_steal (s : GateState) (r q : Reservation)
    (hheld : s.reservation = some q) (hother : q.txn ≠ r.txn) :
    (abort s r.txn).reservation = some q := by
  simp [abort, hheld, hother]

end Generalized2PC
end Rchain
