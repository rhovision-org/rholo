//! The outbox test peer's **idempotent, persistent sink** (#688 A6/D6).
//!
//! It is the foreign side of the D6 witness: an object that receives
//! `[<rchain-outbox-v1>, <op key>, <method>, <args>]`, applies each operation key **once**, and
//! replies with a receipt. Duplicates are answered with the cached receipt, which is what makes the
//! node's retry-after-lost-reply safe: the peer, not the network, supplies exactly-once.
//!
//! The applied set is written to disk **before** the reply, so a peer restart cannot forget an
//! application it already acknowledged. A trailing partial line (a crash mid-write) is ignored.
//!
//! Controls, for the failure arms:
//!
//! * `Normal` — apply once, reply;
//! * `Refuse` — reply `[refused, reason]` without applying (a terminal foreign failure);
//! * `DropReplyOnce` — apply and persist, then send no reply, so the node sees an ambiguous failure
//!   and retries (the retry must be answered as a duplicate);
//! * `DieAfterApplyOnce` — apply and persist, then exit the process before replying;
//! * `Delay(ms)` — apply and persist, wait, then reply.

use std::collections::BTreeMap;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use async_trait::async_trait;

use rchain_shared::lock::Unpoison;

use crate::conn::{Act, Export};
use crate::syrup::Value;

/// The call label the node's outbox sink sends.
pub const OUTBOX_CALL: &str = "rchain-outbox-v1";

/// What the peer does with each delivery.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutboxPeerMode {
    Normal,
    Refuse,
    DropReplyOnce,
    DieAfterApplyOnce,
    Delay(u64),
}

impl OutboxPeerMode {
    /// Parse the `--mode` value the peer binary accepts.
    pub fn parse(value: &str) -> Option<OutboxPeerMode> {
        match value {
            "normal" => Some(OutboxPeerMode::Normal),
            "refuse" => Some(OutboxPeerMode::Refuse),
            "drop-reply-once" => Some(OutboxPeerMode::DropReplyOnce),
            "die-after-apply-once" => Some(OutboxPeerMode::DieAfterApplyOnce),
            other => other
                .strip_prefix("delay:")
                .and_then(|ms| ms.parse::<u64>().ok())
                .map(OutboxPeerMode::Delay),
        }
    }
}

/// The applied set and the counters.
#[derive(Default)]
struct State {
    /// Operation key -> the canonical receipt bytes the peer answered with.
    applied: BTreeMap<Vec<u8>, Vec<u8>>,
}

/// The sink object. One instance serves every session the peer accepts.
pub struct OutboxFixture {
    mode: OutboxPeerMode,
    state_dir: Option<PathBuf>,
    state: Mutex<State>,
    dropped_once: AtomicBool,
    died_once: AtomicBool,
    /// A monotonic application counter across restarts, for the receipt and the log line.
    applications: AtomicU64,
    duplicates: AtomicU64,
}

impl OutboxFixture {
    /// Build the sink, loading a previous run's applied set from `state_dir`.
    pub fn new(mode: OutboxPeerMode, state_dir: Option<&Path>) -> std::io::Result<Self> {
        let mut state = State::default();
        if let Some(dir) = state_dir {
            std::fs::create_dir_all(dir)?;
            let path = Self::log_path(dir);
            if let Ok(text) = std::fs::read_to_string(&path) {
                for line in text.lines() {
                    let Some((op, receipt)) = line.split_once(' ') else {
                        // A trailing partial line is a crash mid-write, not a record.
                        continue;
                    };
                    let (Some(op), Some(receipt)) = (
                        rchain_shared::base16::decode(op),
                        rchain_shared::base16::decode(receipt),
                    ) else {
                        continue;
                    };
                    state.applied.entry(op).or_insert(receipt);
                }
            }
        }
        let applications = state.applied.len() as u64;
        Ok(OutboxFixture {
            mode,
            state_dir: state_dir.map(Path::to_path_buf),
            state: Mutex::new(state),
            dropped_once: AtomicBool::new(false),
            died_once: AtomicBool::new(false),
            applications: AtomicU64::new(applications),
            duplicates: AtomicU64::new(0),
        })
    }

    fn log_path(dir: &Path) -> PathBuf {
        dir.join("outbox-applied.log")
    }

    /// Persist one application **before** the reply.
    fn persist(&self, op_key: &[u8], receipt: &[u8]) -> std::io::Result<()> {
        let Some(dir) = self.state_dir.as_deref() else {
            return Ok(());
        };
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(Self::log_path(dir))?;
        writeln!(
            file,
            "{} {}",
            rchain_shared::base16::encode(op_key),
            rchain_shared::base16::encode(receipt)
        )?;
        // `sync_data`, not `sync_all`: the record's contents must survive a restart, and the file's
        // metadata (size) is updated by the same write path on every platform this runs on. The
        // point is that the *application* is durable before the peer can acknowledge it.
        file.sync_data()
    }

    fn receipt(&self, op_key: &[u8], applications: u64) -> Value {
        Value::List(vec![
            Value::Symbol("fixture-receipt".to_string()),
            Value::Bytes(op_key.to_vec()),
            Value::Int(num_bigint::BigInt::from(applications)),
        ])
    }

    fn log(&self, kind: &str, op_key: &[u8]) {
        eprintln!(
            "outbox-peer {kind} op={} applications={} duplicates={}",
            rchain_shared::base16::encode(op_key),
            self.applications.load(Ordering::SeqCst),
            self.duplicates.load(Ordering::SeqCst),
        );
    }
}

#[async_trait]
impl Export for OutboxFixture {
    async fn deliver(&self, args: &[Value]) -> Result<Act, String> {
        let [Value::Symbol(label), Value::Bytes(op_key), Value::Symbol(_method), _args] = args
        else {
            return Err(format!(
                "outbox fixture: expected [{OUTBOX_CALL}, bytes, symbol, value]"
            ));
        };
        if label.as_str() != OUTBOX_CALL {
            return Err(format!("outbox fixture: unknown call label {label}"));
        }

        if self.mode == OutboxPeerMode::Refuse {
            return Ok(Act::value(Value::List(vec![
                Value::Symbol("refused".to_string()),
                Value::String("the fixture refuses every delivery".to_string()),
            ])));
        }

        // A duplicate returns the cached receipt and applies nothing.
        let cached = {
            let state = self.state.lock().unpoison();
            state.applied.get(op_key.as_slice()).cloned()
        };
        if let Some(receipt) = cached {
            self.duplicates.fetch_add(1, Ordering::SeqCst);
            self.log("duplicate", op_key);
            let value = Value::from_bytes(&receipt)
                .map_err(|e| format!("outbox fixture: stored receipt: {e}"))?;
            return Ok(Act::value(Value::List(vec![
                Value::Symbol("duplicate".to_string()),
                value,
            ])));
        }

        // Apply: the receipt is a function of the operation key and the application count. Persist
        // it before the reply.
        let applied = self.applications.fetch_add(1, Ordering::SeqCst) + 1;
        let receipt = self.receipt(op_key, applied).to_bytes();
        {
            let mut state = self.state.lock().unpoison();
            state.applied.insert(op_key.clone(), receipt.clone());
        }
        self.persist(op_key, &receipt)
            .map_err(|e| format!("outbox fixture: persist: {e}"))?;
        self.log("applied", op_key);

        match self.mode {
            OutboxPeerMode::DropReplyOnce if !self.dropped_once.swap(true, Ordering::SeqCst) => {
                // Applied and durable, but the peer answers nothing: the node must retry.
                return Ok(Act::nothing());
            }
            OutboxPeerMode::DieAfterApplyOnce if !self.died_once.swap(true, Ordering::SeqCst) => {
                // Applied and durable, then the process dies before it can reply.
                std::process::exit(70);
            }
            OutboxPeerMode::Delay(ms) => tokio::time::sleep(Duration::from_millis(ms)).await,
            _ => {}
        }

        let value =
            Value::from_bytes(&receipt).map_err(|e| format!("outbox fixture: receipt: {e}"))?;
        Ok(Act::value(Value::List(vec![
            Value::Symbol("applied".to_string()),
            value,
        ])))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(op: &[u8]) -> Vec<Value> {
        vec![
            Value::Symbol(OUTBOX_CALL.to_string()),
            Value::Bytes(op.to_vec()),
            Value::Symbol("apply".to_string()),
            Value::String("payload".to_string()),
        ]
    }

    fn reply_label(act: &Act) -> Option<&'static str> {
        match &act.reply {
            crate::conn::Reply::Value(Value::List(items)) => match items.first() {
                Some(Value::Symbol(label)) if label == "applied" => Some("applied"),
                Some(Value::Symbol(label)) if label == "duplicate" => Some("duplicate"),
                Some(Value::Symbol(label)) if label == "refused" => Some("refused"),
                _ => None,
            },
            _ => None,
        }
    }

    #[tokio::test]
    async fn the_sink_applies_once_and_returns_the_cached_receipt_to_a_duplicate() {
        let fixture = OutboxFixture::new(OutboxPeerMode::Normal, None).unwrap();
        let first = fixture.deliver(&call(b"op-1")).await.unwrap();
        assert_eq!(reply_label(&first), Some("applied"));
        let second = fixture.deliver(&call(b"op-1")).await.unwrap();
        assert_eq!(reply_label(&second), Some("duplicate"));
        assert_eq!(fixture.applications.load(Ordering::SeqCst), 1);
        assert_eq!(fixture.duplicates.load(Ordering::SeqCst), 1);

        // The two replies carry the same receipt value.
        let (crate::conn::Reply::Value(Value::List(a)), crate::conn::Reply::Value(Value::List(b))) =
            (&first.reply, &second.reply)
        else {
            panic!("list replies");
        };
        assert_eq!(a[1], b[1]);
    }

    #[tokio::test]
    async fn the_applied_set_survives_a_reopen_and_a_partial_line_is_ignored() {
        let dir = std::env::temp_dir().join(format!(
            "outbox-fixture-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let first = OutboxFixture::new(OutboxPeerMode::Normal, Some(&dir)).unwrap();
        first.deliver(&call(b"op-2")).await.unwrap();
        drop(first);
        // A crash mid-append leaves a partial line, which is not a record.
        {
            let mut file = OpenOptions::new()
                .append(true)
                .open(OutboxFixture::log_path(&dir))
                .unwrap();
            write!(file, "deadbeef dead").unwrap();
        }
        let reopened = OutboxFixture::new(OutboxPeerMode::Normal, Some(&dir)).unwrap();
        let duplicate = reopened.deliver(&call(b"op-2")).await.unwrap();
        assert_eq!(reply_label(&duplicate), Some("duplicate"));
        let fresh = reopened.deliver(&call(b"op-3")).await.unwrap();
        assert_eq!(reply_label(&fresh), Some("applied"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn the_refuse_mode_applies_nothing_and_the_drop_mode_replies_nothing_once() {
        let refusing = OutboxFixture::new(OutboxPeerMode::Refuse, None).unwrap();
        let refused = refusing.deliver(&call(b"op-4")).await.unwrap();
        assert_eq!(reply_label(&refused), Some("refused"));
        assert_eq!(refusing.applications.load(Ordering::SeqCst), 0);

        let dropping = OutboxFixture::new(OutboxPeerMode::DropReplyOnce, None).unwrap();
        let dropped = dropping.deliver(&call(b"op-5")).await.unwrap();
        assert!(matches!(dropped.reply, crate::conn::Reply::Nothing));
        // The application happened and is remembered, so the retry is a duplicate.
        let retried = dropping.deliver(&call(b"op-5")).await.unwrap();
        assert_eq!(reply_label(&retried), Some("duplicate"));
    }
}
