//! The native/foreign **asynchronous outbox** (#688 A6/D6).
//!
//! The consensus side ([`rchain_rholang::outbox`]) records an immutable foreign-call intent in the
//! same deploy as the native effect it belongs to. This module is the node-local half: it discovers
//! committed intents at the finalized tip, delivers each one to a CapTP peer under a stable
//! operation key, and records the outcome durably. Consensus never sees a delivery result, so a
//! foreign failure cannot reverse native finality.
//!
//! The boundary is two traits. [`OutboxSource`] reads finalized consensus state and is implemented
//! in [`source`] over the runtime manager and the DAG. [`OutboxSink`] performs the foreign call and
//! is implemented in the node crate over its OCapN dialer — `casper` deliberately has no `ocapn`
//! dependency, so the worker's state machine is testable with fakes and the CapTP specifics stay at
//! the edge.

pub mod ledger;
pub mod source;
pub mod worker;

use async_trait::async_trait;

use rchain_rholang::outbox::OutboxEntry;

/// One intent as the worker discovers it in finalized consensus state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommittedIntent {
    pub op_key: [u8; 32],
    /// The hash of the block that committed the intent.
    pub block_hash: [u8; 32],
    pub entry: OutboxEntry,
}

/// The result of one bounded scan of the finalized tip.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutboxScan {
    pub tip_height: i64,
    pub tip_block: [u8; 32],
    /// Every intent found in the scanned window, deduplicated by operation key.
    pub entries: Vec<CommittedIntent>,
}

/// Reads committed intents from finalized consensus state.
#[async_trait]
pub trait OutboxSource: Send + Sync {
    /// Scan the trailing `window` finalized heights for intents the ledger may not know yet.
    ///
    /// Re-scanning is expected: the worker dedupes by operation key. The window exists because
    /// finality in a DAG is monotone at the *block* level, not at the height level — a block below
    /// the tip can become finalized later when branches merge.
    async fn scan(&self, window: usize) -> Result<OutboxScan, String>;

    /// Whether a block is an ancestor of the current finalized tip (or is the tip).
    async fn is_finalized(&self, block_hash: &[u8; 32]) -> Result<bool, String>;
}

/// One delivery attempt's inputs. Copied from the ledger record so an attempt never re-reads
/// consensus.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutboxDelivery {
    pub op_key: [u8; 32],
    pub locator: String,
    pub method: String,
    pub args: Vec<u8>,
}

/// Why a delivery did not produce a terminal success.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OutboxSinkError {
    /// An ambiguous failure (timeout, lost session, malformed reply): retry under the same key.
    Transient(String),
    /// The peer definitively refused the intent: terminal, never retried.
    Refused(String),
}

/// Performs the foreign effect.
#[async_trait]
pub trait OutboxSink: Send + Sync {
    /// Deliver `delivery` and return the peer's canonical reply bytes on success.
    async fn deliver(&self, delivery: &OutboxDelivery) -> Result<Vec<u8>, OutboxSinkError>;
}
