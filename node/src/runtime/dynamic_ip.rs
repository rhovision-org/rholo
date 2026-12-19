//! Endpoint maintenance for `--dynamic-ip` (issue #769 and its follow-up).
//!
//! A node that guesses its public address at startup can lose reachability when that address
//! changes. Startup discovery (`who_am_i`) is one source of truth; the follow-up adds a second,
//! explicit source: peers report the source IP they observed for the node's authenticated
//! connection through the read-only `ObserveEndpoint` Kademlia RPC.
//!
//! **Security/consensus posture is encoded in the pure [`EndpointPolicy`]:**
//! - peer observation is evidence of the outbound source address, not proof of inbound
//!   reachability; peer-only adoption is not allowed, and distinct self-signed peer ids are cheap;
//! - adoption in place requires both a strict peer quorum over two fresh rounds and corroboration
//!   from the node's own external probe, with the advertised host's family and locality class kept
//!   unchanged;
//! - when the external probe is unavailable or disagrees, the controller logs and holds;
//! - when there is no usable peer observation and the probe reports a different host for two
//!   consecutive probe rounds, the #769 supervisor-restart fallback is requested;
//! - an explicit `--host` never runs this task at all.
//!
//! The maintenance loop is the only writer of the local advertised host. It takes one snapshot of
//! `LocalPeer` before each round, compare-and-swaps `(epoch, host)` on adoption, resets history and
//! applies a cooldown, and checks the stop word immediately before any mutation so shutdown wins.

use std::future::Future;
use std::net::IpAddr;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use rchain_casper::protocol::comm_util::ConnectionsCell;
use rchain_comm::discovery::KademliaRpc;
use rchain_comm::local_peer::LocalPeer;
use rchain_comm::observed_endpoint::{
    EndpointPolicy, ExternalProbe, ObservationOutcome, ObservationRound, PolicyDecision,
    PolicyHold, MAX_OBSERVATION_SAMPLE,
};
use rchain_comm::peer_node::PeerNode;
use rchain_comm::rp::protocol_helper;
use rchain_comm::transport::transport_layer::TransportLayer;
use rchain_comm::who_am_i::ExternalAddressProbe;
use rchain_shared::log::{Log, LogSource};
use tokio::sync::watch;

/// How often the maintenance loop takes an observation round.
pub const OBSERVATION_INTERVAL: Duration = Duration::from_secs(60);
/// External probes are slower/less frequent: one probe round every five observation rounds.
pub const PROBE_EVERY_ROUNDS: u64 = 5;
/// Kept as the external-probe cadence for documentation and existing callers.
pub const DYNAMIC_IP_CHECK_INTERVAL: Duration = Duration::from_secs(5 * 60);
/// Default bound on peers sampled in one observation round.
pub const OBSERVATION_PEER_SAMPLE: usize = MAX_OBSERVATION_SAMPLE;

/// The injected external-address probe. Production passes `probe_external_address(no_upnp)`; tests
/// pass a deterministic sequence.
pub type Probe = Arc<dyn Fn() -> ExternalAddressProbe + Send + Sync>;

/// The injected per-peer observation query.
pub type Observer =
    Arc<dyn Fn(PeerNode) -> Pin<Box<dyn Future<Output = ObservationOutcome> + Send>> + Send + Sync>;

/// The injected post-adoption announcement. Production sends heartbeats and Kademlia pings with the
/// new sender snapshot; tests count calls.
pub type Announcer = Arc<dyn Fn(IpAddr) -> Pin<Box<dyn Future<Output = ()> + Send>> + Send + Sync>;

/// Timing/sample configuration for one maintenance task.
#[derive(Clone, Debug)]
pub struct MaintenanceConfig {
    pub observation_interval: Duration,
    /// Probe every N observation rounds; clamped to at least 1.
    pub probe_every_rounds: u64,
    pub sample_size: usize,
}

impl Default for MaintenanceConfig {
    fn default() -> Self {
        MaintenanceConfig {
            observation_interval: OBSERVATION_INTERVAL,
            probe_every_rounds: PROBE_EVERY_ROUNDS,
            sample_size: OBSERVATION_PEER_SAMPLE,
        }
    }
}

/// The collaborators the maintenance loop uses.
pub struct MaintenanceInputs {
    pub local: LocalPeer,
    pub connections: ConnectionsCell,
    pub observer: Observer,
    pub probe: Probe,
    pub announce: Announcer,
}

/// Why the maintenance loop stopped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MaintenanceOutcome {
    /// The node's stop word arrived.
    Stopped,
    /// No usable peer corroboration and two consecutive probes reported a different host.
    RestartRequested { host: String },
}

/// Pick a bounded, fixed sample of distinct connected peers before any observation is sent.
/// Deterministic rotation by round lets a large connection table be sampled over time.
pub fn select_sample(
    connections: &[PeerNode],
    local_id: &[u8],
    max: usize,
    round: u64,
) -> Vec<PeerNode> {
    let mut peers: Vec<PeerNode> = connections
        .iter()
        .filter(|p| p.key() != local_id)
        .cloned()
        .collect();
    peers.sort_by(|a, b| a.key().cmp(b.key()));
    peers.dedup_by(|a, b| a.id == b.id);
    if peers.is_empty() || max == 0 {
        return Vec::new();
    }
    let take = max.min(peers.len());
    let offset = (round as usize) % peers.len();
    (0..take)
        .map(|i| peers[(offset + i) % peers.len()].clone())
        .collect()
}

fn convert_probe(probe: ExternalAddressProbe) -> ExternalProbe {
    match probe {
        ExternalAddressProbe::Found { source, host } => ExternalProbe::Found { source, host },
        ExternalAddressProbe::Unavailable => ExternalProbe::Unavailable,
    }
}

fn stop_now(stop: &watch::Receiver<bool>) -> bool {
    *stop.borrow()
}

/// Run the observation/probe decision loop until stop or the probe-only restart fallback.
pub async fn maintain_endpoint(
    inputs: MaintenanceInputs,
    config: MaintenanceConfig,
    mut policy: EndpointPolicy,
    mut stop: watch::Receiver<bool>,
    log: Arc<dyn Log>,
) -> MaintenanceOutcome {
    let source = LogSource::new("coop.rchain.node.runtime.DynamicIp");
    let probe_every = config.probe_every_rounds.max(1);
    let mut round: u64 = 0;
    loop {
        tokio::select! {
            _ = tokio::time::sleep(config.observation_interval) => {}
            _ = stop.wait_for(|stop| *stop) => return MaintenanceOutcome::Stopped,
        }
        if stop_now(&stop) {
            return MaintenanceOutcome::Stopped;
        }
        round = round.saturating_add(1);
        let (local_peer, epoch) = inputs.local.snapshot();
        let current_host = local_peer.endpoint.host.clone();
        let connections_snapshot = inputs.connections.read().await.clone();
        let selected = select_sample(
            &connections_snapshot,
            local_peer.id.key(),
            config.sample_size,
            round,
        );
        let mut outcomes = Vec::with_capacity(selected.len());
        for peer in &selected {
            let outcome = (inputs.observer)(peer.clone()).await;
            outcomes.push((peer.id.s_key(), outcome));
        }
        let observations = ObservationRound {
            sample_size: selected.len(),
            outcomes,
        };

        let probe_update = if round.is_multiple_of(probe_every) {
            let probe = inputs.probe.clone();
            match tokio::task::spawn_blocking(move || probe()).await {
                Ok(probe) => Some(convert_probe(probe)),
                Err(e) => {
                    log.error(source, &format!("external-IP probe task failed: {e}"));
                    Some(ExternalProbe::Unavailable)
                }
            }
        } else {
            None
        };
        if stop_now(&stop) {
            return MaintenanceOutcome::Stopped;
        }

        let decision = policy.decide(round, &current_host, epoch, &observations, probe_update);
        match decision {
            PolicyDecision::Idle => {
                log.debug(source, "endpoint maintenance: no change");
            }
            PolicyDecision::Hold(hold) => match hold {
                PolicyHold::ProbeUnavailable {
                    observed: Some(candidate),
                } => log.warn(
                    source,
                    &format!(
                        "peers observed candidate {candidate} but the external IP probe is \
                         unavailable; holding (peer observation is not proof of inbound \
                         reachability)"
                    ),
                ),
                PolicyHold::ProbeUnavailable { observed: None } => log.debug(
                    source,
                    "external IP probe unavailable and no peer candidate; holding",
                ),
                PolicyHold::ProbeDisagreement {
                    observed,
                    probe_host,
                } => log.warn(
                    source,
                    &format!(
                        "observed endpoint {observed:?} disagrees with external probe {probe_host}; \
                         holding without changing the advertised address"
                    ),
                ),
                PolicyHold::AwaitingConfirmation {
                    candidate,
                    rounds,
                    required,
                } => log.info(
                    source,
                    &format!(
                        "observed candidate {candidate} awaiting confirmation ({rounds}/{required})"
                    ),
                ),
                PolicyHold::AwaitingProbeConfirmation {
                    host,
                    rounds,
                    required,
                } => log.info(
                    source,
                    &format!(
                        "external probe reports {host}; awaiting confirmation ({rounds}/{required})"
                    ),
                ),
                PolicyHold::Cooldown { remaining_rounds } => log.info(
                    source,
                    &format!("endpoint adoption cooldown: {remaining_rounds} round(s) remaining"),
                ),
                other => log.debug(source, &format!("endpoint maintenance held: {other:?}")),
            },
            PolicyDecision::AdoptInPlace {
                old_host,
                new_host,
                epoch: decision_epoch,
                agreeing,
                probe_source,
            } => {
                if stop_now(&stop) {
                    return MaintenanceOutcome::Stopped;
                }
                match inputs.local.replace_host(
                    decision_epoch,
                    &old_host,
                    new_host.to_string(),
                ) {
                    Ok((old, new)) => {
                        log.warn(
                            source,
                            &format!(
                                "advertised external IP changed from {old_host} to {new_host} \
                                 (agreed by {agreeing} peers, probe source: {probe_source}); \
                                 adopting in place (identity and ports unchanged)"
                            ),
                        );
                        let announce = inputs.announce.clone();
                        announce(new_host).await;
                        log.debug(
                            source,
                            &format!(
                                "announced endpoint transition {} -> {}",
                                old.endpoint.host, new.endpoint.host
                            ),
                        );
                    }
                    Err(e) => log.warn(
                        source,
                        &format!("endpoint adoption refused by compare-and-swap: {e:?}"),
                    ),
                }
            }
            PolicyDecision::RequestRestart { host } => {
                if stop_now(&stop) {
                    return MaintenanceOutcome::Stopped;
                }
                log.warn(
                    source,
                    &format!(
                        "external IP probe confirmed a change to {host} with no peer corroboration \
                         or disagreement; requesting a supervised restart"
                    ),
                );
                return MaintenanceOutcome::RestartRequested { host };
            }
        }
    }
}

/// Announce an adopted endpoint through the existing authenticated paths, bounded:
/// heartbeats carry the new sender header to connected peers (`handle_messages`/`add_conn` update
/// the connection table by node id), and Kademlia pings update the peers' routing tables.
pub async fn announce_endpoint(
    local: &LocalPeer,
    network_id: &str,
    connections: &ConnectionsCell,
    transport: &dyn TransportLayer,
    kademlia_rpc: &dyn KademliaRpc,
    max_peers: usize,
    log: &dyn Log,
) {
    let source = LogSource::new("coop.rchain.node.runtime.DynamicIp");
    let local_peer = local.peer();
    let peers: Vec<PeerNode> = {
        let snapshot = connections.read().await;
        let mut peers = snapshot.clone();
        peers.sort_by(|a, b| a.key().cmp(b.key()));
        peers.dedup_by(|a, b| a.id == b.id);
        peers.truncate(max_peers);
        peers
    };
    if peers.is_empty() {
        return;
    }
    let heartbeat = protocol_helper::heartbeat(&local_peer, network_id);
    let outcomes = transport.broadcast(&peers, heartbeat).await;
    for (peer, outcome) in peers.iter().zip(outcomes) {
        if let Err(e) = outcome {
            log.debug(
                source,
                &format!(
                    "endpoint heartbeat announcement to {} failed: {e:?}",
                    peer.id
                ),
            );
        }
    }
    let pings = peers.iter().map(|peer| kademlia_rpc.ping(peer));
    let results = futures_util::future::join_all(pings).await;
    for (peer, ok) in peers.iter().zip(results) {
        if !ok {
            log.debug(
                source,
                &format!("endpoint Kademlia announcement to {} failed", peer.id),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Mutex;

    use rchain_comm::local_peer::LocalPeer;
    use rchain_comm::observed_endpoint::{EndpointPolicy, ObservationOutcome};
    use rchain_comm::peer_node::NodeIdentifier;
    use rchain_shared::log::NopLog;
    use rchain_shared::refined::Port;

    fn local(host: &str) -> PeerNode {
        PeerNode::from(
            NodeIdentifier::new(vec![0x01; 32]),
            host.to_string(),
            Port::new(40400),
            Port::new(40404),
        )
    }

    fn peer(byte: u8) -> PeerNode {
        PeerNode::from(
            NodeIdentifier::new(vec![byte; 32]),
            format!("peer-{byte}.example"),
            Port::new(40400),
            Port::new(40404),
        )
    }

    fn connections(peers: Vec<PeerNode>) -> ConnectionsCell {
        Arc::new(tokio::sync::RwLock::new(peers))
    }

    fn fixed_probe(probe: ExternalAddressProbe) -> Probe {
        Arc::new(move || probe.clone())
    }

    fn found(host: &str) -> ExternalAddressProbe {
        ExternalAddressProbe::Found {
            source: "AmazonAWS service".to_string(),
            host: host.to_string(),
        }
    }

    fn fixed_observer(outcome: ObservationOutcome) -> Observer {
        Arc::new(move |_peer| {
            let outcome = outcome.clone();
            Box::pin(async move { outcome })
        })
    }

    fn counting_observer(outcome: ObservationOutcome) -> (Observer, Arc<AtomicUsize>) {
        let calls = Arc::new(AtomicUsize::new(0));
        let calls_for_observer = calls.clone();
        let observer: Observer = Arc::new(move |_peer| {
            calls_for_observer.fetch_add(1, Ordering::SeqCst);
            let outcome = outcome.clone();
            Box::pin(async move { outcome })
        });
        (observer, calls)
    }

    fn counting_announcer() -> (Announcer, Arc<AtomicUsize>) {
        let calls = Arc::new(AtomicUsize::new(0));
        let calls_for_announcer = calls.clone();
        let announce: Announcer = Arc::new(move |_host| {
            calls_for_announcer.fetch_add(1, Ordering::SeqCst);
            Box::pin(async {})
        });
        (announce, calls)
    }

    async fn wait_until(mut cond: impl FnMut() -> bool, what: &str) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while !cond() {
            assert!(
                tokio::time::Instant::now() < deadline,
                "timed out waiting for {what}"
            );
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    }

    fn fast_config() -> MaintenanceConfig {
        MaintenanceConfig {
            observation_interval: Duration::from_millis(1),
            probe_every_rounds: 1,
            sample_size: 8,
        }
    }

    #[test]
    fn select_sample_is_distinct_bounded_and_excludes_self() {
        let local_peer = local("203.0.113.10");
        let mut conns = vec![peer(3), peer(1), peer(2), peer(2), local_peer.clone()];
        conns.push(peer(4));
        let sample = select_sample(&conns, local_peer.id.key(), 3, 0);
        assert_eq!(sample.len(), 3);
        let mut ids: Vec<_> = sample.iter().map(|p| p.id.s_key()).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), 3, "distinct peers only");
        assert!(sample.iter().all(|p| p.id != local_peer.id));
        let rotated = select_sample(&conns, local_peer.id.key(), 3, 1);
        assert_ne!(
            sample.iter().map(|p| p.id.s_key()).collect::<Vec<_>>(),
            rotated.iter().map(|p| p.id.s_key()).collect::<Vec<_>>(),
            "rotation samples different peers across rounds"
        );
    }

    #[tokio::test]
    async fn corroborated_change_adopts_in_place_once_and_announces() {
        let local_handle = LocalPeer::new(local("203.0.113.10"));
        let (announce, announces) = counting_announcer();
        let (observer, observer_calls) =
            counting_observer(ObservationOutcome::Valid("203.0.113.20".parse().unwrap()));
        let (tx, rx) = watch::channel(false);
        let handle = tokio::spawn(maintain_endpoint(
            MaintenanceInputs {
                local: local_handle.clone(),
                connections: connections(vec![peer(2), peer(3), peer(4)]),
                observer,
                probe: fixed_probe(found("203.0.113.20")),
                announce,
            },
            fast_config(),
            EndpointPolicy::with_windows(2, 10, 5),
            rx,
            Arc::new(NopLog),
        ));

        wait_until(
            || local_handle.peer().endpoint.host == "203.0.113.20",
            "in-place adoption",
        )
        .await;
        let peer = local_handle.peer();
        assert_eq!(peer.id, local("x").id, "identity is unchanged");
        assert_eq!(peer.endpoint.tcp_port, Port::new(40400));
        assert_eq!(peer.endpoint.udp_port, Port::new(40404));
        assert!(observer_calls.load(Ordering::SeqCst) >= 6);
        wait_until(|| announces.load(Ordering::SeqCst) >= 1, "announcement").await;
        assert_eq!(
            announces.load(Ordering::SeqCst),
            1,
            "the change is adopted and announced once"
        );

        tx.send(true).unwrap();
        let outcome = tokio::time::timeout(Duration::from_secs(5), handle)
            .await
            .expect("stop must end maintenance")
            .expect("maintenance must not panic");
        assert_eq!(outcome, MaintenanceOutcome::Stopped);
    }

    #[tokio::test]
    async fn unavailable_probe_holds_the_peer_candidate_without_adopting() {
        let local_handle = LocalPeer::new(local("203.0.113.10"));
        let (announce, announces) = counting_announcer();
        let (observer, observer_calls) =
            counting_observer(ObservationOutcome::Valid("203.0.113.20".parse().unwrap()));
        let (tx, rx) = watch::channel(false);
        let handle = tokio::spawn(maintain_endpoint(
            MaintenanceInputs {
                local: local_handle.clone(),
                connections: connections(vec![peer(2), peer(3), peer(4)]),
                observer,
                probe: fixed_probe(ExternalAddressProbe::Unavailable),
                announce,
            },
            fast_config(),
            EndpointPolicy::with_windows(2, 10, 5),
            rx,
            Arc::new(NopLog),
        ));

        wait_until(
            || observer_calls.load(Ordering::SeqCst) >= 12,
            "several observation rounds",
        )
        .await;
        assert_eq!(
            local_handle.peer().endpoint.host,
            "203.0.113.10",
            "peer-only evidence must not move the advertised address"
        );
        assert_eq!(announces.load(Ordering::SeqCst), 0);
        tx.send(true).unwrap();
        let outcome = tokio::time::timeout(Duration::from_secs(5), handle)
            .await
            .expect("stop")
            .expect("no panic");
        assert_eq!(outcome, MaintenanceOutcome::Stopped);
    }

    #[tokio::test]
    async fn probe_disagreement_holds_and_suppresses_the_restart_fallback() {
        let local_handle = LocalPeer::new(local("203.0.113.10"));
        let (announce, announces) = counting_announcer();
        let (observer, observer_calls) =
            counting_observer(ObservationOutcome::Valid("203.0.113.20".parse().unwrap()));
        let (tx, rx) = watch::channel(false);
        let handle = tokio::spawn(maintain_endpoint(
            MaintenanceInputs {
                local: local_handle.clone(),
                connections: connections(vec![peer(2), peer(3), peer(4)]),
                observer,
                probe: fixed_probe(found("203.0.113.99")),
                announce,
            },
            fast_config(),
            EndpointPolicy::with_windows(2, 10, 5),
            rx,
            Arc::new(NopLog),
        ));

        wait_until(
            || observer_calls.load(Ordering::SeqCst) >= 12,
            "disagreement rounds",
        )
        .await;
        assert!(
            !handle.is_finished(),
            "disagreement must not request a restart"
        );
        assert_eq!(local_handle.peer().endpoint.host, "203.0.113.10");
        assert_eq!(announces.load(Ordering::SeqCst), 0);
        tx.send(true).unwrap();
        let outcome = tokio::time::timeout(Duration::from_secs(5), handle)
            .await
            .expect("stop")
            .expect("no panic");
        assert_eq!(outcome, MaintenanceOutcome::Stopped);
    }

    #[tokio::test]
    async fn no_peer_observations_falls_back_to_restart_after_two_probe_rounds() {
        let local_handle = LocalPeer::new(local("203.0.113.10"));
        let (announce, announces) = counting_announcer();
        let (_tx, rx) = watch::channel(false);
        let handle = tokio::spawn(maintain_endpoint(
            MaintenanceInputs {
                local: local_handle.clone(),
                connections: connections(vec![peer(2), peer(3), peer(4)]),
                observer: fixed_observer(ObservationOutcome::Unsupported),
                probe: fixed_probe(found("203.0.113.20")),
                announce,
            },
            fast_config(),
            EndpointPolicy::with_windows(2, 10, 5),
            rx,
            Arc::new(NopLog),
        ));
        let outcome = tokio::time::timeout(Duration::from_secs(5), handle)
            .await
            .expect("the probe-only fallback returns")
            .expect("no panic");
        assert_eq!(
            outcome,
            MaintenanceOutcome::RestartRequested {
                host: "203.0.113.20".to_string()
            }
        );
        assert_eq!(
            local_handle.peer().endpoint.host,
            "203.0.113.10",
            "the probe-only fallback does not mutate in place"
        );
        assert_eq!(announces.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn stop_during_confirmation_wins_before_adoption() {
        let local_handle = LocalPeer::new(local("203.0.113.10"));
        let (announce, _announces) = counting_announcer();
        let (observer, observer_calls) =
            counting_observer(ObservationOutcome::Valid("203.0.113.20".parse().unwrap()));
        let (tx, rx) = watch::channel(false);
        let config = MaintenanceConfig {
            observation_interval: Duration::from_millis(20),
            probe_every_rounds: 1,
            sample_size: 8,
        };
        let handle = tokio::spawn(maintain_endpoint(
            MaintenanceInputs {
                local: local_handle.clone(),
                connections: connections(vec![peer(2), peer(3), peer(4)]),
                observer,
                probe: fixed_probe(found("203.0.113.20")),
                announce,
            },
            config,
            EndpointPolicy::with_windows(2, 10, 5),
            rx,
            Arc::new(NopLog),
        ));
        wait_until(
            || observer_calls.load(Ordering::SeqCst) >= 3,
            "the first confirmation round",
        )
        .await;
        tx.send(true).unwrap();
        let outcome = tokio::time::timeout(Duration::from_secs(5), handle)
            .await
            .expect("stop")
            .expect("no panic");
        assert_eq!(outcome, MaintenanceOutcome::Stopped);
        assert_eq!(
            local_handle.peer().endpoint.host,
            "203.0.113.10",
            "stop must win before a second round can adopt"
        );
    }

    #[derive(Default)]
    struct RecordingTransport {
        sent: Mutex<Vec<(PeerNode, rchain_models::comm::protocol::Protocol)>>,
    }

    #[async_trait::async_trait]
    impl TransportLayer for RecordingTransport {
        async fn send(
            &self,
            peer: &PeerNode,
            msg: rchain_models::comm::protocol::Protocol,
        ) -> rchain_comm::errors::CommErr<()> {
            self.sent.lock().unwrap().push((peer.clone(), msg));
            Ok(())
        }
        async fn broadcast(
            &self,
            peers: &[PeerNode],
            msg: rchain_models::comm::protocol::Protocol,
        ) -> Vec<rchain_comm::errors::CommErr<()>> {
            for peer in peers {
                self.sent.lock().unwrap().push((peer.clone(), msg.clone()));
            }
            peers.iter().map(|_| Ok(())).collect()
        }
        async fn stream(
            &self,
            _peers: &[PeerNode],
            _blob: rchain_comm::transport::chunker::Blob,
        ) -> Vec<rchain_comm::errors::CommErr<()>> {
            Vec::new()
        }
    }

    #[derive(Default)]
    struct RecordingKademlia {
        pings: Mutex<Vec<PeerNode>>,
    }

    #[async_trait::async_trait]
    impl KademliaRpc for RecordingKademlia {
        async fn ping(&self, node: &PeerNode) -> bool {
            self.pings.lock().unwrap().push(node.clone());
            true
        }
        async fn lookup(&self, _key: &[u8], _peer: &PeerNode) -> Vec<PeerNode> {
            Vec::new()
        }
    }

    #[tokio::test]
    async fn announce_endpoint_sends_heartbeat_with_new_sender_and_kademlia_pings() {
        let local_handle = LocalPeer::new(local("203.0.113.20"));
        let conns = connections(vec![peer(3), peer(2), peer(2)]);
        let transport = Arc::new(RecordingTransport::default());
        let rpc = Arc::new(RecordingKademlia::default());
        announce_endpoint(
            &local_handle,
            "testnet",
            &conns,
            transport.as_ref(),
            rpc.as_ref(),
            8,
            &NopLog,
        )
        .await;
        let sent = transport.sent.lock().unwrap();
        assert_eq!(sent.len(), 2, "distinct peers only");
        for (peer, msg) in sent.iter() {
            assert_ne!(peer.id, local_handle.peer().id);
            let sender = rchain_comm::rp::protocol_helper::sender(msg).unwrap();
            assert_eq!(sender.endpoint.host, "203.0.113.20");
            assert_eq!(sender.id, local_handle.peer().id);
        }
        let pings = rpc.pings.lock().unwrap();
        assert_eq!(pings.len(), 2);
        assert!(pings.iter().all(|p| p.id != local_handle.peer().id));
    }
}
