//! The outbox worker's **node-local** delivery ledger (#688 A6/D6).
//!
//! Consensus holds only the immutable intent ([`rchain_rholang::outbox`]). This ledger holds what
//! happened when the node tried to deliver it: attempts, terminal results, refusals, and the last
//! error. It is deliberately **not** part of a shard's content-addressed state — a foreign outcome
//! must never be able to change native finality, and no other validator runs this worker.
//!
//! The write discipline is the gateway coordinator's: a record is written `Pending` **before** the
//! network call it authorizes, a terminal outcome is written after. A crash can therefore lose only
//! a terminal write, never the fact that an attempt may have reached the peer; the retry reuses the
//! operation key, and exactly-once is claimed only against a peer that dedupes it.

use std::sync::Arc;

use rchain_block_storage::dag::codecs::Blake2b256HashCodec;
use rchain_crypto::hash::blake2b256_hash::Blake2b256Hash;
use rchain_rholang::outbox::{
    MAX_OUTBOX_ARGS_BYTES, MAX_OUTBOX_LOCATOR_BYTES, MAX_OUTBOX_METHOD_BYTES,
};
use rchain_shared::store_manager::KeyValueStoreManager;
use rchain_shared::typed_store::{BytesCodec, KeyValueTypedStore};

use crate::storage::OUTBOX_DB;

/// The most delivery records one node keeps. A count, not an age: a `Pending` record exists so the
/// startup retry can finish it, so eviction would drop exactly the work the worker most needs. The
/// cap refuses a *new* record and always permits an update, the `TxnLedger` shape.
pub const MAX_OUTBOX_RECORDS: usize = 10_000;
/// The largest terminal result a peer may return.
pub const MAX_OUTBOX_RESULT_BYTES: usize = 4096;
/// The largest refusal/reason/last-error string.
pub const MAX_OUTBOX_ERROR_BYTES: usize = 512;

const RECORD_TAG: u8 = 0x01;
const FORMAT_VERSION: u8 = 0x01;

const DELIVERY_KEY_TAG: &[u8] = b"rchain:outbox:delivery:v1";
const SCAN_KEY_TAG: &[u8] = b"rchain:outbox:scan:v1";

/// What the node knows about one committed intent's delivery.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeliveryState {
    /// Not yet delivered, or the last attempt was ambiguous and will be retried.
    Pending,
    /// The peer answered. `result` is the peer's canonical reply bytes.
    Delivered {
        result: Vec<u8>,
        result_digest: [u8; 32],
    },
    /// The peer definitively refused the intent. Terminal; never retried.
    Refused { reason: String },
}

/// One intent's delivery record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeliveryRecord {
    pub op_key: [u8; 32],
    /// The height of the block that committed the intent.
    pub committed_height: i64,
    /// That block's hash, re-checked for finality before every attempt.
    pub committed_block: [u8; 32],
    /// A copy of the intent, so a delivery never re-reads consensus.
    pub locator: String,
    pub method: String,
    pub args: Vec<u8>,
    pub state: DeliveryState,
    pub attempts: u32,
    pub last_error: Option<String>,
}

impl DeliveryRecord {
    /// Whether this record is terminal (no further work).
    pub fn is_terminal(&self) -> bool {
        !matches!(self.state, DeliveryState::Pending)
    }

    /// Whether this record still needs delivery or a terminal result.
    pub fn is_in_flight(&self) -> bool {
        matches!(self.state, DeliveryState::Pending)
    }
}

/// The worker's scan position, for observability and operator diagnostics. Not load-bearing:
/// discovery re-scans a bounded window every tick, and the ledger dedupes by operation key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScanMarker {
    pub height: i64,
    pub block: [u8; 32],
}

impl Default for ScanMarker {
    fn default() -> Self {
        ScanMarker {
            height: -1,
            block: [0u8; 32],
        }
    }
}

/// Summary counts for the admin route.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OutboxCounts {
    pub pending: usize,
    pub delivered: usize,
    pub refused: usize,
}

impl OutboxCounts {
    pub fn total(&self) -> usize {
        self.pending + self.delivered + self.refused
    }
}

/// The durable delivery ledger, keyed by operation key.
pub struct OutboxLedger {
    store: Arc<dyn KeyValueTypedStore<Blake2b256Hash, Vec<u8>>>,
}

impl OutboxLedger {
    /// Open the ledger over a key-value store manager.
    pub async fn open(manager: &dyn KeyValueStoreManager) -> Result<Self, String> {
        let store = Arc::new(
            rchain_shared::store_manager::database(
                manager,
                OUTBOX_DB,
                Arc::new(Blake2b256HashCodec),
                Arc::new(BytesCodec),
            )
            .await?,
        );
        Ok(OutboxLedger { store })
    }

    /// The record for `op_key`, if this node has one.
    pub async fn get(&self, op_key: &[u8; 32]) -> Result<Option<DeliveryRecord>, String> {
        let key = delivery_key(op_key);
        let stored = self.store.get(&[key]).await?.into_iter().next().flatten();
        stored.map(|bytes| decode_record(&bytes)).transpose()
    }

    /// Write a record, durably, before the I/O it authorizes.
    ///
    /// A **new** record is refused at [`MAX_OUTBOX_RECORDS`]; an **update** is always allowed, so a
    /// record already held can always reach a terminal state (the `TxnLedger::put` rule).
    pub async fn put(&self, record: &DeliveryRecord) -> Result<(), String> {
        let key = delivery_key(&record.op_key);
        if self.count().await? >= MAX_OUTBOX_RECORDS {
            let known = self.store.get(&[key]).await?.into_iter().next().flatten();
            if known.is_none() {
                return Err(format!(
                    "the outbox delivery ledger holds {MAX_OUTBOX_RECORDS} records, which is its \
                     cap; the worker holds its scan position until it is drained"
                ));
            }
        }
        self.store.put(&[(key, encode_record(record))]).await
    }

    /// How many delivery records the ledger holds (the scan marker is not one).
    pub async fn count(&self) -> Result<usize, String> {
        let total = self.store.count().await?;
        let marker = self
            .store
            .get(&[scan_key()])
            .await?
            .into_iter()
            .next()
            .flatten();
        Ok(total.saturating_sub(usize::from(marker.is_some())))
    }

    /// Every record that still needs work, in canonical operation-key order.
    pub async fn in_flight(&self) -> Result<Vec<DeliveryRecord>, String> {
        let mut out = Vec::new();
        for (key, bytes) in self.store.to_map().await? {
            if key == scan_key() {
                continue;
            }
            let record = decode_record(&bytes)?;
            if record.is_in_flight() {
                out.push(record);
            }
        }
        out.sort_by(|a, b| a.op_key.cmp(&b.op_key));
        Ok(out)
    }

    /// Counts by state, for the admin route.
    pub async fn counts(&self) -> Result<OutboxCounts, String> {
        let mut counts = OutboxCounts::default();
        for (key, bytes) in self.store.to_map().await? {
            if key == scan_key() {
                continue;
            }
            match decode_record(&bytes)?.state {
                DeliveryState::Pending => counts.pending += 1,
                DeliveryState::Delivered { .. } => counts.delivered += 1,
                DeliveryState::Refused { .. } => counts.refused += 1,
            }
        }
        Ok(counts)
    }

    /// The scan marker, if the worker has written one.
    pub async fn marker(&self) -> Result<ScanMarker, String> {
        match self
            .store
            .get(&[scan_key()])
            .await?
            .into_iter()
            .next()
            .flatten()
        {
            Some(bytes) => decode_marker(&bytes),
            None => Ok(ScanMarker::default()),
        }
    }

    /// Write the scan marker.
    pub async fn put_marker(&self, marker: &ScanMarker) -> Result<(), String> {
        self.store.put(&[(scan_key(), encode_marker(marker))]).await
    }
}

/// The scan marker's key in the same store as the records.
fn scan_key() -> Blake2b256Hash {
    Blake2b256Hash::create(SCAN_KEY_TAG)
}

/// The ledger key of an operation: the operation key, domain-separated.
fn delivery_key(op_key: &[u8; 32]) -> Blake2b256Hash {
    Blake2b256Hash::create_many(&[DELIVERY_KEY_TAG, op_key])
}

fn encode_marker(marker: &ScanMarker) -> Vec<u8> {
    let mut out = Vec::with_capacity(8 + 32);
    out.extend_from_slice(&marker.height.to_le_bytes());
    out.extend_from_slice(&marker.block);
    out
}

fn decode_marker(bytes: &[u8]) -> Result<ScanMarker, String> {
    if bytes.len() != 40 {
        return Err("outbox scan marker: bad length".to_string());
    }
    let mut height_bytes = [0u8; 8];
    height_bytes.copy_from_slice(&bytes[..8]);
    let height = i64::from_le_bytes(height_bytes);
    let mut block = [0u8; 32];
    block.copy_from_slice(&bytes[8..40]);
    Ok(ScanMarker { height, block })
}

fn encode_record(record: &DeliveryRecord) -> Vec<u8> {
    let mut out = Vec::new();
    out.push(RECORD_TAG);
    out.push(FORMAT_VERSION);
    out.extend_from_slice(&record.op_key);
    out.extend_from_slice(&record.committed_height.to_le_bytes());
    out.extend_from_slice(&record.committed_block);
    out.extend_from_slice(&(record.locator.len() as u16).to_le_bytes());
    out.extend_from_slice(record.locator.as_bytes());
    out.extend_from_slice(&(record.method.len() as u16).to_le_bytes());
    out.extend_from_slice(record.method.as_bytes());
    out.extend_from_slice(&(record.args.len() as u32).to_le_bytes());
    out.extend_from_slice(&record.args);
    match &record.state {
        DeliveryState::Pending => out.push(0),
        DeliveryState::Delivered {
            result,
            result_digest,
        } => {
            out.push(1);
            out.extend_from_slice(&(result.len() as u32).to_le_bytes());
            out.extend_from_slice(result);
            out.extend_from_slice(result_digest);
        }
        DeliveryState::Refused { reason } => {
            out.push(2);
            out.extend_from_slice(&(reason.len() as u16).to_le_bytes());
            out.extend_from_slice(reason.as_bytes());
        }
    }
    out.extend_from_slice(&record.attempts.to_le_bytes());
    let error = record.last_error.as_deref().unwrap_or("");
    out.extend_from_slice(&(error.len() as u16).to_le_bytes());
    out.extend_from_slice(error.as_bytes());
    out
}

fn decode_record(bytes: &[u8]) -> Result<DeliveryRecord, String> {
    let mut r = Reader::new(bytes);
    if r.u8()? != RECORD_TAG {
        return Err("outbox delivery record: not a record".to_string());
    }
    if r.u8()? != FORMAT_VERSION {
        return Err("outbox delivery record: unsupported version".to_string());
    }
    let op_key = r.array32()?;
    let committed_height = r.i64()?;
    let committed_block = r.array32()?;
    let locator = r.u16_string(MAX_OUTBOX_LOCATOR_BYTES)?;
    let method = r.u16_string(MAX_OUTBOX_METHOD_BYTES)?;
    let args = r.u32_bytes(MAX_OUTBOX_ARGS_BYTES)?;
    let state = match r.u8()? {
        0 => DeliveryState::Pending,
        1 => {
            let result = r.u32_bytes(MAX_OUTBOX_RESULT_BYTES)?;
            let result_digest = r.array32()?;
            DeliveryState::Delivered {
                result,
                result_digest,
            }
        }
        2 => DeliveryState::Refused {
            reason: r.u16_string(MAX_OUTBOX_ERROR_BYTES)?,
        },
        other => {
            return Err(format!(
                "outbox delivery record: unknown delivery state {other}"
            ))
        }
    };
    let attempts = r.u32()?;
    let error = r.u16_string(MAX_OUTBOX_ERROR_BYTES)?;
    if !r.done() {
        return Err("outbox delivery record: trailing bytes".to_string());
    }
    let record = DeliveryRecord {
        op_key,
        committed_height,
        committed_block,
        locator,
        method,
        args,
        state,
        attempts,
        last_error: if error.is_empty() { None } else { Some(error) },
    };
    if encode_record(&record) != bytes {
        return Err("outbox delivery record: not canonically encoded".to_string());
    }
    Ok(record)
}

/// A strict, bounds-checked reader. Lengths are checked against their maximum before slicing.
struct Reader<'a> {
    bytes: &'a [u8],
    off: usize,
}

impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Reader { bytes, off: 0 }
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        let end = self
            .off
            .checked_add(n)
            .ok_or_else(|| "outbox delivery record: offset overflow".to_string())?;
        if end > self.bytes.len() {
            return Err("outbox delivery record: truncated".to_string());
        }
        let slice = &self.bytes[self.off..end];
        self.off = end;
        Ok(slice)
    }

    fn u8(&mut self) -> Result<u8, String> {
        Ok(self.take(1)?[0])
    }

    fn u16(&mut self) -> Result<u16, String> {
        let s = self.take(2)?;
        Ok(u16::from_le_bytes([s[0], s[1]]))
    }

    fn u32(&mut self) -> Result<u32, String> {
        let s = self.take(4)?;
        Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
    }

    fn i64(&mut self) -> Result<i64, String> {
        let s = self.take(8)?;
        let mut b = [0u8; 8];
        b.copy_from_slice(s);
        Ok(i64::from_le_bytes(b))
    }

    fn array32(&mut self) -> Result<[u8; 32], String> {
        let mut out = [0u8; 32];
        out.copy_from_slice(self.take(32)?);
        Ok(out)
    }

    fn u16_string(&mut self, max: usize) -> Result<String, String> {
        let len = self.u16()? as usize;
        if len > max {
            return Err(format!(
                "outbox delivery record: a field is {len} bytes; the limit is {max}"
            ));
        }
        String::from_utf8(self.take(len)?.to_vec())
            .map_err(|_| "outbox delivery record: a field is not UTF-8".to_string())
    }

    fn u32_bytes(&mut self, max: usize) -> Result<Vec<u8>, String> {
        let len = self.u32()? as usize;
        if len > max {
            return Err(format!(
                "outbox delivery record: a field is {len} bytes; the limit is {max}"
            ));
        }
        Ok(self.take(len)?.to_vec())
    }

    fn done(&self) -> bool {
        self.off == self.bytes.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rchain_shared::store_manager::InMemoryStoreManager;

    fn op_key(n: u8) -> [u8; 32] {
        let mut key = [0u8; 32];
        key[0] = n;
        key[31] = 0xA5;
        key
    }

    fn record(n: u8) -> DeliveryRecord {
        DeliveryRecord {
            op_key: op_key(n),
            committed_height: 42,
            committed_block: [7u8; 32],
            locator: "ocapn://peer.tcp-testing-only?host=127.0.0.1&port=22046/s/AAAA".to_string(),
            method: "apply".to_string(),
            args: vec![1, 2, 3],
            state: DeliveryState::Pending,
            attempts: 0,
            last_error: None,
        }
    }

    #[tokio::test]
    async fn a_delivery_record_survives_a_reopen_and_the_marker_round_trips() {
        let manager = InMemoryStoreManager::default();
        let ledger = OutboxLedger::open(&manager).await.expect("open");
        let mut rec = record(1);
        rec.state = DeliveryState::Delivered {
            result: b"done".to_vec(),
            result_digest: *Blake2b256Hash::create(b"done").as_bytes(),
        };
        rec.attempts = 3;
        rec.last_error = Some("one transient attempt".to_string());
        ledger.put(&rec).await.expect("put");
        ledger
            .put_marker(&ScanMarker {
                height: 11,
                block: [3u8; 32],
            })
            .await
            .expect("marker");

        let reopened = OutboxLedger::open(&manager).await.expect("reopen");
        assert_eq!(reopened.get(&rec.op_key).await.unwrap().unwrap(), rec);
        assert_eq!(
            reopened.marker().await.unwrap(),
            ScanMarker {
                height: 11,
                block: [3u8; 32]
            }
        );
    }

    #[tokio::test]
    async fn the_record_cap_refuses_a_new_op_and_allows_an_update() {
        let manager = InMemoryStoreManager::default();
        let ledger = OutboxLedger::open(&manager).await.expect("open");
        for i in 0..MAX_OUTBOX_RECORDS {
            let mut rec = record(0);
            rec.op_key = [0u8; 32];
            rec.op_key[..8].copy_from_slice(&(i as u64).to_le_bytes());
            ledger.put(&rec).await.expect("fill to the cap");
        }
        let err = ledger
            .put(&record(1))
            .await
            .expect_err("a new record is refused at the cap");
        assert!(err.contains(&MAX_OUTBOX_RECORDS.to_string()), "{err}");

        let mut existing = record(0);
        existing.op_key = [0u8; 32];
        existing.state = DeliveryState::Refused {
            reason: "terminal".to_string(),
        };
        ledger
            .put(&existing)
            .await
            .expect("an update to a held record is always allowed");
        assert_eq!(ledger.count().await.unwrap(), MAX_OUTBOX_RECORDS);
    }

    #[tokio::test]
    async fn a_noncanonical_or_corrupt_record_is_an_error_not_a_panic() {
        let manager = InMemoryStoreManager::default();
        let ledger = OutboxLedger::open(&manager).await.expect("open");
        let rec = record(2);
        ledger.put(&rec).await.expect("put");

        // A trailing byte is not the canonical encoding of the record it decodes to.
        let mut bytes = encode_record(&rec);
        bytes.push(0);
        assert!(decode_record(&bytes).is_err());

        // A truncation surfaces as an error from `get`, not a panic.
        ledger
            .store
            .put(&[(delivery_key(&rec.op_key), vec![0xFF, 0xFF])])
            .await
            .expect("corrupt");
        assert!(ledger.get(&rec.op_key).await.is_err());
    }

    #[test]
    fn every_field_bound_is_checked_before_a_slice() {
        let mut rec = record(3);
        rec.locator = "x".repeat(MAX_OUTBOX_LOCATOR_BYTES + 1);
        assert!(decode_record(&encode_record(&rec)).is_err());

        let mut rec = record(3);
        rec.args = vec![0u8; MAX_OUTBOX_ARGS_BYTES + 1];
        assert!(decode_record(&encode_record(&rec)).is_err());

        let mut rec = record(3);
        rec.state = DeliveryState::Delivered {
            result: vec![0u8; MAX_OUTBOX_RESULT_BYTES + 1],
            result_digest: [0u8; 32],
        };
        assert!(decode_record(&encode_record(&rec)).is_err());
    }
}
