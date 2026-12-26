import Mathlib.Tactic

/-!
# Law 126 — settlement is finalized kept inclusion, and the lifecycle is total

The #487 false-settlement shape: a deploy was `ProcessedWithSuccess` in block 1781 while finality was
frozen at 1756, and a client that read the execution tag or the tip balance could treat the transfer
as settled. The #552 contract made the distinction explicit, and the endpoint
`GET /api/v1/deploy-settlement/{id}` is the only settlement statement
(`node/src/web/http.rs`). The register had no model of that surface; this module is the model.

Issue #466/#803 added a second false-settlement shape: a deploy can be included in a finalized block
and still be rejected by the finalising merge that kept a conflicting deploy. Finality of the block
is therefore not enough; the rejection record must be read too. `Rejection` is that observation and
`finalizedRejected` is the non-confirming stage it produces.

The table is small and load-bearing:

* `pooled` and `notProcessed` are the unexecuted states;
* `includedUnfinalized` and `finalityUnknown` say the deploy is in a block that is not (or cannot be
  shown to be) finalized, or a rejection record is not finalized;
* `finalizedRejected` says a finalized rejection record names this deploy; it never confirms;
* `finalizedSuccess` is the only stage with `settlementConfirmed = true`;
* `finalizedError` is a terminal execution failure, not successful settlement.

The law states the implication in both directions, the total/exclusive stage table, and the negative
facts the #487 and #803 records depend on: execution success without finality is not settlement, a
finalized error is not successful settlement, and a finalized rejected deploy is not settlement. The
mutants are the pre-#487 reading that treats any processed deploy as settled and the old
block-finality-only reading that ignores the rejection record; the falsifier is the incident's own
pair — a processed success with finality false.
-/

namespace Rchain
namespace DeploySettlement

/-- The execution view the endpoint receives: not processed, or a processed success/error. -/
inductive Exec where
  | notProcessed
  | success
  | error
  deriving DecidableEq, Fintype

/-- The rejection observation the endpoint receives: no record, a record in an unfinalized block,
    or a finalized rejection record. -/
inductive Rejection where
  | none
  | unfinalized
  | finalized
  deriving DecidableEq, Fintype

/-- The settlement stages of the #552/#803 contract. -/
inductive Stage where
  | notProcessed
  | pooled
  | includedUnfinalized
  | finalityUnknown
  | finalizedSuccess
  | finalizedError
  | finalizedRejected
  deriving DecidableEq

/-- The stage the endpoint reports. `pooled` is a distinct not-processed state; a processed deploy's
    stage is decided by rejection, then by the inclusion block's finality, never by the execution tag
    alone. A finalized rejection always reports `finalizedRejected`; an unfinalized rejection never
    grants finality. -/
def stage (e : Exec) (pooled : Bool) (fin : Option Bool) (rej : Rejection) : Stage :=
  match rej with
  | .finalized => .finalizedRejected
  | .unfinalized =>
      match fin with
      | some false => .includedUnfinalized
      | _ => .finalityUnknown
  | .none =>
      match e with
      | .notProcessed => if pooled then .pooled else .notProcessed
      | .success =>
          match fin with
          | some true => .finalizedSuccess
          | some false => .includedUnfinalized
          | none => .finalityUnknown
      | .error =>
          match fin with
          | some true => .finalizedError
          | some false => .includedUnfinalized
          | none => .finalityUnknown

/-- **The only settlement statement.** True exactly for a successful execution whose inclusion block
    is finalized and which no finalized rejection record names. -/
def confirmed (e : Exec) (fin : Option Bool) (rej : Rejection) : Bool :=
  match rej, e, fin with
  | .none, .success, some true => true
  | _, _, _ => false

/-- The pre-#487 reading: any processed deploy is settlement. -/
def confirmedUnchecked (e : Exec) : Bool :=
  match e with
  | .notProcessed => false
  | _ => true

/-- The old block-finality-only route: a finalized successful inclusion confirms even when the merge
    rejected the deploy. This is the #803 mutation of `confirmed`. -/
def confirmedIgnoringRejection (e : Exec) (fin : Option Bool) : Bool :=
  match e, fin with
  | .success, some true => true
  | _, _ => false

/-- Every `Option Bool` is one of three values, for the finite case split below. -/
theorem option_bool_cases (fin : Option Bool) :
    fin = none ∨ fin = some true ∨ fin = some false := by
  cases fin with
  | none => exact Or.inl rfl
  | some b => cases b with
    | true => exact Or.inr (Or.inl rfl)
    | false => exact Or.inr (Or.inr rfl)

/-- **The implication is exact.** `settlementConfirmed` is true iff the stage is
    `finalizedSuccess`; no other stage can confirm. -/
theorem confirmed_iff_finalized_success (e : Exec) (pooled : Bool) (fin : Option Bool)
    (rej : Rejection) :
    confirmed e fin rej = true ↔ stage e pooled fin rej = .finalizedSuccess := by
  cases pooled <;> rcases rej with _ | _ | _ <;> rcases option_bool_cases fin with h | h | h <;>
    rw [h] <;> cases e <;> simp [confirmed, stage]

/-- **Execution success is not settlement.** A processed success whose inclusion block is not
    finalized, or whose finality is unknown, does not confirm. -/
theorem processed_success_without_finality_is_not_settlement :
    confirmed .success (some false) .none = false ∧ confirmed .success none .none = false := by
  decide

/-- **A finalized execution error is not successful settlement.** -/
theorem a_finalized_error_is_not_settlement :
    confirmed .error (some true) .none = false := by
  decide

/-- **A finalized rejected deploy is not settlement.** A successful execution in a finalized block
    is still not confirmed when a finalized rejection record names it. -/
theorem a_rejected_deploy_is_not_settled :
    confirmed .success (some true) .finalized = false ∧
    stage .success true (some true) .finalized = .finalizedRejected := by
  decide

/-- **A rejected deploy confirms under the old block-only rule.** This is the exact #803 gap:
    `confirmedIgnoringRejection` says true while `confirmed` says false. -/
theorem the_block_only_rule_confirms_a_rejected_deploy :
    confirmedIgnoringRejection .success (some true) = true ∧
    confirmed .success (some true) .finalized = false := by
  decide

/-- **The stage table is total.** Every execution/finality/rejection triple maps to one of the
    seven stages. -/
theorem the_stage_is_total (e : Exec) (pooled : Bool) (fin : Option Bool) (rej : Rejection) :
    stage e pooled fin rej = .notProcessed ∨ stage e pooled fin rej = .pooled ∨
    stage e pooled fin rej = .includedUnfinalized ∨ stage e pooled fin rej = .finalityUnknown ∨
    stage e pooled fin rej = .finalizedSuccess ∨ stage e pooled fin rej = .finalizedError ∨
    stage e pooled fin rej = .finalizedRejected := by
  cases pooled <;> rcases rej with _ | _ | _ <;> rcases option_bool_cases fin with h | h | h <;>
    rw [h] <;> cases e <;> simp [stage]

/-- **A processed deploy is included before it can be finalized.** The observation that finality is
    false yields `includedUnfinalized`; only a later observation of finality can move it to a
    finalized stage. -/
theorem a_processed_deploy_is_included_before_finality (e : Exec) (pooled : Bool)
    (h : e ≠ .notProcessed) :
    stage e pooled (some false) .none = .includedUnfinalized := by
  cases e <;> simp_all [stage]

/-- The mutant: any processed deploy confirms. -/
def law126_mutant : Prop :=
  ∃ (e : Exec) (fin : Option Bool), confirmedUnchecked e = true ∧
    confirmed e fin .none = false

/-- The falsifier: the incident's own pair — processed success, finality false. -/
theorem law126_falsifier : law126_mutant := by
  refine ⟨.success, some false, rfl, rfl⟩

/-- **Law 126's statement.** Confirmation is exactly `finalizedSuccess`; execution success without
    finality is not settlement; a finalized error is not successful settlement; a finalized rejected
    deploy is not settlement; the stage table is total; and the any-processed reading is refuted by
    the incident's pair. -/
def law126_statement : Prop :=
  (∀ (e : Exec) (pooled : Bool) (fin : Option Bool) (rej : Rejection),
      confirmed e fin rej = true ↔ stage e pooled fin rej = .finalizedSuccess) ∧
  (confirmed .success (some false) .none = false ∧ confirmed .success none .none = false) ∧
  confirmed .error (some true) .none = false ∧
  (confirmed .success (some true) .finalized = false ∧
    stage .success true (some true) .finalized = .finalizedRejected) ∧
  (confirmedIgnoringRejection .success (some true) = true ∧
    confirmed .success (some true) .finalized = false) ∧
  (∀ (e : Exec) (pooled : Bool) (fin : Option Bool) (rej : Rejection),
      stage e pooled fin rej = .notProcessed ∨ stage e pooled fin rej = .pooled ∨
      stage e pooled fin rej = .includedUnfinalized ∨
      stage e pooled fin rej = .finalityUnknown ∨
      stage e pooled fin rej = .finalizedSuccess ∨
      stage e pooled fin rej = .finalizedError ∨
      stage e pooled fin rej = .finalizedRejected) ∧
  law126_mutant

theorem law126 : law126_statement := by
  refine ⟨?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
  · intro e pooled fin rej
    exact confirmed_iff_finalized_success e pooled fin rej
  · exact processed_success_without_finality_is_not_settlement
  · exact a_finalized_error_is_not_settlement
  · exact a_rejected_deploy_is_not_settled
  · exact the_block_only_rule_confirms_a_rejected_deploy
  · intro e pooled fin rej
    exact the_stage_is_total e pooled fin rej
  · exact law126_falsifier

end DeploySettlement
end Rchain
