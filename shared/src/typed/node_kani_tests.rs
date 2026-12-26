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
        _ => NodePhase::Blocked(any_block_reason()),
    }
}

fn any_block_reason() -> BlockReason {
    match kani::any::<u8>() % 7 {
        0 => BlockReason::launch("proof-block"),
        1 => BlockReason::launch(""),
        2 => BlockReason::own_record("proof-own-record"),
        3 => BlockReason::sync_terminal(Some("proof-sync".to_string())),
        4 => BlockReason::sync_terminal(None),
        5 => BlockReason::catch_up_stalled(0, 10, 20, 2),
        _ => BlockReason::pipeline_fault(1),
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
        _ => NodeEvent::Block(any_block_reason()),
    }
}

#[kani::proof]
fn node_transition_preserves_state_invariants() {
    let current = any_phase();
    let event = any_event();
    let outcome = transition(&current, event.clone());
    match outcome {
        Ok(outcome) => {
            if matches!(event, NodeEvent::Restart) {
                assert_eq!(
                    outcome.phase(),
                    &NodePhase::Starting,
                    "restart is the only exit to starting from every phase"
                );
            }
            if matches!(event, NodeEvent::Block(_)) {
                assert!(
                    matches!(outcome.phase(), NodePhase::Blocked(_)),
                    "Block always enters Blocked from a non-blocked phase"
                );
            }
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
            // A refusal leaves the caller's phase untouched; no state is produced. The accepted
            // events are checked positively: `Restart` is accepted from every phase, and `Block`
            // is accepted from every non-blocked phase, so neither may be refused here.
            assert!(
                !matches!(event, NodeEvent::Restart),
                "restart is accepted from every phase"
            );
            assert!(
                !matches!(event, NodeEvent::Block(_)) || matches!(current, NodePhase::Blocked(_)),
                "Block is refused only from Blocked"
            );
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
    // Formatting arbitrary coordinates/reasons into `Vec<String>` is not a bounded CBMC
    // obligation; the symbolic transition harness covers every phase and reason shape, and the
    // Rust unit test `typed::node::tests::health_is_derived_from_phase` checks every reason
    // constructor's exact projection. Here Kani proves the phase-to-health direction for the
    // unformatted terminals.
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
