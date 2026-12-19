//! Periodic external-address checks for `--dynamic-ip` (issue #769).
//!
//! A node that guesses its public address at startup never notices when the host's IP changes: it
//! keeps advertising the stale address, peers cannot reach it, and it stops receiving blocks and
//! sync answers until it is restarted. Because the startup `PeerNode` is copied into `RPConf.local`,
//! the Kademlia RPC client and comm state, the chosen fix is a **restart**, not an in-place address
//! mutation: the watcher logs a confirmed change and asks `main` to drain and exit non-zero so the
//! service manager restarts the node, which re-runs startup discovery and advertises the new address.
//!
//! **A failed probe is not a change.** The startup path falls back to `"localhost"` when every
//! source fails; the watcher must not, or a transient outage would look like an address change and
//! restart the node repeatedly. `ExternalAddressProbe::Unavailable` is retried on the next tick.

use std::sync::Arc;
use std::time::Duration;

use rchain_comm::who_am_i::{AddressCheck, ExternalAddressProbe};
use rchain_shared::log::{Log, LogSource};
use tokio::sync::watch;

/// How often the watcher re-checks the guessed external address. The probe hits two external HTTP
/// services and (when enabled) the local UPnP gateway; five minutes bounds the stale-address window
/// without polling those services aggressively.
pub const DYNAMIC_IP_CHECK_INTERVAL: Duration = Duration::from_secs(5 * 60);

/// The injected external-address probe. Production passes `probe_external_address(no_upnp)`; tests
/// pass a deterministic sequence.
pub type Probe = Arc<dyn Fn() -> ExternalAddressProbe + Send + Sync>;

/// Why the watcher stopped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WatchOutcome {
    /// The node's stop word arrived before a confirmed address change.
    Stopped,
    /// The probed address differs from the advertised one.
    AddressChanged {
        from: String,
        to: String,
        source: String,
    },
}

/// Watch the advertised address until `stop` is requested or a confirmed change is observed.
///
/// Probes run on the blocking pool because external-IP discovery uses blocking `TcpStream` calls.
/// `Unavailable` is logged and retried; it never produces a change.
pub async fn watch_dynamic_ip(
    current_host: String,
    interval: Duration,
    probe: Probe,
    mut stop: watch::Receiver<bool>,
    log: Arc<dyn Log>,
) -> WatchOutcome {
    let log_source = LogSource::new("coop.rchain.node.runtime.DynamicIp");
    loop {
        tokio::select! {
            _ = tokio::time::sleep(interval) => {}
            _ = stop.wait_for(|stop| *stop) => return WatchOutcome::Stopped,
        }
        let probe = probe.clone();
        let probed = match tokio::task::spawn_blocking(move || probe()).await {
            Ok(probed) => probed,
            Err(e) => {
                log.error(log_source, &format!("external-IP probe task failed: {e}"));
                continue;
            }
        };
        match probed.check(&current_host) {
            AddressCheck::Unchanged => {}
            AddressCheck::Unavailable => {
                log.warn(
                    log_source,
                    "could not determine the external IP address (no source answered); retrying",
                );
            }
            AddressCheck::Changed {
                from,
                to,
                source: probe_source,
            } => {
                log.warn(
                    log_source,
                    &format!(
                        "advertised external IP address changed from {from} to {to} (source: \
                         {probe_source}); requesting a restart with the new address"
                    ),
                );
                return WatchOutcome::AddressChanged {
                    from,
                    to,
                    source: probe_source,
                };
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Mutex;

    use rchain_shared::log::NopLog;

    fn sequence_probes(sequence: Vec<ExternalAddressProbe>) -> (Probe, Arc<AtomicUsize>) {
        let sequence = Arc::new(Mutex::new(VecDeque::from(sequence)));
        let calls = Arc::new(AtomicUsize::new(0));
        let calls_for_probe = calls.clone();
        let probe: Probe = Arc::new(move || {
            calls_for_probe.fetch_add(1, Ordering::SeqCst);
            sequence
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or(ExternalAddressProbe::Unavailable)
        });
        (probe, calls)
    }

    fn found(host: &str) -> ExternalAddressProbe {
        ExternalAddressProbe::Found {
            source: "AmazonAWS service".to_string(),
            host: host.to_string(),
        }
    }

    #[tokio::test]
    async fn unavailable_and_unchanged_probes_do_not_request_a_restart() {
        let (tx, rx) = watch::channel(false);
        let (probe, calls) = sequence_probes(vec![
            ExternalAddressProbe::Unavailable,
            found("203.0.113.10"),
            ExternalAddressProbe::Unavailable,
        ]);
        let handle = tokio::spawn(watch_dynamic_ip(
            "203.0.113.10".to_string(),
            Duration::from_millis(1),
            probe,
            rx,
            Arc::new(NopLog),
        ));

        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while calls.load(Ordering::SeqCst) < 3 {
            assert!(
                tokio::time::Instant::now() < deadline,
                "the watcher did not run its probes"
            );
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        assert!(
            !handle.is_finished(),
            "an outage or an unchanged address must not stop the watcher"
        );
        tx.send(true).expect("the watcher holds the receiver");
        let outcome = tokio::time::timeout(Duration::from_secs(5), handle)
            .await
            .expect("the stop word must end the watcher")
            .expect("the watcher must not panic");
        assert_eq!(outcome, WatchOutcome::Stopped);
    }

    #[tokio::test]
    async fn a_confirmed_change_returns_the_old_and_new_addresses() {
        let (_tx, rx) = watch::channel(false);
        let (probe, _calls) = sequence_probes(vec![
            ExternalAddressProbe::Unavailable,
            found("203.0.113.20"),
        ]);
        let outcome = tokio::time::timeout(
            Duration::from_secs(5),
            watch_dynamic_ip(
                "203.0.113.10".to_string(),
                Duration::from_millis(1),
                probe,
                rx,
                Arc::new(NopLog),
            ),
        )
        .await
        .expect("a confirmed change must end the watch");
        assert_eq!(
            outcome,
            WatchOutcome::AddressChanged {
                from: "203.0.113.10".to_string(),
                to: "203.0.113.20".to_string(),
                source: "AmazonAWS service".to_string(),
            }
        );
    }

    #[tokio::test]
    async fn an_already_requested_stop_ends_the_watch_without_probing() {
        let (tx, rx) = watch::channel(false);
        tx.send(true).expect("the watcher holds the receiver");
        let (probe, calls) = sequence_probes(vec![found("203.0.113.20")]);
        let outcome = tokio::time::timeout(
            Duration::from_secs(5),
            watch_dynamic_ip(
                "203.0.113.10".to_string(),
                Duration::from_secs(60 * 60),
                probe,
                rx,
                Arc::new(NopLog),
            ),
        )
        .await
        .expect("a stop must win over the long interval");
        assert_eq!(outcome, WatchOutcome::Stopped);
        assert_eq!(calls.load(Ordering::SeqCst), 0, "no probe after stop");
    }
}
