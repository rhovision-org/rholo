//! Streamed-message reassembly.
//!
//! Mirrors `comm/src/main/scala/coop/rchain/comm/transport/StreamHandler.scala`. The Monix
//! `Observable` fold becomes a plain fold over `&[Chunk]`, and the `TrieMap` cache becomes a
//! `HashMap<String, Vec<u8>>`.
//!
//! **Law 132b slice.** The old `Streamed { header: Option<Header>, read_so_far, circuit }` admitted
//! data before a header, a second header, and completion with the wrong length as ordinary field
//! combinations. [`StreamState`] is now an opaque phase-indexed state: `awaiting-header`,
//! `receiving`, `complete` or `failed`. The checked constructor is the only way to obtain a
//! `receiving` state (its byte count is within the declared length for an uncompressed stream); a
//! data chunk before a header and a duplicate header are named errors; `to_result` succeeds only
//! from `complete`.

use std::collections::HashMap;
use std::fmt;

use rchain_models::comm::protocol::{chunk, Chunk};
use rchain_shared::refined::WireLen;
use rchain_shared::typed::stream::{StreamWindow, StreamWindowError};
use rchain_shared::typed_state::NonEmptyReason;

use crate::peer_node::PeerNode;
use crate::rp::protocol_helper::blob;
use crate::transport::chunker::Blob;

/// A streamed-message header (the local `Header`, distinct from the routing `Header`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Header {
    pub sender: PeerNode,
    pub type_id: String,
    pub content_length: WireLen,
    pub network_id: String,
    pub compressed: bool,
}

/// A stream error (port of `StreamHandler.StreamError`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StreamError {
    WrongNetworkId,
    MaxSizeReached,
    NotFullMessage(NonEmptyReason),
    Unexpected(NonEmptyReason),
    /// The streamed header's sender is not the identity its certificate proves (AUDIT C115). A
    /// distinct variant from `WrongNetworkId`: both refuse the same way, and an operator reading a log
    /// needs to know which of the two the node rejected.
    SenderNotVerified,
    /// A data chunk arrived before the stream header. The old shape wrote it into the cache and
    /// only discovered there was no header at `to_result` time.
    DataBeforeHeader,
    /// A second header arrived on a stream that already has one.
    DuplicateHeader,
    /// An uncompressed stream declared fewer bytes than it carried.
    LengthExceeded {
        declared: u32,
        received: u64,
    },
}

impl fmt::Display for StreamError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StreamError::WrongNetworkId => f.write_str("wrong network id"),
            StreamError::MaxSizeReached => f.write_str("max size reached"),
            StreamError::NotFullMessage(s) => write!(f, "not full message: {s}"),
            StreamError::Unexpected(s) => write!(f, "unexpected stream error: {s}"),
            StreamError::SenderNotVerified => f.write_str("sender not verified"),
            StreamError::DataBeforeHeader => f.write_str("data before header"),
            StreamError::DuplicateHeader => f.write_str("duplicate header"),
            StreamError::LengthExceeded { declared, received } => {
                write!(f, "stream declared {declared} bytes but carried {received}")
            }
        }
    }
}

/// The stream circuit state (port of `Circuit`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Circuit {
    Opened(StreamError),
    Closed,
}

impl Circuit {
    pub fn broken(&self) -> bool {
        matches!(self, Circuit::Opened(_))
    }
}

/// The stream phases as a read-only view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StreamPhase {
    AwaitingHeader,
    Receiving,
    Complete,
    Failed,
}

/// The phase-shaped view a circuit breaker reads. There is no optional header field: an
/// `Awaiting`/`Failed` view has no header, while `Receiving`/`Complete` always has one.
#[derive(Clone, Copy, Debug)]
pub enum StreamView<'a> {
    Awaiting {
        key: &'a str,
    },
    Receiving {
        key: &'a str,
        header: &'a Header,
        read_so_far: i64,
    },
    Complete {
        key: &'a str,
        header: &'a Header,
    },
    Failed {
        key: &'a str,
        error: &'a StreamError,
    },
}

impl<'a> StreamView<'a> {
    pub fn key(&self) -> &'a str {
        match self {
            StreamView::Awaiting { key }
            | StreamView::Receiving { key, .. }
            | StreamView::Complete { key, .. }
            | StreamView::Failed { key, .. } => key,
        }
    }

    pub fn header(&self) -> Option<&'a Header> {
        match self {
            StreamView::Receiving { header, .. } | StreamView::Complete { header, .. } => {
                Some(header)
            }
            StreamView::Awaiting { .. } | StreamView::Failed { .. } => None,
        }
    }

    pub fn read_so_far(&self) -> i64 {
        match self {
            StreamView::Receiving { read_so_far, .. } => *read_so_far,
            StreamView::Complete { header, .. } => i64::from(u32::from(header.content_length)),
            StreamView::Awaiting { .. } | StreamView::Failed { .. } => 0,
        }
    }
}

/// A circuit breaker deciding whether a stream has reached an error state.
pub type CircuitBreaker = dyn for<'a> Fn(&StreamView<'a>) -> Circuit;

/// The checked receiving phase: the header plus a byte count that never exceeds an uncompressed
/// stream's declared length. Its fields are private and the only constructors are
/// [`Receiving::start`] and [`Receiving::advance`].
#[derive(Clone, Debug, PartialEq, Eq)]
struct Receiving {
    key: String,
    header: Header,
    window: StreamWindow,
}

impl Receiving {
    fn start(key: String, header: Header) -> Self {
        let window = StreamWindow::start(u32::from(header.content_length), header.compressed);
        Self {
            key,
            header,
            window,
        }
    }

    fn advance(&self, added: u64) -> Result<Self, StreamError> {
        let window = self.window.advance(added).map_err(|error| match error {
            StreamWindowError::MaxSizeReached => StreamError::MaxSizeReached,
            StreamWindowError::LengthExceeded { declared, received } => {
                StreamError::LengthExceeded { declared, received }
            }
        })?;
        Ok(Self {
            key: self.key.clone(),
            header: self.header.clone(),
            window,
        })
    }

    fn is_complete(&self) -> bool {
        self.window.is_complete()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum StreamInner {
    AwaitingHeader { key: String },
    Receiving(Receiving),
    Complete { key: String, header: Header },
    Failed { key: String, error: StreamError },
}

/// The opaque reassembly state. Its fields are private; only the transition functions below can
/// move it between phases.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StreamState(StreamInner);

impl StreamState {
    pub fn new(key: String) -> Self {
        Self(StreamInner::AwaitingHeader { key })
    }

    /// A stream state carrying a named failure. It is not created by `collect` on a chunk error
    /// (that returns the error to the caller); it exists for a caller that records the failure as
    /// state and wants `to_result` to keep refusing it.
    pub fn failed(key: String, error: StreamError) -> Self {
        Self(StreamInner::Failed { key, error })
    }

    /// The current phase.
    pub fn phase(&self) -> StreamPhase {
        match &self.0 {
            StreamInner::AwaitingHeader { .. } => StreamPhase::AwaitingHeader,
            StreamInner::Receiving(_) => StreamPhase::Receiving,
            StreamInner::Complete { .. } => StreamPhase::Complete,
            StreamInner::Failed { .. } => StreamPhase::Failed,
        }
    }

    pub fn key(&self) -> &str {
        match &self.0 {
            StreamInner::AwaitingHeader { key }
            | StreamInner::Complete { key, .. }
            | StreamInner::Failed { key, .. } => key,
            StreamInner::Receiving(r) => &r.key,
        }
    }

    /// The admitted header, present only after a header chunk.
    pub fn header(&self) -> Option<&Header> {
        match &self.0 {
            StreamInner::Receiving(r) => Some(&r.header),
            StreamInner::Complete { header, .. } => Some(header),
            _ => None,
        }
    }

    /// Encoded bytes received so far.
    pub fn read_so_far(&self) -> i64 {
        match &self.0 {
            StreamInner::Receiving(r) => i64::try_from(r.window.received()).unwrap_or(i64::MAX),
            _ => 0,
        }
    }

    fn view(&self) -> StreamView<'_> {
        match &self.0 {
            StreamInner::AwaitingHeader { key } => StreamView::Awaiting { key },
            StreamInner::Receiving(r) => StreamView::Receiving {
                key: &r.key,
                header: &r.header,
                read_so_far: i64::try_from(r.window.received()).unwrap_or(i64::MAX),
            },
            StreamInner::Complete { key, header } => StreamView::Complete { key, header },
            StreamInner::Failed { key, error } => StreamView::Failed { key, error },
        }
    }
}

fn check_breaker(state: &StreamState, breaker: &CircuitBreaker) -> Result<(), StreamError> {
    match breaker(&state.view()) {
        Circuit::Closed => Ok(()),
        Circuit::Opened(error) => Err(error),
    }
}

fn parse_header(
    header: &rchain_models::comm::protocol::ChunkHeader,
) -> Result<Header, StreamError> {
    let sender = header.sender.as_ref().ok_or_else(|| {
        StreamError::Unexpected(NonEmptyReason::or_fallback("chunk header missing sender"))
    })?;
    Ok(Header {
        sender: PeerNode::from_node(sender)
            .map_err(|e| StreamError::Unexpected(NonEmptyReason::or_fallback(e.message())))?,
        type_id: header.type_id.clone(),
        content_length: WireLen::try_from(header.content_length)
            .map_err(|e| StreamError::Unexpected(NonEmptyReason::or_fallback(e.to_string())))?,
        network_id: header.network_id.clone(),
        compressed: header.compressed,
    })
}

/// The pure one-chunk transition. This is the only phase transition for reassembly; `collect`
/// loops it, maintains the blob cache beside it and consults the circuit breaker.
fn step(stmd: &StreamState, chunk: &Chunk) -> Result<StreamState, StreamError> {
    match &chunk.content {
        Some(chunk::Content::Header(h)) => {
            let header = parse_header(h)?;
            match &stmd.0 {
                StreamInner::AwaitingHeader { key } => Ok(StreamState(StreamInner::Receiving(
                    Receiving::start(key.clone(), header),
                ))),
                StreamInner::Receiving(_) | StreamInner::Complete { .. } => {
                    Err(StreamError::DuplicateHeader)
                }
                StreamInner::Failed { .. } => Err(StreamError::Unexpected(
                    NonEmptyReason::or_fallback("a chunk arrived after the stream failed"),
                )),
            }
        }
        Some(chunk::Content::Data(d)) => match &stmd.0 {
            StreamInner::AwaitingHeader { .. } => Err(StreamError::DataBeforeHeader),
            StreamInner::Receiving(r) => {
                let added =
                    u64::try_from(d.content_data.len()).map_err(|_| StreamError::MaxSizeReached)?;
                Ok(StreamState(StreamInner::Receiving(r.advance(added)?)))
            }
            StreamInner::Complete { .. } | StreamInner::Failed { .. } => {
                Err(StreamError::Unexpected(NonEmptyReason::or_fallback(
                    "a data chunk arrived after the stream completed or failed",
                )))
            }
        },
        None => Err(StreamError::NotFullMessage(NonEmptyReason::or_fallback(
            "Not all data received",
        ))),
    }
}

/// Finalize a receiving phase once the chunk list ends. An uncompressed stream completes only on
/// its exact declared length; a compressed stream's wire length differs from `content_length` (the
/// decompressed length) and is checked by `decompress_content`.
fn finish(stmd: &StreamState) -> StreamState {
    match &stmd.0 {
        StreamInner::Receiving(r) if r.is_complete() => StreamState(StreamInner::Complete {
            key: r.key.clone(),
            header: r.header.clone(),
        }),
        _ => stmd.clone(),
    }
}

/// Reassemble chunks into a typed stream state, honoring the circuit breaker.
///
/// `init` is `StreamState::new(key)`. The returned state is `Receiving` or `Complete` when every
/// chunk was accepted, or `Err` for a named refusal. An incomplete (or headerless) state is left
/// non-complete, and [`to_result`] rejects it; this function never upgrades it silently.
pub fn collect(
    init: &StreamState,
    chunks: &[Chunk],
    breaker: &CircuitBreaker,
    cache: &mut HashMap<String, Vec<u8>>,
) -> Result<StreamState, StreamError> {
    let mut stmd = init.clone();
    for chunk in chunks {
        let next = step(&stmd, chunk)?;
        if let Some(chunk::Content::Data(d)) = &chunk.content {
            cache
                .entry(next.key().to_string())
                .or_default()
                .extend_from_slice(&d.content_data);
        }
        check_breaker(&next, breaker)?;
        stmd = next;
    }
    Ok(finish(&stmd))
}

/// Check that a completed stream is full and produce a `StreamMessage` (port of `toResult`).
/// Only the `Complete` phase has a result; every other phase is a named `NotFullMessage`.
pub fn to_result(
    stmd: &StreamState,
) -> Result<crate::transport::messages::StreamMessage, StreamError> {
    match &stmd.0 {
        StreamInner::Complete { key, header } => Ok(crate::transport::messages::StreamMessage {
            sender: header.sender.clone(),
            type_id: header.type_id.clone(),
            key: key.clone(),
            compressed: header.compressed,
            content_length: header.content_length,
        }),
        StreamInner::Failed { error, .. } => Err(error.clone()),
        _ => Err(StreamError::NotFullMessage(NonEmptyReason::or_fallback(
            format!("{stmd:?}"),
        ))),
    }
}

/// Reassemble a `Blob` from a `StreamMessage` and its cached bytes (port of `restore`).
pub fn restore(
    msg: &crate::transport::messages::StreamMessage,
    cache: &mut HashMap<String, Vec<u8>>,
    max_decompressed_size: usize,
) -> Result<Blob, String> {
    let content = cache
        .remove(&msg.key)
        .ok_or_else(|| "Could not read streamed data from cache".to_string())?;
    let decompressed = decompress_content(
        &content,
        msg.compressed,
        msg.content_length,
        max_decompressed_size,
    )?;
    Ok(blob(msg.sender.clone(), msg.type_id.clone(), decompressed))
}

/// Decompress if flagged (port of `decompressContent`).
pub fn decompress_content(
    raw: &[u8],
    compressed: bool,
    content_length: WireLen,
    max_decompressed_size: usize,
) -> Result<Vec<u8>, String> {
    if compressed {
        let length = usize::try_from(u32::from(content_length))
            .map_err(|_| "content length too large".to_string())?;
        // Reject *before* allocating: `content_length` comes from the untrusted stream header and
        // `lz4_flex::block::decompress` allocates exactly that many bytes, so a huge declared size
        // must be capped here (the receiver's compressed-byte cap does not bound the decompressed
        // size).
        if length > max_decompressed_size {
            return Err(format!(
                "decompressed content length {length} exceeds cap {max_decompressed_size}"
            ));
        }
        rchain_shared::compression::decompress(raw, length)
            .ok_or_else(|| "Could not decompress data".to_string())
    } else {
        Ok(raw.to_vec())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::peer_node::NodeIdentifier;
    use rchain_models::comm::protocol::{ChunkData, ChunkHeader};

    fn peer() -> PeerNode {
        PeerNode::from(
            NodeIdentifier::new(vec![1, 2, 3]),
            "host".into(),
            rchain_shared::refined::Port::new(40400),
            rchain_shared::refined::Port::new(40404),
        )
    }

    fn header_chunk(content_length: i32, compressed: bool) -> Chunk {
        Chunk {
            content: Some(chunk::Content::Header(ChunkHeader {
                sender: Some(peer().to_node()),
                type_id: "BlockMessage".to_string(),
                compressed,
                content_length,
                network_id: "testnet".to_string(),
            })),
        }
    }

    fn data_chunk(data: &[u8]) -> Chunk {
        Chunk {
            content: Some(chunk::Content::Data(ChunkData {
                content_data: data.to_vec(),
            })),
        }
    }

    fn closed_breaker(_: &StreamView<'_>) -> Circuit {
        Circuit::Closed
    }

    #[test]
    fn collect_and_to_result_reassembles() {
        let init = StreamState::new("k".to_string());
        let chunks = vec![
            header_chunk(6, false),
            data_chunk(&[1, 2, 3]),
            data_chunk(&[4, 5, 6]),
        ];
        let mut cache = HashMap::new();
        let stmd = collect(&init, &chunks, &closed_breaker, &mut cache).unwrap();
        assert_eq!(stmd.phase(), StreamPhase::Complete);
        let msg = to_result(&stmd).unwrap();
        assert_eq!(u32::from(msg.content_length), 6);
        assert_eq!(msg.type_id, "BlockMessage");
    }

    #[test]
    fn an_incomplete_stream_is_not_complete() {
        let init = StreamState::new("k".to_string());
        let chunks = vec![header_chunk(6, false), data_chunk(&[1, 2])];
        let mut cache = HashMap::new();
        let stmd = collect(&init, &chunks, &closed_breaker, &mut cache).unwrap();
        assert_eq!(stmd.phase(), StreamPhase::Receiving);
        assert!(matches!(
            to_result(&stmd),
            Err(StreamError::NotFullMessage(_))
        ));
    }

    /// A data chunk before the header is a named refusal; it is not buffered and cannot become a
    /// result later.
    #[test]
    fn data_before_a_header_is_refused() {
        let init = StreamState::new("k".to_string());
        let chunks = vec![data_chunk(&[1, 2, 3]), header_chunk(3, false)];
        let mut cache = HashMap::new();
        let error = collect(&init, &chunks, &closed_breaker, &mut cache).unwrap_err();
        assert_eq!(error, StreamError::DataBeforeHeader);
        assert!(cache.is_empty(), "a refused chunk is not cached");
    }

    /// A second header is not merged as if it were data; it is a named refusal.
    #[test]
    fn a_duplicate_header_is_refused() {
        let init = StreamState::new("k".to_string());
        let chunks = vec![header_chunk(3, false), header_chunk(3, false)];
        let mut cache = HashMap::new();
        assert_eq!(
            collect(&init, &chunks, &closed_breaker, &mut cache).unwrap_err(),
            StreamError::DuplicateHeader
        );
    }

    /// An uncompressed stream cannot carry more bytes than it declared.
    #[test]
    fn an_over_length_stream_is_refused() {
        let init = StreamState::new("k".to_string());
        let chunks = vec![header_chunk(2, false), data_chunk(&[1, 2, 3])];
        let mut cache = HashMap::new();
        assert_eq!(
            collect(&init, &chunks, &closed_breaker, &mut cache).unwrap_err(),
            StreamError::LengthExceeded {
                declared: 2,
                received: 3
            }
        );
    }

    /// `to_result` is defined only on a complete stream; an awaited header and an incomplete
    /// receiving state are both named refusals.
    #[test]
    fn only_a_complete_stream_has_a_result() {
        let init = StreamState::new("k".to_string());
        assert!(matches!(
            to_result(&init),
            Err(StreamError::NotFullMessage(_))
        ));
        let chunks = vec![header_chunk(6, false), data_chunk(&[1, 2])];
        let mut cache = HashMap::new();
        let stmd = collect(&init, &chunks, &closed_breaker, &mut cache).unwrap();
        assert!(matches!(
            to_result(&stmd),
            Err(StreamError::NotFullMessage(_))
        ));
    }

    /// The breaker sees the admitted header and byte count through the read-only view.
    #[test]
    fn the_breaker_reads_the_stream_view() {
        let init = StreamState::new("k".to_string());
        let chunks = vec![header_chunk(6, false), data_chunk(&[1, 2, 3])];
        let mut cache = HashMap::new();
        let breaker = |view: &StreamView<'_>| {
            if view.read_so_far() > 2 {
                Circuit::Opened(StreamError::MaxSizeReached)
            } else {
                Circuit::Closed
            }
        };
        assert_eq!(
            collect(&init, &chunks, &breaker, &mut cache).unwrap_err(),
            StreamError::MaxSizeReached
        );
    }
    #[test]
    fn a_failed_stream_has_no_result() {
        let failed = StreamState::failed("k".to_string(), StreamError::DataBeforeHeader);
        assert_eq!(failed.phase(), StreamPhase::Failed);
        assert_eq!(to_result(&failed), Err(StreamError::DataBeforeHeader));
    }
    #[test]
    fn restore_decompresses() {
        let raw = b"hello world hello world hello world".to_vec();
        let compressed = rchain_shared::compression::compress(&raw);
        let msg = crate::transport::messages::StreamMessage {
            sender: peer(),
            type_id: "BlockMessage".to_string(),
            key: "k".to_string(),
            compressed: true,
            content_length: WireLen::try_from(raw.len()).unwrap(),
        };
        let mut cache = HashMap::from([("k".to_string(), compressed)]);
        let blob = restore(&msg, &mut cache, raw.len() * 2).unwrap();
        assert_eq!(blob.packet.content, raw);
    }

    #[test]
    fn restore_rejects_oversized_decompressed_content() {
        let raw = b"hello world hello world hello world".to_vec();
        let compressed = rchain_shared::compression::compress(&raw);
        // Declared content length is within the WireLen range, but far exceeds the cap.
        let msg = crate::transport::messages::StreamMessage {
            sender: peer(),
            type_id: "BlockMessage".to_string(),
            key: "k".to_string(),
            compressed: true,
            content_length: WireLen::try_from(1_000_000usize).unwrap(),
        };
        let mut cache = HashMap::from([("k".to_string(), compressed)]);
        // Cap is far smaller than the declared length: reject without allocating 1 MB.
        match restore(&msg, &mut cache, 1024) {
            Err(e) => assert!(e.contains("exceeds cap"), "unexpected error: {e}"),
            Ok(_) => panic!("expected rejection"),
        }
    }
}
