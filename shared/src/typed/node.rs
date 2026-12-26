//! Law 132 — the shard lifecycle as an indexed typed state machine.
//!
//! This is the production transition kernel used by `casper::engine::node_phase::NodePhaseCell`.
//! The cell holds one `NodePhase` behind its lock and calls [`transition`] for every event; this
//! module owns the state shapes, the validated constructors and the health projection.
//!
//! Invalid states are not constructible:
//!
//! * a `CatchingUp` phase carries [`CatchUpCoordinates`], whose private fields are checked so the
//!   coordinates are outside the liveness window (or the `peer_tip < 0` unknown-probe sentinel);
//! * a `Blocked` phase carries an opaque [`BlockReason`] whose constructors only accept a named,
//!   non-empty reason;
//! * an observation that changes nothing returns a named [`NodeObserveReason`], never an unnamed
//!   no-op.

use crate::typed_state::NonEmptyReason;

/// The liveness window (`LIVENESS_WINDOW` in `block-storage/src/dag/liveness.rs`).
pub const LIVENESS_WINDOW: i64 = 5;

/// The two consecutive stale observations required before entering catch-up
/// (`CATCH_UP_ENTER_TICKS` in `casper/src/engine/catchup.rs`).
pub const CATCH_UP_ENTER_TICKS: u32 = 2;

/// Whether `own` is within the catch-up window of `peer_tip`.
///
/// The subtraction is done in `i128` so no pair of `i64` coordinates can overflow the predicate.
/// A negative `peer_tip` is the unknown-probe sentinel and is not treated as a measured peer tip.
pub fn within_window(own: i64, peer_tip: i64) -> bool {
    peer_tip >= 0 && i128::from(peer_tip) - i128::from(own) <= i128::from(LIVENESS_WINDOW)
}

/// Why a shard is blocked. The variants are private; callers construct one through the named
/// constructors below and read its description or structured coordinates through accessors.
#[derive(Clone, Debug, PartialEq, Eq)]
enum BlockReasonKind {
    SyncTerminal {
        detail: Option<NonEmptyReason>,
    },
    CatchUpStalled {
        supported: i64,
        own: i64,
        peer_tip: i64,
        ticks: u32,
    },
    Launch {
        detail: NonEmptyReason,
    },
    /// The durable own signed-record could not be read or retired after its bounded retries.
    OwnRecord {
        detail: NonEmptyReason,
    },
    PipelineFault {
        outstanding: u64,
    },
}

/// An opaque, always-named reason a shard is blocked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlockReason {
    kind: BlockReasonKind,
}

impl BlockReason {
    /// Build a launch-reason from text; an empty string becomes the named fallback
    /// `"launch failed"` rather than a blank reason.
    pub fn launch(detail: impl Into<String>) -> Self {
        let detail = detail.into();
        let detail = if detail.is_empty() {
            "launch failed".to_string()
        } else {
            detail
        };
        Self {
            kind: BlockReasonKind::Launch {
                detail: NonEmptyReason::or_fallback(detail),
            },
        }
    }

    /// Build a sync-terminal reason; blank detail is represented as absent.
    pub fn sync_terminal(detail: Option<String>) -> Self {
        Self {
            kind: BlockReasonKind::SyncTerminal {
                detail: detail.and_then(NonEmptyReason::new),
            },
        }
    }

    /// The catch-up supervisor spent its stall bound at these coordinates.
    pub fn catch_up_stalled(supported: i64, own: i64, peer_tip: i64, ticks: u32) -> Self {
        Self {
            kind: BlockReasonKind::CatchUpStalled {
                supported,
                own,
                peer_tip,
                ticks,
            },
        }
    }

    /// The own-record reconciler could not read or retire the durable own sequence record; the
    /// proposer cannot safely sign below it, so the shard stops loudly with this named reason.
    pub fn own_record(detail: impl Into<String>) -> Self {
        let detail = detail.into();
        let detail = if detail.is_empty() {
            "own record reconciliation failed".to_string()
        } else {
            detail
        };
        Self {
            kind: BlockReasonKind::OwnRecord {
                detail: NonEmptyReason::or_fallback(detail),
            },
        }
    }

    /// An outstanding durable pipeline fault withholds readiness.
    pub fn pipeline_fault(outstanding: u64) -> Self {
        Self {
            kind: BlockReasonKind::PipelineFault { outstanding },
        }
    }

    /// The human-readable reason published by `/health` and the log.
    pub fn describe(&self) -> String {
        match &self.kind {
            BlockReasonKind::SyncTerminal { detail: None } => {
                "LFS state sync is terminal: the approved state could not be restored and the \
                 retries are spent"
                    .to_string()
            }
            BlockReasonKind::SyncTerminal {
                detail: Some(detail),
            } => format!(
                "LFS state sync is terminal: the approved state could not be restored and the \
                 retries are spent: {detail}"
            ),
            BlockReasonKind::CatchUpStalled {
                supported,
                own,
                peer_tip,
                ticks,
            } => format!(
                "catch-up stalled: own validated tip {own} against peer tip {peer_tip} \
                 (quorum-supported {supported}) for {ticks} ticks; a node that cannot close the gap \
                 stops serving rather than reporting `running`"
            ),
            BlockReasonKind::Launch { detail } => detail.to_string(),
            BlockReasonKind::OwnRecord { detail } => {
                format!("own record reconciliation failed: {detail}")
            }
            BlockReasonKind::PipelineFault { outstanding } => {
                format!("pipeline fault outstanding: {outstanding}")
            }
        }
    }

    /// Whether this reason is an outstanding durable pipeline fault.
    pub fn outstanding_pipeline_faults(&self) -> Option<u64> {
        match &self.kind {
            BlockReasonKind::PipelineFault { outstanding } => Some(*outstanding),
            _ => None,
        }
    }
}

impl std::fmt::Display for BlockReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.describe())
    }
}

/// The coordinates of a catch-up phase. Construction validates the window invariant, so an
/// in-window `CatchingUp` is not a value this type can hold.
///
/// ```compile_fail
/// // Fields are private and `try_new` is the only constructor.
/// let _ = rchain_shared::typed::node::CatchUpCoordinates {
///     supported: 0,
///     own: 10,
///     peer_tip: 10,
/// };
/// ```
///
/// ```compile_fail
/// // An in-window value is refused by the checked constructor; there is no unchecked literal.
/// let _ = rchain_shared::typed::node::NodePhase::CatchingUp { supported: 0, own: 10, peer_tip: 10 };
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CatchUpCoordinates {
    supported: i64,
    own: i64,
    peer_tip: i64,
}

impl CatchUpCoordinates {
    /// Build catch-up coordinates. `peer_tip < 0` is the unknown-probe sentinel; otherwise the
    /// peer tip must be outside the liveness window of `own`.
    pub fn try_new(supported: i64, own: i64, peer_tip: i64) -> Result<Self, NodeRejectReason> {
        if peer_tip < 0 || !within_window(own, peer_tip) {
            Ok(Self {
                supported,
                own,
                peer_tip,
            })
        } else {
            Err(NodeRejectReason::CatchUpWithinWindow)
        }
    }

    pub fn supported(&self) -> i64 {
        self.supported
    }

    pub fn own(&self) -> i64 {
        self.own
    }

    pub fn peer_tip(&self) -> i64 {
        self.peer_tip
    }

    /// The invariant, re-checked by proof harnesses and tests.
    pub fn is_out_of_window(&self) -> bool {
        self.peer_tip < 0 || !within_window(self.own, self.peer_tip)
    }
}

/// Where a shard is in its start-up lifecycle (the read-only view).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NodePhase {
    /// Launch has not yet chosen a path (genesis, sync, reconnection).
    Starting,
    /// The shard is restoring the last finalized state; it serves no chain and proposes nothing.
    Syncing,
    /// The shard's own validated tip is outside the catch-up window of the observed peer tip.
    /// The coordinates are validated; an in-window value cannot be constructed.
    CatchingUp(CatchUpCoordinates),
    /// Launch reached the running engine: the DAG is the shard's served chain.
    Running,
    /// Launch refused to serve with a named reason.
    Blocked(BlockReason),
}

impl NodePhase {
    /// The coarse label `/health` publishes.
    pub fn label(&self) -> &'static str {
        match self {
            NodePhase::Starting => "starting",
            NodePhase::Syncing => "syncing",
            NodePhase::CatchingUp(_) => "catching-up",
            NodePhase::Running => "running",
            NodePhase::Blocked(_) => "blocked",
        }
    }

    /// Deploy admission is about the pool, not readiness.
    pub fn admits_work(&self) -> bool {
        !matches!(
            self,
            NodePhase::Syncing | NodePhase::CatchingUp(_) | NodePhase::Blocked(_)
        )
    }

    /// The fail-closed phase: an outstanding durable pipeline fault is reported as `Blocked`
    /// whatever the cell says; a settled fault returns the cell's phase.
    pub fn effective(&self, outstanding: u64) -> NodePhase {
        if outstanding > 0 {
            NodePhase::Blocked(BlockReason::pipeline_fault(outstanding))
        } else {
            self.clone()
        }
    }

    /// Health derived from the phase itself. A blocked phase always names its reason; a
    /// catching-up phase publishes the coordinates it is comparing.
    pub fn health_reasons(&self) -> Vec<String> {
        match self {
            NodePhase::Starting => vec!["starting".to_string()],
            NodePhase::Syncing => vec!["syncing".to_string()],
            NodePhase::CatchingUp(c) => vec![
                "catching-up".to_string(),
                format!("own={}", c.own()),
                format!("peer_tip={}", c.peer_tip()),
                format!("supported={}", c.supported()),
            ],
            NodePhase::Running => Vec::new(),
            NodePhase::Blocked(reason) => vec![reason.describe()],
        }
    }

    /// The validated catch-up coordinates, when this phase is catching up.
    pub fn catch_up(&self) -> Option<&CatchUpCoordinates> {
        match self {
            NodePhase::CatchingUp(c) => Some(c),
            _ => None,
        }
    }
}

/// Why a typed phase event was refused. The phase is left unchanged when this is returned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NodeRejectReason {
    /// The event is not legal from the current phase.
    WrongPhase,
    /// A catch-up transition was requested with a known peer tip inside the liveness window.
    CatchUpWithinWindow,
    /// An observation arrived before any peer tip was known.
    UnknownPeerTip,
}

/// A typed phase event. There is no "set to any phase" variant.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NodeEvent {
    /// An explicit restart/launch reset (the only event that may leave `Blocked`).
    Restart,
    /// Begin restoring/syncing from the starting phase.
    BeginSync,
    /// The sync completed at the named coordinates: current enters Running, stale enters catch-up.
    SyncComplete {
        supported: i64,
        own: i64,
        peer_tip: i64,
    },
    /// Launch reached the running engine.
    LaunchRunning,
    /// Launch restored below its peers and enters catch-up with the named coordinates.
    LaunchCatchingUp {
        supported: i64,
        own: i64,
        peer_tip: i64,
    },
    /// A catch-up supervisor observation (the pure form of `catchup::supervise_phase`).
    Observe {
        supported: i64,
        own: i64,
        peer_tip: i64,
        stale_ticks: u32,
    },
    /// Enter the terminal blocked phase with a typed reason.
    Block(BlockReason),
}

/// The refusal returned by the phase cell. It names the reason and the unchanged phase.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NodeReject {
    pub reason: NodeRejectReason,
    pub phase: NodePhase,
}

/// Why an observation left a running shard running. A no-op is still an observable outcome.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NodeObserveReason {
    PeerCurrent,
    StaleHysteresis,
}

impl NodeObserveReason {
    pub fn text(self) -> &'static str {
        match self {
            NodeObserveReason::PeerCurrent => "peer-current",
            NodeObserveReason::StaleHysteresis => "stale-hysteresis",
        }
    }
}

/// A legal phase event either advances the phase or returns an explicitly named observation that
/// changed nothing. There is no unnamed no-op branch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NodeOutcome {
    Advanced(NodePhase),
    Observed {
        phase: NodePhase,
        reason: NodeObserveReason,
    },
}

impl NodeOutcome {
    pub fn phase(&self) -> &NodePhase {
        match self {
            NodeOutcome::Advanced(phase) | NodeOutcome::Observed { phase, .. } => phase,
        }
    }

    pub fn into_phase(self) -> NodePhase {
        match self {
            NodeOutcome::Advanced(phase) | NodeOutcome::Observed { phase, .. } => phase,
        }
    }
}

/// The pure transition function over the read-only view. A legal `CatchingUp` event validates its
/// coordinates; an illegal one returns `Err` and leaves the state untouched.
pub fn transition(current: &NodePhase, event: NodeEvent) -> Result<NodeOutcome, NodeRejectReason> {
    match (current, event) {
        (_, NodeEvent::Restart) => Ok(NodeOutcome::Advanced(NodePhase::Starting)),
        (NodePhase::Starting, NodeEvent::BeginSync) => {
            Ok(NodeOutcome::Advanced(NodePhase::Syncing))
        }
        (_, NodeEvent::BeginSync) => Err(NodeRejectReason::WrongPhase),
        (NodePhase::Blocked(_), NodeEvent::LaunchRunning) => Err(NodeRejectReason::WrongPhase),
        (_, NodeEvent::LaunchRunning) => Ok(NodeOutcome::Advanced(NodePhase::Running)),
        (
            NodePhase::Syncing,
            NodeEvent::SyncComplete {
                supported,
                own,
                peer_tip,
            },
        ) => {
            if peer_tip < 0 {
                Err(NodeRejectReason::UnknownPeerTip)
            } else if within_window(own, peer_tip) {
                Ok(NodeOutcome::Advanced(NodePhase::Running))
            } else {
                Ok(NodeOutcome::Advanced(NodePhase::CatchingUp(
                    CatchUpCoordinates::try_new(supported, own, peer_tip)?,
                )))
            }
        }
        (_, NodeEvent::SyncComplete { .. }) => Err(NodeRejectReason::WrongPhase),
        (
            NodePhase::Blocked(_),
            NodeEvent::LaunchCatchingUp {
                supported,
                own,
                peer_tip,
            },
        ) => {
            let _ = (supported, own, peer_tip);
            Err(NodeRejectReason::WrongPhase)
        }
        (
            _,
            NodeEvent::LaunchCatchingUp {
                supported,
                own,
                peer_tip,
            },
        ) => Ok(NodeOutcome::Advanced(NodePhase::CatchingUp(
            CatchUpCoordinates::try_new(supported, own, peer_tip)?,
        ))),
        (
            NodePhase::Running,
            NodeEvent::Observe {
                supported,
                own,
                peer_tip,
                stale_ticks,
            },
        ) => {
            if peer_tip < 0 {
                Err(NodeRejectReason::UnknownPeerTip)
            } else if within_window(own, peer_tip) {
                Ok(NodeOutcome::Observed {
                    phase: NodePhase::Running,
                    reason: NodeObserveReason::PeerCurrent,
                })
            } else if stale_ticks >= CATCH_UP_ENTER_TICKS {
                Ok(NodeOutcome::Advanced(NodePhase::CatchingUp(
                    CatchUpCoordinates::try_new(supported, own, peer_tip)?,
                )))
            } else {
                Ok(NodeOutcome::Observed {
                    phase: NodePhase::Running,
                    reason: NodeObserveReason::StaleHysteresis,
                })
            }
        }
        (
            NodePhase::CatchingUp(_),
            NodeEvent::Observe {
                supported,
                own,
                peer_tip,
                ..
            },
        ) => {
            if peer_tip < 0 {
                Err(NodeRejectReason::UnknownPeerTip)
            } else if within_window(own, peer_tip) {
                Ok(NodeOutcome::Advanced(NodePhase::Running))
            } else {
                Ok(NodeOutcome::Advanced(NodePhase::CatchingUp(
                    CatchUpCoordinates::try_new(supported, own, peer_tip)?,
                )))
            }
        }
        (_, NodeEvent::Observe { .. }) => Err(NodeRejectReason::WrongPhase),
        (NodePhase::Blocked(_), NodeEvent::Block(_)) => Err(NodeRejectReason::WrongPhase),
        (_, NodeEvent::Block(reason)) => Ok(NodeOutcome::Advanced(NodePhase::Blocked(reason))),
    }
}

/// The pure result of applying an event to a phase. `changed` is true only when the phase value
/// moves; an observation with the same phase is still a named outcome but does not publish.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PhaseUpdate {
    pub outcome: NodeOutcome,
    pub changed: bool,
}

/// Apply a typed event to a phase without any lock or channel. The production cell calls this
/// under its lock and publishes only when `changed` is true.
pub fn apply_phase(current: &NodePhase, event: NodeEvent) -> Result<PhaseUpdate, NodeRejectReason> {
    let outcome = transition(current, event)?;
    let changed = outcome.phase() != current;
    Ok(PhaseUpdate { outcome, changed })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn catch_up(supported: i64, own: i64, peer_tip: i64) -> NodePhase {
        NodePhase::CatchingUp(CatchUpCoordinates::try_new(supported, own, peer_tip).unwrap())
    }

    #[test]
    fn an_in_window_catch_up_cannot_be_constructed() {
        assert_eq!(
            CatchUpCoordinates::try_new(10, 10, 10),
            Err(NodeRejectReason::CatchUpWithinWindow)
        );
        assert!(CatchUpCoordinates::try_new(10, 10, 20)
            .unwrap()
            .is_out_of_window());
        assert!(CatchUpCoordinates::try_new(0, 0, -1)
            .unwrap()
            .is_out_of_window());
    }

    #[test]
    fn within_window_is_total_at_the_edges() {
        assert!(within_window(i64::MAX, i64::MAX - 1));
        assert!(!within_window(i64::MIN, i64::MAX));
        assert!(!within_window(0, -1));
    }

    #[test]
    fn transition_matches_the_previous_table() {
        assert_eq!(
            transition(&NodePhase::Starting, NodeEvent::BeginSync),
            Ok(NodeOutcome::Advanced(NodePhase::Syncing))
        );
        assert_eq!(
            transition(
                &NodePhase::Running,
                NodeEvent::Observe {
                    supported: 10,
                    own: 10,
                    peer_tip: 10,
                    stale_ticks: 0
                }
            ),
            Ok(NodeOutcome::Observed {
                phase: NodePhase::Running,
                reason: NodeObserveReason::PeerCurrent
            })
        );
        assert_eq!(
            transition(
                &NodePhase::Running,
                NodeEvent::Observe {
                    supported: 10,
                    own: 10,
                    peer_tip: 20,
                    stale_ticks: CATCH_UP_ENTER_TICKS
                }
            ),
            Ok(NodeOutcome::Advanced(catch_up(10, 10, 20)))
        );
        assert_eq!(
            transition(
                &catch_up(10, 10, 20),
                NodeEvent::Observe {
                    supported: 10,
                    own: 10,
                    peer_tip: 10,
                    stale_ticks: 0
                }
            ),
            Ok(NodeOutcome::Advanced(NodePhase::Running))
        );
        assert_eq!(
            transition(
                &NodePhase::Starting,
                NodeEvent::LaunchCatchingUp {
                    supported: 10,
                    own: 10,
                    peer_tip: 10
                }
            ),
            Err(NodeRejectReason::CatchUpWithinWindow)
        );
        assert_eq!(
            transition(
                &NodePhase::Blocked(BlockReason::launch("terminal")),
                NodeEvent::LaunchRunning
            ),
            Err(NodeRejectReason::WrongPhase)
        );
    }

    #[test]
    fn blocked_reason_is_named_and_nonempty() {
        let reason = BlockReason::launch("");
        assert_eq!(reason.describe(), "launch failed");
        assert!(!BlockReason::sync_terminal(Some("".into()))
            .describe()
            .is_empty());
        assert_eq!(
            BlockReason::pipeline_fault(2).outstanding_pipeline_faults(),
            Some(2)
        );
    }

    #[test]
    fn health_is_derived_from_phase() {
        assert!(NodePhase::Running.health_reasons().is_empty());
        assert_eq!(
            NodePhase::Starting.health_reasons(),
            vec!["starting".to_string()]
        );
        assert_eq!(
            NodePhase::Syncing.health_reasons(),
            vec!["syncing".to_string()]
        );
        let catching = catch_up(1, 2, 9).health_reasons();
        assert_eq!(catching.len(), 4);
        assert_eq!(catching[0], "catching-up");
        assert!(catching.iter().all(|reason| !reason.is_empty()));
        for reason in [
            BlockReason::launch("launch refused by test"),
            BlockReason::launch(""),
            BlockReason::own_record("own record could not be retired"),
            BlockReason::sync_terminal(Some("sync terminal".to_string())),
            BlockReason::sync_terminal(None),
            BlockReason::catch_up_stalled(0, 10, 20, 2),
            BlockReason::pipeline_fault(2),
        ] {
            let described = reason.describe();
            assert!(!described.is_empty());
            assert_eq!(
                NodePhase::Blocked(reason).health_reasons(),
                vec![described],
                "health is exactly the blocked reason's projection"
            );
        }
    }
}

#[cfg(kani)]
#[path = "node_kani_tests.rs"]
mod proofs;
