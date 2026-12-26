//! Kani proofs for the production settlement stage. Named `*_tests.rs` so the production partiality
//! audit treats this cfg(kani)-only module as test code.

use super::*;

fn any_execution() -> Execution {
    match kani::any::<u8>() % 3 {
        0 => Execution::NotProcessed,
        1 => Execution::Success,
        _ => Execution::Error,
    }
}

fn any_rejection() -> Rejection {
    match kani::any::<u8>() % 3 {
        0 => Rejection::None,
        1 => Rejection::Unfinalized,
        _ => Rejection::Finalized,
    }
}

fn any_finalized() -> Option<bool> {
    match kani::any::<u8>() % 3 {
        0 => None,
        1 => Some(false),
        _ => Some(true),
    }
}

#[kani::proof]
fn a_rejected_deploy_is_never_confirmed() {
    let execution = any_execution();
    let finalized = any_finalized();
    let rejection = any_rejection();
    let s = stage(execution, kani::any::<bool>(), finalized, rejection);
    if rejection != Rejection::None {
        assert!(!s.confirms());
        assert!(!confirmed(execution, finalized, rejection));
    }
    if equality_guard(rejection) {
        assert_eq!(s, SettlementStage::FinalizedRejected);
    }
}

fn equality_guard(rejection: Rejection) -> bool {
    rejection == Rejection::Finalized
}

#[kani::proof]
fn only_finalized_kept_success_confirms() {
    let execution = any_execution();
    let finalized = any_finalized();
    let rejection = any_rejection();
    let pooled = kani::any::<bool>();
    let s = stage(execution, pooled, finalized, rejection);
    assert_eq!(
        s.confirms(),
        execution == Execution::Success && finalized == Some(true) && rejection == Rejection::None
    );
}

#[kani::proof]
fn the_stage_table_is_total() {
    let s = stage(
        any_execution(),
        kani::any::<bool>(),
        any_finalized(),
        any_rejection(),
    );
    match s {
        SettlementStage::NotProcessed
        | SettlementStage::Pooled
        | SettlementStage::IncludedUnfinalized
        | SettlementStage::FinalityUnknown
        | SettlementStage::FinalizedSuccess
        | SettlementStage::FinalizedError
        | SettlementStage::FinalizedRejected => {}
    }
}
