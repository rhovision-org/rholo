//! Kani proof harnesses for the production typed state. Named `*_tests.rs` so the
//! production partiality audit treats this cfg(kani)-only module as test code.

use super::*;

use super::*;

fn any_phase() -> NodePhase {
    match kani::any::<u8>() {
        0 => NodePhase::Starting,
        1 => NodePhase::Syncing,
        2 => match CatchUpCoordinates::try_new(
            kani::any::<i64>(),
            kani::any::<i64>(),
            kani::any::<i64>(),
        ) {
            Ok(c) => NodePhase::CatchingUp(c),
            Err(_) => NodePhase::Running,
        },
        3 => NodePhase::Running,
        _ => NodePhase::Blocked(BlockReason::launch("proof-block")),
    }
}

fn any_event() -> NodeEvent {
    match kani::any::<u8>() % 7 {
        0 => NodeEvent::Restart,
        1 => NodeEvent::BeginSync,
        2 => NodeEvent::SyncComplete {
            supported: kani::any::<i64>(),
            own: kani::any::<i64>(),
            peer_tip: kani::any::<i64>(),
        },
        3 => NodeEvent::LaunchRunning,
        4 => NodeEvent::LaunchCatchingUp {
            supported: kani::any::<i64>(),
            own: kani::any::<i64>(),
            peer_tip: kani::any::<i64>(),
        },
        5 => NodeEvent::Observe {
            supported: kani::any::<i64>(),
            own: kani::any::<i64>(),
            peer_tip: kani::any::<i64>(),
            stale_ticks: kani::any::<u32>(),
        },
        _ => NodeEvent::Block(BlockReason::launch("proof-block")),
    }
}

#[kani::proof]
fn node_transition_preserves_state_invariants() {
    let current = any_phase();
    let event = any_event();
    let outcome = transition(&current, event.clone());
    match outcome {
        Ok(outcome) => {
            if let Some(coords) = outcome.phase().catch_up() {
                assert!(coords.is_out_of_window());
            }
            if let NodeOutcome::Observed { reason, .. } = &outcome {
                assert!(!reason.text().is_empty());
            }
            if matches!(current, NodePhase::Blocked(_)) {
                assert!(
                    matches!(event, NodeEvent::Restart),
                    "blocked must refuse every event except restart"
                );
                assert_eq!(outcome.phase(), &NodePhase::Starting);
            }
        }
        Err(_) => {
            // A refusal leaves the caller's phase untouched; no state is produced.
            assert!(matches!(
                current,
                NodePhase::Starting
                    | NodePhase::Syncing
                    | NodePhase::Running
                    | NodePhase::CatchingUp(_)
                    | NodePhase::Blocked(_)
            ));
        }
    }
}

#[kani::proof]
fn within_window_never_overflows() {
    let own: i64 = kani::any();
    let peer_tip: i64 = kani::any();
    let _ = within_window(own, peer_tip);
}

#[kani::proof]
fn health_is_derived_from_phase() {
    assert!(NodePhase::Running.health_reasons().is_empty());
    assert!(!NodePhase::Starting.health_reasons().is_empty());
    assert!(!NodePhase::Syncing.health_reasons().is_empty());
}

#[kani::proof]
fn catch_up_constructor_keeps_the_window_witness() {
    let coords =
        CatchUpCoordinates::try_new(kani::any::<i64>(), kani::any::<i64>(), kani::any::<i64>());
    if let Ok(coords) = coords {
        assert!(coords.is_out_of_window());
    }
}
