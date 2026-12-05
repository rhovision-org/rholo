//! The outbox worker's state machine (#688 A6/D6).
//!
//! One sequential loop. Each tick scans a bounded window of finalized heights, writes a `Pending`
//! delivery record for every intent the ledger has not seen (durably, before any I/O), then attempts
//! the pending records one at a time. A transient failure keeps the record `Pending` and retries
//! under the same operation key after a deterministic backoff; a peer refusal is terminal.
//!
//! There is deliberately no concurrency per operation key. A single loop means one attempt can be in
//! flight for a key at a time, which is the exclusion the retry identity needs, and it keeps the
//! number of open CapTP sessions bounded by construction. The loop is also the only writer, so the
//! ledger needs no per-key lock.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::sync::watch;

use super::ledger::{DeliveryRecord, DeliveryState, OutboxLedger, ScanMarker};
use super::{CommittedIntent, OutboxDelivery, OutboxSink, OutboxSinkError, OutboxSource};

/// The worker's tick and retry policy.
#[derive(Clone, Debug)]
pub struct OutboxWorkerConfig {
    /// How many trailing finalized heights one scan reads.
    pub scan_window: usize,
    /// How many pending deliveries one tick attempts.
    pub max_deliveries_per_tick: usize,
    /// How long one foreign delivery may take before it is treated as an ambiguous failure.
    pub delivery_timeout: Duration,
    /// The pause between ticks.
    pub poll_interval: Duration,
}

impl Default for OutboxWorkerConfig {
    fn default() -> Self {
        OutboxWorkerConfig {
            scan_window: 256,
            max_deliveries_per_tick: 32,
            delivery_timeout: Duration::from_secs(10),
            poll_interval: Duration::from_secs(30),
        }
    }
}

/// What one tick did, for the node's log and the admin route.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TickReport {
    /// How many committed intents the scan returned (including ones already recorded).
    pub scanned: usize,
    /// How many new `Pending` records were written.
    pub new_pending: usize,
    pub delivered: usize,
    pub refused: usize,
    /// Pending records that were retried or held this tick.
    pub retried: usize,
    /// Non-fatal problems (a scan or ledger error that the next tick will retry).
    pub errors: Vec<String>,
}

/// The worker. Owned by the node runtime, one per member shard.
pub struct OutboxWorker {
    ledger: Arc<OutboxLedger>,
    source: Arc<dyn OutboxSource>,
    sink: Arc<dyn OutboxSink>,
    config: OutboxWorkerConfig,
    /// The earliest time each pending operation key may be retried.
    backoff: BTreeMap<[u8; 32], Instant>,
}

impl OutboxWorker {
    pub fn new(
        ledger: Arc<OutboxLedger>,
        source: Arc<dyn OutboxSource>,
        sink: Arc<dyn OutboxSink>,
        config: OutboxWorkerConfig,
    ) -> Self {
        OutboxWorker {
            ledger,
            source,
            sink,
            config,
            backoff: BTreeMap::new(),
        }
    }

    pub fn ledger(&self) -> &Arc<OutboxLedger> {
        &self.ledger
    }

    /// Run until `stop` is set. `on_report` receives each tick's summary.
    pub async fn run(
        mut self,
        mut stop: watch::Receiver<bool>,
        on_report: Arc<dyn Fn(&TickReport) + Send + Sync>,
    ) {
        loop {
            if *stop.borrow() {
                return;
            }
            let report = self.tick(Instant::now()).await;
            on_report(&report);
            tokio::select! {
                _ = tokio::time::sleep(self.config.poll_interval) => {}
                changed = stop.changed() => {
                    if changed.is_err() || *stop.borrow() {
                        return;
                    }
                }
            }
        }
    }

    /// One scan plus one bounded delivery pass.
    pub async fn tick(&mut self, now: Instant) -> TickReport {
        let mut report = TickReport::default();

        let scan = match self.source.scan(self.config.scan_window).await {
            Ok(scan) => scan,
            Err(err) => {
                report.errors.push(format!("scan: {err}"));
                return report;
            }
        };
        report.scanned = scan.entries.len();

        for intent in &scan.entries {
            if !report.errors.is_empty() {
                // A full ledger (or an unreadable record) is not a reason to keep hammering it this
                // tick; the next tick retries the same window.
                break;
            }
            match self.ledger.get(&intent.op_key).await {
                Ok(Some(_)) => continue,
                Ok(None) => {}
                Err(err) => {
                    report.errors.push(format!("ledger read: {err}"));
                    break;
                }
            }
            match self.ledger.put(&pending_record(intent)).await {
                Ok(()) => report.new_pending += 1,
                Err(err) => report.errors.push(format!("ledger write: {err}")),
            }
        }

        if let Err(err) = self
            .ledger
            .put_marker(&ScanMarker {
                height: scan.tip_height,
                block: scan.tip_block,
            })
            .await
        {
            report.errors.push(format!("scan marker: {err}"));
        }

        let pending = match self.ledger.in_flight().await {
            Ok(records) => records,
            Err(err) => {
                report.errors.push(format!("ledger scan: {err}"));
                return report;
            }
        };

        for record in pending
            .into_iter()
            .take(self.config.max_deliveries_per_tick)
        {
            if self
                .backoff
                .get(&record.op_key)
                .is_some_and(|due| *due > now)
            {
                continue;
            }
            report.retried += 1;

            match self.source.is_finalized(&record.committed_block).await {
                Ok(true) => {}
                Ok(false) => {
                    self.hold(
                        record,
                        "the committed block is no longer finalized".to_string(),
                        now,
                    )
                    .await;
                    continue;
                }
                Err(err) => {
                    self.hold(record, format!("finality check: {err}"), now)
                        .await;
                    continue;
                }
            }

            // **Durable before I/O**: the attempt is recorded before the peer can see it, so a crash
            // can lose only the result, never the fact that an attempt may have reached the peer.
            let mut attempt = record.clone();
            attempt.attempts = attempt.attempts.saturating_add(1);
            attempt.last_error = Some("attempt in flight".to_string());
            if let Err(err) = self.ledger.put(&attempt).await {
                report.errors.push(format!("ledger write: {err}"));
                continue;
            }

            let delivery = OutboxDelivery {
                op_key: attempt.op_key,
                locator: attempt.locator.clone(),
                method: attempt.method.clone(),
                args: attempt.args.clone(),
            };
            let outcome =
                tokio::time::timeout(self.config.delivery_timeout, self.sink.deliver(&delivery))
                    .await;
            let (state, last_error) = match outcome {
                Ok(Ok(result)) => {
                    let digest =
                        *rchain_crypto::hash::blake2b256_hash::Blake2b256Hash::create(&result)
                            .as_bytes();
                    (
                        DeliveryState::Delivered {
                            result,
                            result_digest: digest,
                        },
                        None,
                    )
                }
                Ok(Err(OutboxSinkError::Refused(reason))) => (
                    DeliveryState::Refused {
                        reason: reason.clone(),
                    },
                    Some(reason),
                ),
                Ok(Err(OutboxSinkError::Transient(reason))) => {
                    self.backoff
                        .insert(attempt.op_key, now + backoff_for(attempt.attempts));
                    (DeliveryState::Pending, Some(reason))
                }
                Err(_) => {
                    self.backoff
                        .insert(attempt.op_key, now + backoff_for(attempt.attempts));
                    (
                        DeliveryState::Pending,
                        Some("the delivery timed out; retrying".to_string()),
                    )
                }
            };

            let terminal = !matches!(state, DeliveryState::Pending);
            match state {
                DeliveryState::Delivered { .. } => report.delivered += 1,
                DeliveryState::Refused { .. } => report.refused += 1,
                DeliveryState::Pending => {}
            }
            let mut updated = attempt;
            updated.last_error = last_error;
            updated.state = state;
            if let Err(err) = self.ledger.put(&updated).await {
                report.errors.push(format!("ledger write: {err}"));
            }
            if terminal {
                self.backoff.remove(&updated.op_key);
            }
        }

        report
    }

    async fn hold(&mut self, mut record: DeliveryRecord, reason: String, now: Instant) {
        record.last_error = Some(reason);
        let _ = self.ledger.put(&record).await;
        self.backoff
            .insert(record.op_key, now + backoff_for(record.attempts));
    }
}

fn pending_record(intent: &CommittedIntent) -> DeliveryRecord {
    DeliveryRecord {
        op_key: intent.op_key,
        committed_height: intent.entry.enqueued_height,
        committed_block: intent.block_hash,
        locator: intent.entry.locator.clone(),
        method: intent.entry.method.clone(),
        args: intent.entry.args.clone(),
        state: DeliveryState::Pending,
        attempts: 0,
        last_error: None,
    }
}

/// Deterministic capped backoff: `min(300 s, 1 s << min(attempts, 8))`. No RNG, so tests and a
/// restart replay the same schedule.
fn backoff_for(attempts: u32) -> Duration {
    let seconds = 1u64.checked_shl(attempts.min(8)).unwrap_or(256);
    Duration::from_secs(seconds.min(300))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::sync::Mutex;

    use async_trait::async_trait;
    use rchain_models::ast::{Expr, Par};
    use rchain_rholang::outbox::{canonical_args, OutboxEntry};
    use rchain_shared::store_manager::InMemoryStoreManager;

    use crate::outbox::ledger::OutboxLedger;
    use crate::outbox::OutboxScan;

    fn intent(nonce: u8, method: &str) -> CommittedIntent {
        let entry = OutboxEntry {
            op_key: [nonce; 32],
            enqueued_height: 10,
            locator: "ocapn://peer.tcp-testing-only?host=127.0.0.1&port=22046/s/AAAA".to_string(),
            method: method.to_string(),
            args: canonical_args(&Par {
                exprs: vec![Expr::GString("payload".to_string())],
                ..Default::default()
            })
            .unwrap(),
        };
        CommittedIntent {
            op_key: entry.op_key,
            block_hash: [nonce; 32],
            entry,
        }
    }

    fn scan(entries: Vec<CommittedIntent>) -> OutboxScan {
        OutboxScan {
            tip_height: 10,
            tip_block: [99u8; 32],
            entries,
        }
    }

    struct FakeSource {
        scans: Mutex<VecDeque<Result<OutboxScan, String>>>,
        finalized: Mutex<std::collections::BTreeMap<[u8; 32], bool>>,
        last_window: Mutex<Option<usize>>,
    }

    impl FakeSource {
        fn new(scans: Vec<Result<OutboxScan, String>>) -> Arc<Self> {
            Arc::new(FakeSource {
                scans: Mutex::new(scans.into()),
                finalized: Mutex::new(std::collections::BTreeMap::new()),
                last_window: Mutex::new(None),
            })
        }

        fn set_finalized(&self, block: [u8; 32], value: bool) {
            self.finalized.lock().unwrap().insert(block, value);
        }
    }

    #[async_trait]
    impl OutboxSource for FakeSource {
        async fn scan(&self, window: usize) -> Result<OutboxScan, String> {
            *self.last_window.lock().unwrap() = Some(window);
            self.scans
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or_else(|| Ok(scan(Vec::new())))
        }

        async fn is_finalized(&self, block_hash: &[u8; 32]) -> Result<bool, String> {
            Ok(*self
                .finalized
                .lock()
                .unwrap()
                .get(block_hash)
                .unwrap_or(&true))
        }
    }

    struct FakeSink {
        outcomes: Mutex<VecDeque<Result<Vec<u8>, OutboxSinkError>>>,
        calls: Mutex<Vec<([u8; 32], u32, bool)>>,
        probe: Option<Arc<OutboxLedger>>,
    }

    impl FakeSink {
        fn new(
            outcomes: Vec<Result<Vec<u8>, OutboxSinkError>>,
            probe: Option<Arc<OutboxLedger>>,
        ) -> Arc<Self> {
            Arc::new(FakeSink {
                outcomes: Mutex::new(outcomes.into()),
                calls: Mutex::new(Vec::new()),
                probe,
            })
        }
    }

    #[async_trait]
    impl OutboxSink for FakeSink {
        async fn deliver(&self, delivery: &OutboxDelivery) -> Result<Vec<u8>, OutboxSinkError> {
            let (attempts, pending) = match &self.probe {
                Some(ledger) => match ledger.get(&delivery.op_key).await.unwrap() {
                    Some(record) => (
                        record.attempts,
                        matches!(record.state, DeliveryState::Pending),
                    ),
                    None => (0, false),
                },
                None => (0, false),
            };
            self.calls
                .lock()
                .unwrap()
                .push((delivery.op_key, attempts, pending));
            self.outcomes
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or_else(|| Ok(b"ok".to_vec()))
        }
    }

    async fn worker(
        source: Arc<FakeSource>,
        sink: Arc<FakeSink>,
    ) -> (OutboxWorker, Arc<OutboxLedger>) {
        let manager = InMemoryStoreManager::default();
        let ledger = Arc::new(OutboxLedger::open(&manager).await.expect("open ledger"));
        let worker = OutboxWorker::new(
            ledger.clone(),
            source,
            sink,
            OutboxWorkerConfig {
                scan_window: 16,
                max_deliveries_per_tick: 8,
                delivery_timeout: Duration::from_millis(50),
                poll_interval: Duration::from_millis(1),
            },
        );
        (worker, ledger)
    }

    #[tokio::test]
    async fn a_new_finalized_block_writes_pending_before_any_delivery() {
        let source = FakeSource::new(vec![Ok(scan(vec![intent(1, "apply")]))]);
        let manager = InMemoryStoreManager::default();
        let ledger = Arc::new(OutboxLedger::open(&manager).await.expect("open"));
        let sink = FakeSink::new(vec![Ok(b"done".to_vec())], Some(ledger.clone()));
        let mut worker = OutboxWorker::new(
            ledger.clone(),
            source.clone(),
            sink.clone(),
            OutboxWorkerConfig {
                scan_window: 16,
                max_deliveries_per_tick: 8,
                delivery_timeout: Duration::from_millis(50),
                poll_interval: Duration::from_millis(1),
            },
        );

        let report = worker.tick(Instant::now()).await;
        assert_eq!(report.new_pending, 1, "errors: {:?}", report.errors);
        assert_eq!(report.delivered, 1, "errors: {:?}", report.errors);
        assert_eq!(*source.last_window.lock().unwrap(), Some(16));

        // The sink observed the record already `Pending` with the attempt counted: the durable write
        // precedes the foreign call.
        let calls = sink.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].0, [1u8; 32]);
        assert_eq!(calls[0].1, 1);
        assert!(calls[0].2);

        let record = ledger.get(&[1u8; 32]).await.unwrap().unwrap();
        assert!(matches!(record.state, DeliveryState::Delivered { .. }));
        assert_eq!(record.attempts, 1);
    }

    #[tokio::test]
    async fn a_lost_reply_stays_pending_and_reuses_the_operation_key() {
        let source = FakeSource::new(vec![
            Ok(scan(vec![intent(2, "apply")])),
            Ok(scan(vec![intent(2, "apply")])),
        ]);
        let manager = InMemoryStoreManager::default();
        let ledger = Arc::new(OutboxLedger::open(&manager).await.expect("open"));
        let sink = FakeSink::new(
            vec![
                Err(OutboxSinkError::Transient("lost reply".to_string())),
                Ok(b"done".to_vec()),
            ],
            Some(ledger.clone()),
        );
        let mut worker = OutboxWorker::new(
            ledger.clone(),
            source,
            sink.clone(),
            OutboxWorkerConfig::default(),
        );

        let now = Instant::now();
        let first = worker.tick(now).await;
        assert_eq!(first.retried, 1);
        assert_eq!(first.delivered, 0);
        let record = ledger.get(&[2u8; 32]).await.unwrap().unwrap();
        assert!(matches!(record.state, DeliveryState::Pending));
        assert_eq!(record.attempts, 1);

        // Within the deterministic backoff the same key is not called again.
        let second = worker.tick(now).await;
        assert_eq!(second.retried, 0);
        assert_eq!(sink.calls.lock().unwrap().len(), 1);

        // After the backoff the same operation key is retried and the peer answers.
        let third = worker.tick(now + Duration::from_secs(3)).await;
        assert_eq!(third.delivered, 1);
        let calls = sink.calls.lock().unwrap();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].0, calls[1].0);
        assert_eq!(calls[1].1, 2);
        let record = ledger.get(&[2u8; 32]).await.unwrap().unwrap();
        assert!(matches!(record.state, DeliveryState::Delivered { .. }));
    }

    #[tokio::test]
    async fn a_refusal_is_terminal_and_does_not_block_later_entries() {
        let entries = vec![intent(3, "apply"), intent(4, "apply")];
        let source = FakeSource::new(vec![
            Ok(scan(entries.clone())),
            Ok(scan(entries)),
            Ok(scan(Vec::new())),
        ]);
        let sink = FakeSink::new(
            vec![
                Err(OutboxSinkError::Refused("the peer said no".to_string())),
                Ok(b"done".to_vec()),
            ],
            None,
        );
        let (mut worker, ledger) = worker(source, sink.clone()).await;

        let report = worker.tick(Instant::now()).await;
        assert_eq!(report.refused, 1);
        assert_eq!(report.delivered, 1);
        assert!(matches!(
            ledger.get(&[3u8; 32]).await.unwrap().unwrap().state,
            DeliveryState::Refused { .. }
        ));
        assert!(matches!(
            ledger.get(&[4u8; 32]).await.unwrap().unwrap().state,
            DeliveryState::Delivered { .. }
        ));

        // A terminal record is never retried, even though a later scan returns its intent again.
        let calls_before = sink.calls.lock().unwrap().len();
        let report = worker.tick(Instant::now() + Duration::from_secs(10)).await;
        assert_eq!(report.retried, 0);
        assert_eq!(sink.calls.lock().unwrap().len(), calls_before);
    }

    #[tokio::test]
    async fn an_unreadable_scan_is_retried_and_does_not_lose_the_entry() {
        let source = FakeSource::new(vec![
            Err("the tip is unreadable".to_string()),
            Ok(scan(vec![intent(5, "apply")])),
        ]);
        let sink = FakeSink::new(vec![Ok(b"done".to_vec())], None);
        let (mut worker, ledger) = worker(source, sink.clone()).await;

        let first = worker.tick(Instant::now()).await;
        assert!(first.errors.iter().any(|e| e.contains("unreadable")));
        assert!(ledger.get(&[5u8; 32]).await.unwrap().is_none());
        assert_eq!(sink.calls.lock().unwrap().len(), 0);

        let second = worker.tick(Instant::now()).await;
        assert_eq!(second.delivered, 1);
        assert!(matches!(
            ledger.get(&[5u8; 32]).await.unwrap().unwrap().state,
            DeliveryState::Delivered { .. }
        ));
    }

    #[tokio::test]
    async fn a_committed_block_that_is_no_longer_finalized_is_not_delivered() {
        let source = FakeSource::new(vec![Ok(scan(vec![intent(6, "apply")]))]);
        source.set_finalized([6u8; 32], false);
        let sink = FakeSink::new(vec![Ok(b"done".to_vec())], None);
        let (mut worker, ledger) = worker(source, sink.clone()).await;

        let report = worker.tick(Instant::now()).await;
        assert_eq!(report.delivered, 0);
        assert_eq!(sink.calls.lock().unwrap().len(), 0);
        let record = ledger.get(&[6u8; 32]).await.unwrap().unwrap();
        assert!(matches!(record.state, DeliveryState::Pending));
        assert!(record
            .last_error
            .as_deref()
            .is_some_and(|e| e.contains("no longer finalized")));
    }

    #[test]
    fn the_backoff_is_deterministic_and_capped() {
        let schedule: Vec<u64> = (0..10u32)
            .map(|attempts| backoff_for(attempts).as_secs())
            .collect();
        assert_eq!(schedule, vec![1, 2, 4, 8, 16, 32, 64, 128, 256, 256]);
        assert!(schedule.windows(2).all(|w| w[0] <= w[1]));
        assert!(schedule.iter().all(|s| *s <= 300));
    }
}
