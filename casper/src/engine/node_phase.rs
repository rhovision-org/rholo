//! **A shard's phase, as its launch decided it** (HAZOP U20/B47, RCA S7/getting-ready).
//!
//! Before this cell there was no phase at all: `NodeLaunch` chose genesis, recovery or reconnection
//! and then constructed `NodeRunning`, and every surface had to reconstruct "is this node serving?"
//! from a set of unrelated booleans. A syncing node, a node whose recovery had not started, and a
//! running node with a faulted pipeline looked different only because a reader happened to combine
//! the right fields.
//!
//! **Law 132 slice.** The pure state shapes and transition live in
//! `rchain_shared::typed::node`; they are re-exported here so existing paths keep working.
//! `NodePhase::CatchingUp` carries a validated `CatchUpCoordinates` (so an in-window catch-up is
//! not constructible), and `BlockReason` is an opaque, always-named reason. The cell holds the
//! phase privately and accepts only a typed [`NodeEvent`] through [`NodePhaseCell::apply`]; there
//! is no public phase setter. Health is read from the phase state rather than from a second flag,
//! so the view and health cannot disagree.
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
use tokio::sync::watch;

pub use rchain_shared::typed::node::{
    apply_phase, transition, within_window, BlockReason, CatchUpCoordinates, NodeEvent,
    NodeObserveReason, NodeOutcome, NodePhase, NodeReject, NodeRejectReason, PhaseUpdate,
    CATCH_UP_ENTER_TICKS, LIVENESS_WINDOW,
};

/// **One shard's phase cell.** Clone-shared (the `ShardHealth`/`ProposeHealth` pattern): every gate
/// that belongs to the shard holds a clone, and the shard's launch is the only writer. The state
/// lives behind one lock and is published on a `watch` channel; every write goes through
/// [`Self::apply`], which runs the pure [`apply_phase`] transition and leaves the phase unchanged on
/// a reject. A `watch` channel rather than mutex polling also means a waiter is woken on the
/// transition and cannot miss one between reading the phase and waiting.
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
    pub fn apply(&self, event: NodeEvent) -> Result<NodeOutcome, NodeReject> {
        let mut state = self.state.lock().unpoison();
        match apply_phase(&state, event) {
            Ok(PhaseUpdate { outcome, changed }) => {
                if changed {
                    let next = outcome.phase().clone();
                    *state = next.clone();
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
                NodePhase::Running | NodePhase::CatchingUp(_) => return true,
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

    fn catching_up(supported: i64, own: i64, peer_tip: i64) -> NodePhase {
        NodePhase::CatchingUp(
            CatchUpCoordinates::try_new(supported, own, peer_tip).expect("out of window"),
        )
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
                BlockReason::sync_terminal(Some("terminal sync".to_string()))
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
        assert!(matches!(stale, NodePhase::CatchingUp(_)));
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
        let catch_up = catching_up(1, 2, 9);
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
