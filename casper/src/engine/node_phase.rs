//! **A shard's phase, as its launch decided it** (HAZOP U20/B47, RCA S7/getting-ready).
//!
//! Before this cell there was no phase at all: `NodeLaunch` chose genesis, recovery or reconnection
//! and then constructed `NodeRunning`, and every surface had to reconstruct "is this node serving?"
//! from a set of unrelated booleans. A syncing node, a node whose recovery had not started, and a
//! running node with a faulted pipeline looked different only because a reader happened to combine
//! the right fields.
//!
//! **Law 132 slice.** `NodePhase` is now a read-only view. The cell holds the phase privately and
//! accepts only a typed [`NodeEvent`] through [`NodePhaseCell::apply`]; there is no public phase
//! setter. A `CatchingUp` event with a known peer tip inside the liveness window is rejected with
//! [`NodeRejectReason::CatchUpWithinWindow`], and a blocked reason is a [`BlockReason`] (its free
//! text, when present, is a non-empty `NonEmptyReason`). Health is read from the phase state rather
//! than from a second flag, so the view and health cannot disagree.
//!
//! The phase is **set by a shard's launch and only by it**. Each shard owns one cell (created in
//! `setup_shard`, carried in `ShardParts`, and cloned to the API, the proposer, launch and the
//! disposition loops); the disposition loops wait for [`NodePhase::Running`] so a start-up re-offer
//! cannot race a recovery into the live DAG, and a propose that arrives while launch is still
//! deciding waits for the decision ([`NodePhaseCell::wait_until_decided`]) instead of answering a
//! healthy boot with a failure. This is not a consensus fact and is not persisted: a restart begins
//! at [`NodePhase::Starting`].
//!
//! **What it does not yet do, said rather than implied:** `Running` is set after the start-up
//! disposition audit is attempted but the audit's drain is bounded, so a row whose parent is
//! missing can still be `Pending` when a shard first reports running. That row is visible (it is the
//! ledger's record) and the periodic stored-body audit withholds readiness for a sustained
//! store/DAG gap; a constructor that refuses to build `Running` with any unsettled row is
//! deliberately not built (U19/B46). The phase is per shard, but `pipeline_faults`,
//! `proposal_isolated`, `orphan_bodies` and `sync_state` remain process-wide; `/health` says which
//! of its readiness terms is per shard and which is not.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use rchain_shared::lock::Unpoison;
use rchain_shared::typed_state::NonEmptyReason;
use tokio::sync::watch;

/// The catch-up confirmation and window constants are the supervisor's; importing them keeps the
/// typed reducer and `catchup::supervise_phase` from drifting.
use crate::engine::catchup::CATCH_UP_ENTER_TICKS;

/// Why a shard is blocked. The free-form variants carry `NonEmptyReason`, so a blank reason is not
/// constructible from a string; the coordinate variants are structured for the status surface.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BlockReason {
    /// The LFS state sync reached its terminal failure. The optional detail is the last failure.
    SyncTerminal { detail: Option<NonEmptyReason> },
    /// The catch-up supervisor spent its stall bound.
    CatchUpStalled {
        supported: i64,
        own: i64,
        peer_tip: i64,
        ticks: u32,
    },
    /// Launch refused with a named reason.
    Launch { detail: NonEmptyReason },
    /// An outstanding durable pipeline fault withholds readiness.
    PipelineFault { outstanding: u64 },
}

impl BlockReason {
    /// Build a launch-reason from text; an empty string becomes the named fallback
    /// `"launch failed"` rather than a blank reason.
    pub fn launch(detail: impl Into<String>) -> Self {
        let detail = detail.into();
        let detail = NonEmptyReason::new(detail)
            .unwrap_or_else(|| NonEmptyReason::new("launch failed").expect("non-empty fallback"));
        Self::Launch { detail }
    }

    /// Build a sync-terminal reason; blank detail is represented as absent.
    pub fn sync_terminal(detail: Option<String>) -> Self {
        Self::SyncTerminal {
            detail: detail.and_then(NonEmptyReason::new),
        }
    }

    /// The human-readable reason published by `/health` and the log.
    pub fn describe(&self) -> String {
        match self {
            BlockReason::SyncTerminal { detail: None } => {
                "LFS state sync is terminal: the approved state could not be restored and the \
                 retries are spent"
                    .to_string()
            }
            BlockReason::SyncTerminal {
                detail: Some(detail),
            } => format!(
                "LFS state sync is terminal: the approved state could not be restored and the \
                 retries are spent: {detail}"
            ),
            BlockReason::CatchUpStalled {
                supported,
                own,
                peer_tip,
                ticks,
            } => format!(
                "catch-up stalled: own validated tip {own} against peer tip {peer_tip} \
                 (quorum-supported {supported}) for {ticks} ticks; a node that cannot close the gap \
                 stops serving rather than reporting `running`"
            ),
            BlockReason::Launch { detail } => detail.to_string(),
            BlockReason::PipelineFault { outstanding } => {
                format!("pipeline fault outstanding: {outstanding}")
            }
        }
    }
}

impl std::fmt::Display for BlockReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.describe())
    }
}

/// Where a shard is in its start-up lifecycle (the read-only view).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NodePhase {
    /// Launch has not yet chosen a path (genesis, sync, reconnection).
    Starting,
    /// The shard is restoring the last finalized state; it serves no chain and proposes nothing.
    Syncing,
    /// **A node whose own validated tip has not caught up** (Law 121, RC-4). The engine runs — it
    /// receives, validates and backfills — but the shard does not serve or propose: its own
    /// validated tip (`own`) is outside the catch-up window of the peer tip it has observed
    /// (`peer_tip`). `peer_tip < 0` is the honest "no peer probe has answered yet" coordinate used
    /// by a joined boot, not a measured tip. `supported` is the quorum-supported height over the
    /// node's own validated messages, kept as a diagnostic coordinate. A `CatchingUp` state with a
    /// known peer tip inside the window is not constructible in the cell (see [`NodeEvent`]).
    CatchingUp {
        supported: i64,
        own: i64,
        peer_tip: i64,
    },
    /// Launch reached the running engine: the DAG is the shard's served chain.
    Running,
    /// Launch refused to serve (a terminal sync failure, or a named launch failure).
    Blocked(BlockReason),
}

impl NodePhase {
    /// The coarse label `/health` publishes.
    pub fn label(&self) -> &'static str {
        match self {
            NodePhase::Starting => "starting",
            NodePhase::Syncing => "syncing",
            NodePhase::CatchingUp { .. } => "catching-up",
            NodePhase::Running => "running",
            NodePhase::Blocked(_) => "blocked",
        }
    }

    /// **Deploy admission is about the pool, not readiness.** `Syncing` and `Blocked` are the two
    /// phases in which telling a client "accepted" would be a promise the node cannot keep: it is
    /// restoring a chain it is not serving, or it has refused to serve. `Starting` is launch still
    /// deciding — the deploy can be pooled and is included when the node reaches `Running`, or
    /// after a sync; refusing it here would turn a millisecond-wide boot window into a client-visible
    /// 503 for a deploy the node was seconds from accepting (the `deploy_is_processed_into_a_block`
    /// integration test hit exactly that window). `/health`'s `ready` is still false in `Starting`;
    /// admission and readiness answer different questions.
    pub fn admits_work(&self) -> bool {
        !matches!(
            self,
            NodePhase::Syncing | NodePhase::CatchingUp { .. } | NodePhase::Blocked(_)
        )
    }

    /// **The fail-closed phase.** An outstanding durable pipeline fault is reported as `Blocked`
    /// whatever the launch cell says; a settled fault returns the cell's phase. The cell keeps its
    /// single writer; this is a derived surface, not a second writer.
    pub fn effective(&self, outstanding: u64) -> NodePhase {
        if outstanding > 0 {
            NodePhase::Blocked(BlockReason::PipelineFault { outstanding })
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
            NodePhase::CatchingUp {
                supported,
                own,
                peer_tip,
            } => vec![
                "catching-up".to_string(),
                format!("own={own}"),
                format!("peer_tip={peer_tip}"),
                format!("supported={supported}"),
            ],
            NodePhase::Running => Vec::new(),
            NodePhase::Blocked(reason) => vec![reason.describe()],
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

/// A typed phase event. There is no "set to any phase" variant: every transition is named and
/// checked by the pure reducer below.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NodeEvent {
    /// An explicit restart/launch reset (the only event that may leave `Blocked`). This is the
    /// process-start path, not an automatic recovery.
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

/// The refusal returned by [`NodePhaseCell::apply`]. It names the reason and the unchanged phase.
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

/// Whether `own` is within the catch-up window of `peer_tip`. Mirrors `catchup::within_window_i64`
/// for non-negative heights; a negative `peer_tip` is the unknown-probe sentinel and is handled by
/// the caller rather than treated as a measured tip.
fn within_window(own: i64, peer_tip: i64) -> bool {
    peer_tip - own <= rchain_block_storage::dag::liveness::LIVENESS_WINDOW
}

/// A catch-up phase with a known peer tip outside the window, or the unknown-probe sentinel.
fn catch_up_legal(_supported: i64, own: i64, peer_tip: i64) -> bool {
    peer_tip < 0 || !within_window(own, peer_tip)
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
                Ok(NodeOutcome::Advanced(NodePhase::CatchingUp {
                    supported,
                    own,
                    peer_tip,
                }))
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
        ) => {
            if catch_up_legal(supported, own, peer_tip) {
                Ok(NodeOutcome::Advanced(NodePhase::CatchingUp {
                    supported,
                    own,
                    peer_tip,
                }))
            } else {
                Err(NodeRejectReason::CatchUpWithinWindow)
            }
        }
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
                Ok(NodeOutcome::Advanced(NodePhase::CatchingUp {
                    supported,
                    own,
                    peer_tip,
                }))
            } else {
                Ok(NodeOutcome::Observed {
                    phase: NodePhase::Running,
                    reason: NodeObserveReason::StaleHysteresis,
                })
            }
        }
        (
            NodePhase::CatchingUp { .. },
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
                Ok(NodeOutcome::Advanced(NodePhase::CatchingUp {
                    supported,
                    own,
                    peer_tip,
                }))
            }
        }
        (_, NodeEvent::Observe { .. }) => Err(NodeRejectReason::WrongPhase),
        (NodePhase::Blocked(_), NodeEvent::Block(_)) => Err(NodeRejectReason::WrongPhase),
        (_, NodeEvent::Block(reason)) => Ok(NodeOutcome::Advanced(NodePhase::Blocked(reason))),
    }
}

/// **One shard's phase cell.** Clone-shared (the `ShardHealth`/`ProposeHealth` pattern): every gate
/// that belongs to the shard holds a clone, and the shard's launch is the only writer. The state
/// lives behind one lock and is published on a `watch` channel; every write goes through
/// [`Self::apply`], which runs the pure [`transition`] and leaves the phase unchanged on a reject.
/// A `watch` channel rather than mutex polling also means a waiter is woken on the transition and
/// cannot miss one between reading the phase and waiting.
#[derive(Clone, Debug)]
pub struct NodePhaseCell {
    state: Arc<Mutex<NodePhase>>,
    tx: watch::Sender<NodePhase>,
}

impl Default for NodePhaseCell {
    fn default() -> Self {
        Self::new()
    }
}

impl NodePhaseCell {
    pub fn new() -> Self {
        let phase = NodePhase::Starting;
        let (tx, _rx) = watch::channel(phase.clone());
        Self {
            state: Arc::new(Mutex::new(phase)),
            tx,
        }
    }

    pub fn phase(&self) -> NodePhase {
        self.state.lock().unpoison().clone()
    }

    /// Apply a typed event. On success the new phase is published and returned; on refusal the
    /// phase is unchanged and the named reason is returned.
    #[must_use]
    pub fn apply(&self, event: NodeEvent) -> Result<NodeOutcome, NodeReject> {
        let mut state = self.state.lock().unpoison();
        match transition(&state, event) {
            Ok(outcome) => {
                let next = outcome.phase().clone();
                let changed = next != *state;
                *state = next.clone();
                if changed {
                    self.tx.send_replace(next);
                }
                Ok(outcome)
            }
            Err(reason) => Err(NodeReject {
                reason,
                phase: state.clone(),
            }),
        }
    }

    /// Apply an observation through the pure supervisor rule and return the typed outcome.
    pub fn observe(
        &self,
        supported: i64,
        own: i64,
        peer_tip: i64,
        stale_ticks: u32,
    ) -> Result<NodeOutcome, NodeReject> {
        self.apply(NodeEvent::Observe {
            supported,
            own,
            peer_tip,
            stale_ticks,
        })
    }

    pub fn is_running(&self) -> bool {
        matches!(self.phase(), NodePhase::Running)
    }

    pub fn admits_work(&self) -> bool {
        self.phase().admits_work()
    }

    /// Block until the shard reaches the running engine. A cell whose writer is gone never reaches
    /// it; the waiter returns rather than hanging a task that can no longer be served.
    pub async fn wait_until_running(&self) {
        let mut rx = self.tx.subscribe();
        loop {
            if matches!(*rx.borrow_and_update(), NodePhase::Running) {
                return;
            }
            if rx.changed().await.is_err() {
                return;
            }
        }
    }

    /// **Wait until the shard is live**: the engine is constructed and is either serving
    /// (`Running`) or catching up (`CatchingUp`), both of which receive, validate and backfill. The
    /// disposition loops use this rather than [`Self::wait_until_running`]: a stored body must be
    /// re-offered while the node is closing its gap, or the gap cannot close (RC-4 item A/C,
    /// 2026-11-21). Returns `false` when the shard is `Blocked` — the fail-closed phase is terminal,
    /// and a loop that swept into it would be servicing a chain the node has refused.
    pub async fn wait_until_live(&self) -> bool {
        let mut rx = self.tx.subscribe();
        loop {
            match &*rx.borrow_and_update() {
                NodePhase::Running | NodePhase::CatchingUp { .. } => return true,
                NodePhase::Blocked(_) => return false,
                NodePhase::Starting | NodePhase::Syncing => {}
            }
            if rx.changed().await.is_err() {
                return false;
            }
        }
    }

    /// How long a propose may wait for launch to decide before it is answered "not ready".
    ///
    /// The proposer stream starts **beside** `node_launch`, not after it (`setup_shard_runtime`
    /// spawns launch and then constructs the stream), so a propose that arrives while a genesis
    /// master is still in its boot repair sees `Starting`. Refusing immediately turned a healthy
    /// boot into a failure for the client; waiting for ever would turn a hung launch into a hung
    /// propose.
    pub const PHASE_DECISION_WAIT: Duration = Duration::from_secs(120);

    /// Wait for launch to leave `Starting` (or for the bounded window to close) and return the
    /// phase a propose should be judged against.
    pub async fn wait_until_decided(&self) -> NodePhase {
        self.wait_until_decided_within(Self::PHASE_DECISION_WAIT)
            .await
    }

    /// The bounded form, public for tests so a decision-wait test does not take two minutes.
    pub async fn wait_until_decided_within(&self, wait: Duration) -> NodePhase {
        let deadline = tokio::time::Instant::now() + wait;
        let mut rx = self.tx.subscribe();
        loop {
            let current = rx.borrow_and_update().clone();
            if !matches!(current, NodePhase::Starting) {
                return current;
            }
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                return current;
            }
            match tokio::time::timeout(remaining, rx.changed()).await {
                Ok(Ok(())) => continue,
                Ok(Err(_)) | Err(_) => return self.phase(),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn running(cell: &NodePhaseCell) {
        assert_eq!(
            cell.apply(NodeEvent::LaunchRunning),
            Ok(NodeOutcome::Advanced(NodePhase::Running))
        );
    }

    #[test]
    fn two_cells_hold_independent_phases() {
        let first = NodePhaseCell::new();
        let second = NodePhaseCell::new();
        running(&first);
        assert!(first.is_running());
        assert!(
            !second.is_running(),
            "a sibling shard must not inherit Running"
        );
        assert_eq!(
            second.apply(NodeEvent::BeginSync),
            Ok(NodeOutcome::Advanced(NodePhase::Syncing))
        );
        assert!(first.is_running(), "and the sibling must not take it down");
        assert_eq!(second.phase(), NodePhase::Syncing);
    }

    #[test]
    fn a_starting_cell_admits_work_but_is_not_running() {
        let cell = NodePhaseCell::new();
        assert!(cell.admits_work());
        assert!(!cell.is_running());
        assert_eq!(
            cell.apply(NodeEvent::Block(BlockReason::sync_terminal(Some(
                "terminal sync".to_string()
            )))),
            Ok(NodeOutcome::Advanced(NodePhase::Blocked(
                BlockReason::SyncTerminal {
                    detail: NonEmptyReason::new("terminal sync")
                }
            )))
        );
        assert!(!cell.admits_work());
        assert_eq!(cell.phase().label(), "blocked");
    }

    /// **A catching-up shard is live and serves nothing** (Law 121, RC-4). It names the height a
    /// reader compares with the peer tip, refuses work, and is not `Running` — the pre-fix state
    /// reported `running`/ready at tip 183 against peers at 306.
    #[test]
    fn a_catching_up_shard_names_its_coordinate_and_serves_nothing() {
        let cell = NodePhaseCell::new();
        let phase = cell
            .apply(NodeEvent::LaunchCatchingUp {
                supported: 198,
                own: 198,
                peer_tip: 335,
            })
            .expect("outside the window is a legal catch-up state")
            .into_phase();
        assert_eq!(phase.label(), "catching-up");
        assert!(!phase.admits_work());
        assert!(!matches!(phase.effective(0), NodePhase::Running));
        assert!(!cell.is_running());
        assert!(!cell.admits_work());
    }

    /// A known peer tip inside the window is not a catch-up state; the typed event is refused and
    /// the phase is unchanged.
    #[test]
    fn a_checked_catch_up_state_is_out_of_window() {
        let cell = NodePhaseCell::new();
        let rejected = cell
            .apply(NodeEvent::LaunchCatchingUp {
                supported: 198,
                own: 198,
                peer_tip: 198,
            })
            .expect_err("within-window catch-up is refused");
        assert_eq!(rejected.reason, NodeRejectReason::CatchUpWithinWindow);
        assert_eq!(rejected.phase, NodePhase::Starting);
        assert_eq!(cell.phase(), NodePhase::Starting);
        // The unknown-probe sentinel is the one legal in-window coordinate.
        assert!(cell
            .apply(NodeEvent::LaunchCatchingUp {
                supported: 0,
                own: 0,
                peer_tip: -1,
            })
            .is_ok());
    }

    /// An event that is not legal from the current phase leaves it unchanged and names why.
    #[test]
    fn an_illegal_phase_transition_is_refused() {
        let cell = NodePhaseCell::new();
        let rejected = cell
            .observe(10, 10, 20, 5)
            .expect_err("cannot observe before running or catching up");
        assert_eq!(rejected.reason, NodeRejectReason::WrongPhase);
        assert_eq!(cell.phase(), NodePhase::Starting);

        running(&cell);
        let rejected = cell
            .apply(NodeEvent::BeginSync)
            .expect_err("running does not begin sync through the starting edge");
        assert_eq!(rejected.reason, NodeRejectReason::WrongPhase);
        assert_eq!(cell.phase(), NodePhase::Running);

        let blocked = cell
            .apply(NodeEvent::Block(BlockReason::launch("terminal")))
            .expect("blocking a running shard is legal")
            .into_phase();
        assert!(matches!(blocked, NodePhase::Blocked(_)));
        let rejected = cell
            .apply(NodeEvent::LaunchRunning)
            .expect_err("blocked is terminal until an explicit restart");
        assert_eq!(rejected.reason, NodeRejectReason::WrongPhase);
        assert_eq!(
            cell.apply(NodeEvent::Restart),
            Ok(NodeOutcome::Advanced(NodePhase::Starting))
        );
    }

    /// The supervisor rule is the same one `catchup::supervise_phase` states: stale below the
    /// confirmation bound keeps running; at the bound it enters catch-up; a current view returns.
    #[test]
    fn the_typed_observer_matches_the_catch_up_supervisor() {
        let cell = NodePhaseCell::new();
        running(&cell);
        assert_eq!(
            cell.observe(10, 10, 20, 1),
            Ok(NodeOutcome::Observed {
                phase: NodePhase::Running,
                reason: NodeObserveReason::StaleHysteresis
            })
        );
        let stale = cell
            .observe(10, 10, 20, CATCH_UP_ENTER_TICKS)
            .unwrap()
            .into_phase();
        assert!(matches!(stale, NodePhase::CatchingUp { .. }));
        assert_eq!(
            cell.observe(10, 10, 10, 1),
            Ok(NodeOutcome::Advanced(NodePhase::Running))
        );
        assert_eq!(
            cell.observe(10, 10, -1, 1).unwrap_err().reason,
            NodeRejectReason::UnknownPeerTip
        );
    }

    /// Health is read from the phase state; a blocked phase's reason is non-empty and is exactly
    /// what health publishes.
    #[test]
    fn health_is_derived_from_phase() {
        let blocked = NodePhase::Blocked(BlockReason::launch("launch refused by test"));
        assert_eq!(
            blocked.health_reasons(),
            vec!["launch refused by test".to_string()]
        );
        assert!(!blocked.health_reasons().is_empty());
        assert_eq!(NodePhase::Running.health_reasons(), Vec::<String>::new());
        let catch_up = NodePhase::CatchingUp {
            supported: 1,
            own: 2,
            peer_tip: 9,
        };
        assert!(catch_up.health_reasons().iter().any(|r| r == "catching-up"));
    }

    #[test]
    fn an_outstanding_pipeline_fault_reports_blocked() {
        let running = NodePhase::Running;
        assert_eq!(running.effective(1).label(), "blocked");
        assert_eq!(running.effective(0), NodePhase::Running);
        assert_eq!(NodePhase::Syncing.effective(2).label(), "blocked");
    }

    /// **A catching-up shard is live for the disposition loops** (RC-4 item A/C). It must receive,
    /// validate and re-offer stored bodies while it closes the gap; a `Blocked` shard is not live.
    #[tokio::test]
    async fn a_catching_up_shard_is_live_and_a_blocked_one_is_not() {
        let cell = NodePhaseCell::new();
        let writer = cell.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(10)).await;
            writer
                .apply(NodeEvent::LaunchCatchingUp {
                    supported: 198,
                    own: 198,
                    peer_tip: 335,
                })
                .expect("outside the window");
        });
        assert!(
            tokio::time::timeout(Duration::from_secs(2), cell.wait_until_live())
                .await
                .expect("a catching-up cell is live")
        );
        let blocked = NodePhaseCell::new();
        blocked
            .apply(NodeEvent::Block(BlockReason::launch("terminal")))
            .expect("blocking is legal");
        assert!(
            !blocked.wait_until_live().await,
            "a blocked shard is not live"
        );
    }

    #[tokio::test]
    async fn apply_wakes_a_decided_waiter() {
        let cell = NodePhaseCell::new();
        let writer = cell.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(10)).await;
            writer
                .apply(NodeEvent::LaunchRunning)
                .expect("launching running is legal");
        });
        let decided = tokio::time::timeout(
            Duration::from_secs(2),
            cell.wait_until_decided_within(Duration::from_secs(1)),
        )
        .await
        .expect("the waiter is woken by the transition");
        assert_eq!(decided, NodePhase::Running);
    }
}
