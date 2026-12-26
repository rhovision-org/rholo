//! Law 126 — the deploy settlement stage as a pure, total decision.
//!
//! The settlement route reads three observations: what happened to execution, whether the inclusion
//! block is finalized, and what the rejection ledger says. The old route read only the first two and
//! therefore reported a finalized-but-rejected deploy (`GET /api/v1/deploy-settlement/{sig}` under
//! issue #803) as `finalizedSuccess`. This module owns the three-input table and the confirming
//! predicate so the HTTP surface cannot drift from the Lean model (`spec/Rchain/DeploySettlement.lean`).
//!
//! `SettlementStage` is closed and exhaustive; `confirmed` is true only for `FinalizedSuccess`.

/// The execution view the settlement route receives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Execution {
    NotProcessed,
    Success,
    Error,
}

/// The rejection-ledger observation: no record, a record in an unfinalized block, or a finalized
/// rejection record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rejection {
    None,
    Unfinalized,
    Finalized,
}

/// The seven settlement stages of the #552/#803 contract.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettlementStage {
    NotProcessed,
    Pooled,
    IncludedUnfinalized,
    FinalityUnknown,
    FinalizedSuccess,
    FinalizedError,
    FinalizedRejected,
}

impl SettlementStage {
    /// The wire string for the `stage` field.
    pub fn as_str(self) -> &'static str {
        match self {
            SettlementStage::NotProcessed => "notProcessed",
            SettlementStage::Pooled => "pooled",
            SettlementStage::IncludedUnfinalized => "includedUnfinalized",
            SettlementStage::FinalityUnknown => "finalityUnknown",
            SettlementStage::FinalizedSuccess => "finalizedSuccess",
            SettlementStage::FinalizedError => "finalizedError",
            SettlementStage::FinalizedRejected => "finalizedRejected",
        }
    }

    /// Whether this stage is the only confirming stage.
    pub fn confirms(self) -> bool {
        matches!(self, SettlementStage::FinalizedSuccess)
    }
}

/// The total settlement stage decision. A finalized rejection always reports
/// `FinalizedRejected`; an unfinalized rejection never grants finality; otherwise the inclusion
/// block's finality and the execution outcome decide, as in Law 126.
pub fn stage(
    execution: Execution,
    pooled: bool,
    finalized: Option<bool>,
    rejection: Rejection,
) -> SettlementStage {
    if rejection == Rejection::Finalized {
        return SettlementStage::FinalizedRejected;
    }
    if rejection == Rejection::Unfinalized {
        return match finalized {
            Some(false) => SettlementStage::IncludedUnfinalized,
            _ => SettlementStage::FinalityUnknown,
        };
    }
    match execution {
        Execution::NotProcessed => {
            if pooled {
                SettlementStage::Pooled
            } else {
                SettlementStage::NotProcessed
            }
        }
        Execution::Success => match finalized {
            Some(true) => SettlementStage::FinalizedSuccess,
            Some(false) => SettlementStage::IncludedUnfinalized,
            None => SettlementStage::FinalityUnknown,
        },
        Execution::Error => match finalized {
            Some(true) => SettlementStage::FinalizedError,
            Some(false) => SettlementStage::IncludedUnfinalized,
            None => SettlementStage::FinalityUnknown,
        },
    }
}

/// The only settlement statement: true exactly for a successful, finalized, non-rejected deploy.
pub fn confirmed(execution: Execution, finalized: Option<bool>, rejection: Rejection) -> bool {
    stage(execution, true, finalized, rejection).confirms()
}

/// The rejection observation from an optional rejecting block and whether that block is finalized.
/// `None` means no rejection record exists; `Some(true)` a finalized rejection; `Some(false)` an
/// unfinalized one. A failed rejection lookup is represented by the caller as `None` only when the
/// index is attached; the HTTP surface fails closed before calling this for a lookup error.
pub fn rejection_from_record(record_present: bool, record_finalized: Option<bool>) -> Rejection {
    if !record_present {
        return Rejection::None;
    }
    match record_finalized {
        Some(true) => Rejection::Finalized,
        _ => Rejection::Unfinalized,
    }
}

#[cfg(kani)]
#[path = "settlement_kani_tests.rs"]
mod settlement_kani_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rejected_deploy_is_never_confirmed() {
        for execution in [
            Execution::NotProcessed,
            Execution::Success,
            Execution::Error,
        ] {
            for finalized in [Some(true), Some(false), None] {
                assert!(!confirmed(execution, finalized, Rejection::Finalized));
                assert_eq!(
                    stage(execution, true, finalized, Rejection::Finalized),
                    SettlementStage::FinalizedRejected
                );
                assert!(!confirmed(execution, finalized, Rejection::Unfinalized));
            }
        }
    }

    #[test]
    fn only_finalized_kept_success_confirms() {
        assert!(confirmed(Execution::Success, Some(true), Rejection::None));
        assert!(!confirmed(Execution::Success, Some(false), Rejection::None));
        assert!(!confirmed(Execution::Success, None, Rejection::None));
        assert!(!confirmed(Execution::Error, Some(true), Rejection::None));
        assert_eq!(
            stage(Execution::Success, true, Some(true), Rejection::Finalized).as_str(),
            "finalizedRejected"
        );
    }

    #[test]
    fn the_stage_table_is_total_and_exclusive() {
        for execution in [
            Execution::NotProcessed,
            Execution::Success,
            Execution::Error,
        ] {
            for pooled in [true, false] {
                for finalized in [Some(true), Some(false), None] {
                    for rejection in [
                        Rejection::None,
                        Rejection::Unfinalized,
                        Rejection::Finalized,
                    ] {
                        let s = stage(execution, pooled, finalized, rejection);
                        assert_eq!(s.confirms(), s == SettlementStage::FinalizedSuccess);
                    }
                }
            }
        }
    }
}
