//! **Law 135** — deferred state values and their part-based reassembly.
//!
//! Adapted from f1r3node-rust `master` (`casper/src/rust/engine/deferred_values.rs`, issues #1503
//! and #1506): the exporter defers data items that would exceed the page byte budget and serves
//! each deferred value in bounded parts; the requester buffers parts only in offset order,
//! validates the reassembled bytes against the leaf key before importing them, and holds the page
//! until every deferred value is present.
//!
//! `split_parts_reassemble_the_value`, `a_gap_or_stale_part_is_ignored` and
//! `an_unvalidated_value_is_not_imported` are the Rust witnesses of Law 135b.

use std::collections::VecDeque;

use rchain_crypto::hash::blake2b256_hash::Blake2b256Hash;
use rchain_models::casper::protocol::casper_message::{
    StoreItemsMessageRequest, StoreValuePart, StoreValuePartRequest,
};

use crate::engine::lfs_tuple_space_requester::StatePartPath;

/// `MAX_VALUE_BYTES = u32::MAX` (f1r3node `deferred_values.rs`).
pub const MAX_VALUE_BYTES: u64 = u32::MAX as u64;

/// The node's default `protocol-server.grpc-max-recv-stream-message-size`
/// (`node/src/configuration/configuration.rs`), used when the requester derives its page budget.
pub const DEFAULT_MAX_STREAM_MESSAGE_SIZE: u64 = 268_435_456;

/// Headroom reserved for framing and other message fields when deriving the page budget from the
/// configured stream message limit (rule 13: a recorded, derived quantity, not a magic constant).
pub const PAGE_BUDGET_HEADROOM: u64 = 1_048_576;
/// Floor of the derived page budget: below this the budget would force one-item pages for ordinary
/// leaf sizes.
pub const PAGE_BUDGET_FLOOR: u64 = 64 * 1024;
/// Ceiling of the derived page budget: the responder's own page cap
/// (`node_running.rs::MAX_STORE_ITEMS_BYTES`, 32 MiB).
pub const PAGE_BUDGET_CEILING: u64 = 32 * 1024 * 1024;

/// **Rule 13's derivation**: the page byte budget from the node's configured stream message limit,
/// minus headroom, clamped to `[PAGE_BUDGET_FLOOR, PAGE_BUDGET_CEILING]`. At the shipped default
/// (256 MiB) this is 32 MiB, the responder's cap.
pub fn state_page_byte_budget(max_stream_message_size: u64) -> u64 {
    max_stream_message_size
        .saturating_sub(PAGE_BUDGET_HEADROOM)
        .clamp(PAGE_BUDGET_FLOOR, PAGE_BUDGET_CEILING)
}

/// A page request carrying the byte budget and the deferred-values capability (Law 134/135).
pub fn page_request(
    path: &StatePartPath,
    page_size: i32,
    max_stream_message_size: u64,
) -> StoreItemsMessageRequest {
    StoreItemsMessageRequest {
        start_path: path.clone(),
        skip: 0,
        take: page_size,
        max_bytes: state_page_byte_budget(max_stream_message_size),
        accepts_deferred: true,
        value_part: None,
    }
}

/// A part request for a deferred value (Law 135b): `take = 0`, one value part named.
pub fn value_part_request(
    path: &StatePartPath,
    part: StoreValuePartRequest,
    max_stream_message_size: u64,
) -> StoreItemsMessageRequest {
    StoreItemsMessageRequest {
        start_path: path.clone(),
        skip: 0,
        take: 0,
        max_bytes: state_page_byte_budget(max_stream_message_size),
        accepts_deferred: true,
        value_part: Some(part),
    }
}

/// A deferred data leaf the requester still has to fetch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeferredValue {
    pub key: Blake2b256Hash,
}

/// The outcome of one part offered to [`ValueFetch`], mirroring f1r3node's `PartOutcome`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PartOutcome {
    /// The part did not fit the fetch (wrong key, wrong offset, over-reaching, empty): ignored, the
    /// state is unchanged.
    Ignored,
    /// The part was accepted but did not advance the furthest offset, or failed validation and was
    /// dropped (the value will be requested again from offset 0).
    Repeated,
    /// The part advanced the buffered prefix (or completed one value and moved on to the next).
    Advanced,
    /// The last deferred value completed and validated; the page may now be imported.
    Complete,
}

/// The reassembly state machine for a page's deferred values (Law 135b).
#[derive(Debug)]
pub struct ValueFetch {
    values: VecDeque<DeferredValue>,
    buffer: Vec<u8>,
    size: Option<u64>,
    furthest: u64,
    imported: Option<(Blake2b256Hash, Vec<u8>)>,
}

impl ValueFetch {
    pub fn new(values: Vec<DeferredValue>) -> Option<Self> {
        (!values.is_empty()).then(|| Self {
            values: values.into(),
            buffer: Vec::new(),
            size: None,
            furthest: 0,
            imported: None,
        })
    }

    /// The next part to request: the head key at the bytes already buffered.
    pub fn next_part(&self) -> Option<StoreValuePartRequest> {
        self.values.front().map(|value| StoreValuePartRequest {
            key: value.key,
            offset: self.buffer.len() as u64,
        })
    }

    pub fn is_complete(&self) -> bool {
        self.values.is_empty()
    }

    /// The value imported by the most recent completion, if any.
    pub fn take_imported(&mut self) -> Option<(Blake2b256Hash, Vec<u8>)> {
        self.imported.take()
    }

    /// One part offered to the fetch. A part is accepted only when its key is the head deferred
    /// key, its offset equals the buffered length, its claimed size is consistent and in
    /// `1..=MAX_VALUE_BYTES`, it ends inside that size and it is non-empty; anything else is
    /// ignored without changing the state. A value is imported only when the buffer reaches the
    /// claimed size **and** the bytes hash to the leaf key.
    pub fn receive(&mut self, part: StoreValuePart) -> PartOutcome {
        let Some(value) = self.values.front() else {
            return PartOutcome::Ignored;
        };
        let received = self.buffer.len() as u64;
        if part.key != value.key || part.offset != received {
            return PartOutcome::Ignored;
        }
        let end = received.saturating_add(part.content.len() as u64);
        let size = self.size.unwrap_or(part.size);
        if part.content.is_empty()
            || part.size != size
            || !(1..=MAX_VALUE_BYTES).contains(&size)
            || end > size
        {
            return PartOutcome::Ignored;
        }

        self.size = Some(size);
        self.buffer.extend_from_slice(&part.content);
        let advanced = end > self.furthest;
        self.furthest = self.furthest.max(end);
        if end < size {
            return if advanced {
                PartOutcome::Advanced
            } else {
                PartOutcome::Repeated
            };
        }

        let key = value.key;
        let bytes = std::mem::take(&mut self.buffer);
        self.size = None;
        if Blake2b256Hash::create(&bytes) != key {
            // A value that does not hash to its leaf key is not imported; re-request from 0.
            self.furthest = 0;
            return PartOutcome::Repeated;
        }
        self.values.pop_front();
        self.furthest = 0;
        self.imported = Some((key, bytes));
        if self.values.is_empty() {
            PartOutcome::Complete
        } else {
            PartOutcome::Advanced
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn split_parts(key: Blake2b256Hash, value: &[u8], part_size: usize) -> Vec<StoreValuePart> {
        let mut parts = Vec::new();
        let size = value.len() as u64;
        let mut offset = 0;
        while offset < value.len() {
            let end = (offset + part_size).min(value.len());
            parts.push(StoreValuePart {
                key,
                offset: offset as u64,
                content: value[offset..end].to_vec(),
                size,
            });
            offset = end;
        }
        parts
    }

    /// **Law 135b (`split_parts_reassemble_the_value`)**: feeding the parts of a split value in
    /// order completes the fetch and imports exactly the original value.
    #[test]
    fn split_parts_reassemble_the_value() {
        let value = vec![9u8, 8, 7, 6, 5, 4, 3];
        let key = Blake2b256Hash::create(&value);
        let parts = split_parts(key, &value, 2);
        assert!(parts.len() > 1, "the value splits into several parts");
        let mut fetch = ValueFetch::new(vec![DeferredValue { key }]).expect("non-empty");
        let mut outcomes = Vec::new();
        while let Some(req) = fetch.next_part() {
            let part = parts
                .iter()
                .find(|p| p.offset == req.offset)
                .cloned()
                .expect("a part at the requested offset");
            outcomes.push(fetch.receive(part));
        }
        assert_eq!(outcomes.last(), Some(&PartOutcome::Complete));
        assert!(fetch.is_complete());
        assert_eq!(fetch.take_imported(), Some((key, value)));
    }

    /// **Law 135b (`a_gap_or_stale_part_is_ignored`)**: a part whose offset skips ahead, a stale
    /// part or an over-reaching part leaves the fetch state unchanged; the next requested offset is
    /// still the buffered length.
    #[test]
    fn a_gap_or_stale_part_is_ignored() {
        let value = vec![1u8, 2, 3, 4, 5];
        let key = Blake2b256Hash::create(&value);
        let parts = split_parts(key, &value, 2);
        let mut fetch = ValueFetch::new(vec![DeferredValue { key }]).expect("non-empty");

        // Offset skips ahead of the empty buffer: ignored.
        assert_eq!(fetch.receive(parts[1].clone()), PartOutcome::Ignored);
        assert_eq!(fetch.next_part().unwrap().offset, 0);

        // The first part advances.
        assert_eq!(fetch.receive(parts[0].clone()), PartOutcome::Advanced);
        assert_eq!(fetch.next_part().unwrap().offset, 2);

        // A stale part (offset 0) is ignored; so is an over-reaching part (claims a larger size).
        assert_eq!(fetch.receive(parts[0].clone()), PartOutcome::Ignored);
        let mut over = parts[1].clone();
        over.size = 2; // ends past the claimed size when appended to the 2-byte buffer
        assert_eq!(fetch.receive(over), PartOutcome::Ignored);
        assert_eq!(fetch.next_part().unwrap().offset, 2);
    }

    /// **Law 135b (`an_unvalidated_value_is_not_imported`)**: parts that complete the claimed size
    /// but do not hash to the leaf key are dropped (`Repeated`) and nothing is imported.
    #[test]
    fn an_unvalidated_value_is_not_imported() {
        let value = vec![1u8, 2, 3, 4];
        let wrong_key = Blake2b256Hash::create(&[9u8, 9, 9]);
        let parts = split_parts(wrong_key, &value, 2);
        let mut fetch = ValueFetch::new(vec![DeferredValue { key: wrong_key }]).expect("non-empty");
        assert_eq!(fetch.receive(parts[0].clone()), PartOutcome::Advanced);
        assert_eq!(fetch.receive(parts[1].clone()), PartOutcome::Repeated);
        assert!(!fetch.is_complete(), "the invalid value is not imported");
        assert_eq!(fetch.take_imported(), None);
        assert_eq!(
            fetch.next_part().unwrap().offset,
            0,
            "the value is requested again from the start"
        );
    }

    #[test]
    fn a_page_budget_is_derived_from_the_stream_limit() {
        assert_eq!(
            state_page_byte_budget(DEFAULT_MAX_STREAM_MESSAGE_SIZE),
            PAGE_BUDGET_CEILING
        );
        assert_eq!(state_page_byte_budget(1024), PAGE_BUDGET_FLOOR);
    }
}
