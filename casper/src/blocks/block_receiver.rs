//! Block receiver (port of `blocks/BlockReceiver.scala`).
//!
//! The pure `BlockReceiverState` state machine (begin/end storing + finished), the `not_validated`
//! helper, and the `apply` stream wiring (incoming + validated block streams → validation queue)
//! are ported.

use rchain_shared::chan;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;

use rchain_block_storage::block_store::BlockStore;
use rchain_block_storage::dag::dag_storage::BlockDagStorage;
use rchain_models::block_hash::BlockHash;
use rchain_models::casper::protocol::casper_message::BlockMessage;
use rchain_shared::lmdb::is_storage_exhausted;
use rchain_shared::log::{Log, LogSource};
use tokio::sync::mpsc;

use crate::block_disposition::{BlockDispositionStore, BodyDispositionWriter, PendingStage};
use crate::blocks::block_processor;
use crate::blocks::block_retriever::BlockRetriever;
use crate::engine::node_running::MAX_PENDING_BLOCKS;
use crate::validate::VerifiedBlock;

/// Reserved capacity for missing parents of blocks already pending in the receiver.
/// Finite: an attacker can never turn pending dependencies into unbounded state.
const MAX_DEPENDENCY_HEADROOM: usize = 32;

/// **The live receiver-cap reading.** Sampled by the node's 5 s ticker from the receiver state it
/// already owns (see `BlockReceiverState::pending_blocks`); `/health` publishes it as
/// `blockPipeline` and nothing gates on it. This is the queue the 1024 cap applies to — not the
/// validated mpsc queue the stage observers measure.
static PENDING_BLOCKS: AtomicUsize = AtomicUsize::new(0);
static PEAK_PENDING_BLOCKS: AtomicUsize = AtomicUsize::new(0);

/// **The receiver stopped because the store is full** (C301's D3). Ordinary store failures are
/// logged and the block skipped, because the peer or retriever offers it again; a full disk is not
/// retryable by the network and skipping every block would leave a node that falls behind while
/// logging. The flag is set at the write that fails with ENOSPC and the loop breaks. A surface or a
/// test reads it through [`storage_exhausted`] rather than parsing the log.
static STORAGE_EXHAUSTED: AtomicBool = AtomicBool::new(false);

/// Whether a body or disposition write failed because the disk is full (C301's D3). Once true, the
/// receiver has stopped and the condition needs the operator — free space and restart — not a retry.
pub fn storage_exhausted() -> bool {
    STORAGE_EXHAUSTED.load(Ordering::SeqCst)
}

/// Record a sample. Advisory: no readiness term, no gate consumption.
pub fn observe_pending(pending: usize) {
    PENDING_BLOCKS.store(pending, Ordering::Relaxed);
    PEAK_PENDING_BLOCKS.fetch_max(pending, Ordering::Relaxed);
}

/// `(pending, sampled peak)` — the last sample and the high-water mark since process start.
pub fn pending_sample() -> (usize, usize) {
    (
        PENDING_BLOCKS.load(Ordering::Relaxed),
        PEAK_PENDING_BLOCKS.load(Ordering::Relaxed),
    )
}

/// **The aggregate backlog's other two stages** (F-U19-11). `blocks_st` is `pending_sample`;
/// the validated mpsc queue and the incoming mpsc queue are these. Advisory like `pending_sample`.
static VALIDATED_QUEUE: AtomicUsize = AtomicUsize::new(0);
static INCOMING_QUEUE: AtomicUsize = AtomicUsize::new(0);

/// Record the validated mpsc queue's depth. Called from the stage observer.
pub fn observe_validated_queue(depth: usize) {
    VALIDATED_QUEUE.store(depth, Ordering::Relaxed);
}

/// Record the incoming mpsc queue's depth. Called from the receiver's 5 s sampler.
pub fn observe_incoming_queue(depth: usize) {
    INCOMING_QUEUE.store(depth, Ordering::Relaxed);
}

/// `(validated, incoming)` — the last samples of the two mpsc stages.
pub fn queue_sample() -> (usize, usize) {
    (
        VALIDATED_QUEUE.load(Ordering::Relaxed),
        INCOMING_QUEUE.load(Ordering::Relaxed),
    )
}

/// Block-receive status (port of `RecvStatus`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecvStatus {
    /// Begin checking and storing block.
    BeginStoreBlock,
    /// Block stored in the block store, waiting for validation and DAG insertion.
    EndStoreBlock,
    /// Block sent to validation.
    PendingValidation,
    /// Requested missing dependencies.
    Requested,
}

/// The result of [`BlockReceiverState::claim_reoffer`]: whether the runtime sweep may dispatch a
/// stored pending body, and whether the claim moved the receiver's own state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReofferClaim {
    /// The receiver held the body at `EndStoreBlock`; the sweep now owns the dispatch.
    Claimed,
    /// The receiver holds no in-memory claim; the sweep owns the dispatch.
    NotHeld,
    /// The receiver already has it in flight (or in a state the sweep must not touch).
    Owned,
}

/// A named refusal from a block-ingress transition. The state is unchanged when this is returned.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IngressError {
    /// The block was not in the phase the transition requires.
    UnexpectedPhase {
        id: String,
        actual: Option<&'static str>,
    },
    /// The advertised pending/dependency bound was already full.
    Capacity { id: String, stored: usize },
    /// `finished` was called for a block the receiver does not hold as stored.
    UnknownBlock { id: String },
    /// A waiting phase would have had an empty missing-parent set.
    EmptyMissing { id: String },
}

impl std::fmt::Display for IngressError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            IngressError::UnexpectedPhase { id, actual } => write!(
                f,
                "Received should be called only in begin received state, actual: {actual:?}, hash: {id}"
            ),
            IngressError::Capacity { id, stored } => {
                write!(f, "block receiver state full ({stored} blocks); cannot admit {id}")
            }
            IngressError::UnknownBlock { id } => {
                write!(f, "Calling finished on unexpected block hash {id}.")
            }
            IngressError::EmptyMissing { id } => {
                write!(f, "block {id} would be waiting with no missing parents")
            }
        }
    }
}

/// A waiting block's non-empty missing-parent set. Construction refuses the empty set, so a
/// `Tracked::Waiting` entry cannot carry an empty dependency set.
#[derive(Clone, Debug, PartialEq, Eq)]
struct MissingParents<MId: Ord + Clone + std::fmt::Debug> {
    missing: BTreeSet<MId>,
}

impl<MId: Ord + Clone + std::fmt::Debug> MissingParents<MId> {
    fn try_new(missing: BTreeSet<MId>) -> Option<Self> {
        if missing.is_empty() {
            None
        } else {
            Some(Self { missing })
        }
    }

    fn remove(&mut self, parent: &MId) -> bool {
        self.missing.remove(parent);
        self.missing.is_empty()
    }

    fn as_set(&self) -> &BTreeSet<MId> {
        &self.missing
    }
}

/// One block's single ingress phase. The three old maps could disagree; here a block id has
/// exactly one entry and its phase names what is still missing.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Tracked<MId: Ord + Clone + std::fmt::Debug> {
    /// A missing parent was requested and no body is stored.
    Requested,
    /// The body reservation is held while the store runs.
    Storing,
    /// The body is stored and at least one parent is still missing.
    Waiting {
        parents: BTreeSet<MId>,
        missing: MissingParents<MId>,
    },
    /// The body is stored and every parent is validated.
    Ready { parents: BTreeSet<MId> },
    /// The body is in the validation/re-offer path.
    PendingValidation { parents: BTreeSet<MId> },
}

impl<MId: Ord + Clone + std::fmt::Debug> Tracked<MId> {
    fn is_stored(&self) -> bool {
        matches!(
            self,
            Tracked::Waiting { .. } | Tracked::Ready { .. } | Tracked::PendingValidation { .. }
        )
    }

    fn parents(&self) -> Option<&BTreeSet<MId>> {
        match self {
            Tracked::Waiting { parents, .. }
            | Tracked::Ready { parents }
            | Tracked::PendingValidation { parents } => Some(parents),
            Tracked::Requested | Tracked::Storing => None,
        }
    }

    fn phase_label(&self) -> &'static str {
        match self {
            Tracked::Requested => "requested",
            Tracked::Storing => "storing",
            Tracked::Waiting { .. } => "waiting",
            Tracked::Ready { .. } => "ready",
            Tracked::PendingValidation { .. } => "pending-validation",
        }
    }
}

/// The read-only phase view of one tracked block id.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlockTrackPhase {
    Requested,
    Storing,
    Waiting,
    Ready,
    PendingValidation,
}

impl<MId: Ord + Clone + std::fmt::Debug> Tracked<MId> {
    fn public_phase(&self) -> BlockTrackPhase {
        match self {
            Tracked::Requested => BlockTrackPhase::Requested,
            Tracked::Storing => BlockTrackPhase::Storing,
            Tracked::Waiting { .. } => BlockTrackPhase::Waiting,
            Tracked::Ready { .. } => BlockTrackPhase::Ready,
            Tracked::PendingValidation { .. } => BlockTrackPhase::PendingValidation,
        }
    }
}

/// Block receiver state (port of `BlockReceiverState`).
///
/// **Law 132a slice.** The pre-fix state stored the same block across three maps (`blocks_st`,
/// `receive_st`, `child_relations`) whose entries could disagree. It is now one map from block id
/// to a phase-indexed [`Tracked`] entry; parent/child relations are derived from the entries'
/// `parents` sets, so there is no second relation to drift. The public methods preserve the old
/// transitions (including the idempotent no-ops), while an invariant violation is a named error.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlockReceiverState<MId: Ord + Clone + std::fmt::Debug> {
    entries: BTreeMap<MId, Tracked<MId>>,
}

impl<MId: Ord + Clone + std::fmt::Debug> BlockReceiverState<MId> {
    /// Create an empty receiver state (port of `BlockReceiverState.apply`).
    pub fn new() -> Self {
        BlockReceiverState {
            entries: BTreeMap::new(),
        }
    }

    /// **The queue the 1024 cap is on.** `"block receiver state full (1024 blocks)"` is emitted
    /// when this count reaches `MAX_PENDING_BLOCKS`; the validated mpsc queue that the stage
    /// observers measure is a **different** queue. #522 needs this one (M5-06's audit correction).
    pub fn pending_blocks(&self) -> usize {
        self.entries
            .values()
            .filter(|entry| entry.is_stored())
            .count()
    }

    /// The phase of one tracked block id, if the receiver holds an entry for it. Reading the view
    /// cannot change the phase.
    pub fn tracked_phase(&self, id: &MId) -> Option<BlockTrackPhase> {
        self.entries.get(id).map(Tracked::public_phase)
    }

    /// The still-missing parent set of a waiting block, if it is waiting.
    pub fn missing_parents(&self, id: &MId) -> Option<&BTreeSet<MId>> {
        match self.entries.get(id) {
            Some(Tracked::Waiting { missing, .. }) => Some(missing.as_set()),
            _ => None,
        }
    }

    /// The stored entries whose recorded justifications include `parent`. Derived from the one
    /// map, so no child relation can exist without its parent entry.
    fn children_of(&self, parent: &MId) -> BTreeSet<MId> {
        self.entries
            .iter()
            .filter(|(child, entry)| {
                *child != parent
                    && entry
                        .parents()
                        .is_some_and(|parents| parents.contains(parent))
            })
            .map(|(child, _)| child.clone())
            .collect()
    }

    fn has_children(&self, id: &MId) -> bool {
        !self.children_of(id).is_empty()
    }

    /// Begin storing a block, marking it to prevent duplicate threads storing the same block. The
    /// returned flag is `true` when storing should proceed (port of `beginStored`).
    pub fn begin_stored(&self, id: MId) -> (Self, bool) {
        let expected_receive = matches!(self.entries.get(&id), None | Some(Tracked::Requested));
        if expected_receive {
            let mut next = self.clone();
            next.entries.insert(id, Tracked::Storing);
            (next, true)
        } else {
            (self.clone(), false)
        }
    }

    /// Undo a begin-stored reservation when a store read or capacity check fails.
    /// A dependency which children still need stays Requested; an unrelated refusal becomes
    /// unknown again. Neither is permanently stuck at BeginStoreBlock.
    pub fn abort_stored(&self, id: &MId) -> Self {
        let mut next = self.clone();
        if matches!(next.entries.get(id), Some(Tracked::Storing)) {
            if next.has_children(id) {
                next.entries.insert(id.clone(), Tracked::Requested);
            } else {
                next.entries.remove(id);
            }
        }
        next
    }

    /// **Claim a stored body for the runtime re-offer sweep** (Law 88c), under the receiver's own
    /// lock, so a sweep cannot dispatch a body the receiver is about to release.
    ///
    /// * `NotHeld` — the receiver has no in-memory stored claim (the overflow refusal path dropped
    ///   it, this is a post-restart row, or the parent request is still only `Requested`/`Storing`).
    /// * `Claimed` — the receiver holds a ready body; this moves it to `PendingValidation`, which
    ///   `begin_stored` refuses, so a concurrent delivery cannot dispatch it a second time.
    /// * `Owned` — already in flight, still waiting on parents, or otherwise not the sweep's to take.
    pub fn claim_reoffer(&mut self, id: &MId) -> ReofferClaim {
        match self.entries.get(id) {
            None | Some(Tracked::Requested) | Some(Tracked::Storing) => ReofferClaim::NotHeld,
            Some(Tracked::Ready { parents }) => {
                let parents = parents.clone();
                self.entries
                    .insert(id.clone(), Tracked::PendingValidation { parents });
                ReofferClaim::Claimed
            }
            Some(Tracked::Waiting { parents, .. }) => {
                // A re-offer only reaches here after its own missing-justification check says the
                // parents are in the DAG; the receiver's waiting entry can be stale, and the old
                // transition claimed it rather than leaving the block undispatched.
                let parents = parents.clone();
                self.entries
                    .insert(id.clone(), Tracked::PendingValidation { parents });
                ReofferClaim::Claimed
            }
            Some(Tracked::PendingValidation { .. }) => ReofferClaim::Owned,
        }
    }

    /// Storing of the block is done, waiting validation. Returns the updated state and the unseen
    /// parent dependencies (port of `endStored`). The Scala `assert` is a `Result` error here so an
    /// invariant violation is logged and the block skipped rather than panicking the task.
    pub fn end_stored(
        &self,
        id: MId,
        parents: Vec<(MId, bool)>,
    ) -> Result<(Self, BTreeSet<MId>), IngressError> {
        let not_stored: BTreeSet<MId> = parents
            .iter()
            .filter(|(_, not_stored)| *not_stored)
            .map(|(parent, _)| parent.clone())
            .collect();
        self.end_stored_awaiting(id, parents, not_stored)
    }

    /// [`end_stored`](Self::end_stored), with the block's dependencies given explicitly: `awaiting` is every
    /// parent that is **not yet validated into the DAG**, which is what the block must wait for.
    ///
    /// **Waiting on "not stored" was not enough (#223).** `end_stored` records only the parents missing
    /// from the block store, so a block whose parents are *stored but not yet validated* — every block a
    /// rejoining validator receives in a burst — has an empty dependency set. Here the dependency set is the
    /// parents not yet in the DAG, so a block is released only when the last of them finishes. The caller
    /// computes `awaiting` while holding the state lock, so no parent can finish between the read and
    /// this call: a parent's `finished` needs the same lock and runs only after its DAG insert.
    pub fn end_stored_awaiting(
        &self,
        id: MId,
        parents: Vec<(MId, bool)>,
        awaiting: BTreeSet<MId>,
    ) -> Result<(Self, BTreeSet<MId>), IngressError> {
        let current = self.entries.get(&id);
        if !matches!(current, Some(Tracked::Storing)) {
            return Err(IngressError::UnexpectedPhase {
                id: format!("{id:?}"),
                actual: current.map(Tracked::phase_label),
            });
        }

        // R29 bounds unsolicited blocks at MAX_PENDING_BLOCKS. Reserve a small,
        // finite allowance for missing parents of blocks already admitted.
        // Refusing those parents when the ordinary bound is full deadlocks
        // the receiver: none of their waiting children can be validated.
        // Never evict a stored-but-unvalidated child to make room.
        let stored = self.pending_blocks();
        if stored >= MAX_PENDING_BLOCKS {
            let needed = self.has_children(&id);
            if !needed || stored >= MAX_PENDING_BLOCKS + MAX_DEPENDENCY_HEADROOM {
                return Err(IngressError::Capacity {
                    id: format!("{id:?}"),
                    stored,
                });
            }
        }

        // Update blocks state, keep unseen parents only.
        let parents_not_stored: BTreeSet<MId> = parents
            .iter()
            .filter(|(_, not_stored)| *not_stored)
            .map(|(parent, _)| parent.clone())
            .collect();
        let mut unseen_parents = parents_not_stored;
        unseen_parents.retain(|parent| !self.entries.contains_key(parent) && parent != &id);
        // A parent the block must wait for: every unseen parent (not stored, so not validated) and every
        // stored parent that is not yet in the DAG. `parent != id` as above, so a malformed self-reference
        // cannot make a block wait on itself.
        let mut deps = awaiting;
        deps.retain(|parent| parent != &id);
        deps.extend(unseen_parents.iter().cloned());

        let mut next = self.clone();
        // Update block status to received and set unseen parents to Requested.
        for parent in &unseen_parents {
            next.entries.insert(parent.clone(), Tracked::Requested);
        }
        let parents_set: BTreeSet<MId> = parents.iter().map(|(parent, _)| parent.clone()).collect();
        let entry = if deps.is_empty() {
            Tracked::Ready {
                parents: parents_set,
            }
        } else {
            let missing =
                MissingParents::try_new(deps).ok_or_else(|| IngressError::EmptyMissing {
                    id: format!("{id:?}"),
                })?;
            Tracked::Waiting {
                parents: parents_set,
                missing,
            }
        };
        next.entries.insert(id, entry);
        Ok((next, unseen_parents))
    }

    /// Finish block validation, updating state and returning the next blocks with validated
    /// dependencies (port of `finished`). The Scala `assert` is a `Result` error here so an
    /// invariant violation is logged and the block skipped rather than panicking the task.
    pub fn finished(
        &self,
        id: MId,
        _parents: BTreeSet<MId>,
    ) -> Result<(Self, BTreeSet<MId>), IngressError> {
        let Some(entry) = self.entries.get(&id) else {
            return Err(IngressError::UnknownBlock {
                id: format!("{id:?}"),
            });
        };
        if !entry.is_stored() {
            return Err(IngressError::UnknownBlock {
                id: format!("{id:?}"),
            });
        }

        let childs = self.children_of(&id);
        let mut next = self.clone();
        let mut deps_validated = BTreeSet::new();
        for child in &childs {
            let Some(child_entry) = next.entries.get(child).cloned() else {
                continue;
            };
            match child_entry {
                Tracked::Waiting { parents, missing } => {
                    let mut missing = missing;
                    if missing.remove(&id) {
                        next.entries
                            .insert(child.clone(), Tracked::PendingValidation { parents });
                        deps_validated.insert(child.clone());
                    } else {
                        next.entries
                            .insert(child.clone(), Tracked::Waiting { parents, missing });
                    }
                }
                Tracked::Ready { parents } => {
                    next.entries
                        .insert(child.clone(), Tracked::PendingValidation { parents });
                    deps_validated.insert(child.clone());
                }
                Tracked::PendingValidation { .. } | Tracked::Requested | Tracked::Storing => {}
            }
        }
        next.entries.remove(&id);
        Ok((next, deps_validated))
    }

    /// Release a block if the receiver still holds it; a no-op when it was never end-stored.
    ///
    /// A validation-failed block is inserted into the DAG but is not an `Ok(())`; it must still
    /// release children that were already waiting on its parent relation. A faulted-before-
    /// `end_stored` block is not stored, so the release is an idempotent no-op rather than
    /// an error that hides the original fault.
    pub fn finished_if_present(
        &self,
        id: MId,
        parents: BTreeSet<MId>,
    ) -> Result<(Self, BTreeSet<MId>), IngressError> {
        if !self.entries.get(&id).is_some_and(Tracked::is_stored) {
            return Ok((self.clone(), BTreeSet::new()));
        }
        self.finished(id, parents)
    }
}

impl<MId: Ord + Clone + std::fmt::Debug> Default for BlockReceiverState<MId> {
    fn default() -> Self {
        Self::new()
    }
}

/// Check whether a block is stored but not yet validated into the DAG (port of
/// `BlockReceiver.notValidated`).
///
/// **A store that cannot be read is an error, not "not validated".** The oracle reads presence inside
/// `F` (`BlockStore[F].contains`, `NodeRunning.scala:127,231`); the port's `unwrap_or_default()`
/// answered `false`, and `false` is *also* what an already-validated block answers — two meanings its
/// callers cannot tell apart, read silently as "fetch this block again" (AUDIT C67). The read is the
/// same checked one the receiver's other presence sites use, so it is shared rather than re-derived.
pub async fn not_validated(
    block_store: &BlockStore,
    dag: &dyn BlockDagStorage,
    hash: &BlockHash,
) -> Result<bool, String> {
    if !crate::engine::node_running::block_is_known(block_store, hash).await? {
        return Ok(false);
    }
    let repr = dag.get_representation().await;
    Ok(!repr.contains(hash))
}

// -------------------------------------------------------------------------------------------------
// Stream wiring (port of `BlockReceiver.apply`)
// -------------------------------------------------------------------------------------------------

/// Each justification paired with whether it still needs requesting — the `parents` list
/// `BlockReceiverState::end_stored` takes.
///
/// Extracted so the read's failure behaviour is testable without a stream fixture (the
/// `load_node`/`load_node_from_store` split, applied to a block-store read).
///
/// **A read that fails is an error, not "not stored".** The oracle reads presence inside `F`
/// (`BlockStore[F].contains`, `NodeRunning.scala:127,231`), so a store error is an error there and the
/// caller logs it; the port's `unwrap_or_default()` answered `true` — "not stored" — which only causes
/// a redundant request, **but silently**: the operator never learns the block store is failing (AUDIT
/// C67's owed log line). A store that answers fewer presence bits than keys is refused too, rather
/// than read as "not stored".
pub(crate) async fn parents_not_stored(
    block_store: &BlockStore,
    justifications: &[BlockHash],
) -> Result<Vec<(BlockHash, bool)>, String> {
    let mut parents = Vec::with_capacity(justifications.len());
    for hash in justifications {
        let contains = block_store.contains(&[*hash]).await?;
        let stored = contains.first().copied().ok_or_else(|| {
            format!(
                "the block store answered no presence bit for {}",
                hash.to_hex()
            )
        })?;
        parents.push((*hash, !stored));
    }
    Ok(parents)
}

/// Check that a block is cryptographically safe and part of the same shard (port of
/// `checkIfOfInterest`).
async fn check_if_of_interest<'a>(
    block: &'a BlockMessage,
    conf_shard_name: &str,
    log: &dyn Log,
    source: LogSource,
) -> Option<VerifiedBlock<'a>> {
    if conf_shard_name != block.shard_id {
        log.info(
            source,
            &format!(
                "Ignored block with invalid shard, expected: {conf_shard_name}, received: {}",
                block.shard_id
            ),
        );
    }
    VerifiedBlock::check(block, conf_shard_name)
}

/// Check that a block is older than the current DAG's lowest height (port of `checkIfKnown`).
async fn check_if_known(block: &BlockMessage, dag: &dyn BlockDagStorage) -> bool {
    let repr = dag.get_representation().await;
    repr.height_map
        .first_key_value()
        .map(|(h, _)| i64::from(*h))
        .unwrap_or(-1)
        > i64::from(block.block_number)
}

/// Request the missing dependencies of a block (port of `requestMissingDependencies`).
async fn request_missing_dependencies(
    deps: &BTreeSet<BlockHash>,
    block_retriever: &BlockRetriever,
) {
    for hash in deps {
        block_retriever.request_missing_dependency(hash).await;
    }
}

/// Re-send stored blocks back to the incoming queue for validation (port of `sendToValidate`).
///
/// **A store read that fails is not "there is nothing to re-send".** The port's earlier form read with
/// `.ok()` and dropped the error on the floor: the hash left the batch, nothing was logged, and no
/// other path would offer it again — one of only two genuinely silent paths the failure-mode HAZOP
/// found (C249). It is the **third site of AUDIT C67's class**, after `parents_not_stored` and
/// `not_validated`, both of which answer `Err` and are logged by the caller; this one was the site
/// that was missed, and it is fixed the same way rather than a third way.
///
/// **What stays owed is the recovery, and it is named rather than faked.** A parent that is never
/// re-sent is a parent whose `finished` never re-runs, so the block waiting on it stays pending — a
/// wedge, which belongs with the node-wedge work (C249's F-U5-01) rather than here. The obvious
/// re-request does not recover it: re-admitting the hash makes a peer send a block the store already
/// holds, and the receiver's `begin_stored` sees a block it has already processed and drops it. A
/// recovery that does not recover is worse than the missing one, so the honest change is the loud half.
async fn send_to_validate(
    hashes: &BTreeSet<BlockHash>,
    block_store: &BlockStore,
    put_to_incoming_queue: &(dyn Fn(BlockMessage) + Send + Sync),
) -> Result<(), String> {
    for hash in hashes {
        let mut stored = block_store
            .get(&[*hash])
            .await
            .map_err(|e| format!("could not read stored block {}: {e}", hash.to_hex()))?;
        if let Some(block) = stored.pop().flatten() {
            put_to_incoming_queue(block);
        }
    }
    Ok(())
}

/// Process incoming blocks (port of `incomingBlocks`): filter, store, resolve dependencies, and
/// forward dependency-free blocks to the output queue.
async fn incoming_blocks(
    mut incoming_blocks_rx: mpsc::Receiver<BlockMessage>,
    state: Arc<tokio::sync::Mutex<BlockReceiverState<BlockHash>>>,
    conf_shard_name: Arc<str>,
    block_store: BlockStore,
    disposition: BlockDispositionStore,
    body_writer: BodyDispositionWriter,
    dag: Arc<dyn BlockDagStorage>,
    block_retriever: Arc<BlockRetriever>,
    put_to_incoming_queue: Arc<dyn Fn(BlockMessage) + Send + Sync>,
    out_tx: mpsc::UnboundedSender<BlockHash>,
    log: Arc<dyn Log>,
) {
    let source = LogSource::new("casper.blocks.BlockReceiver");
    while let Some(block) = incoming_blocks_rx.recv().await {
        // Filter out blocks that are not of interest; the verified wrapper is the only way the
        // ingress path proceeds past this point.
        let Some(verified) =
            check_if_of_interest(&block, &conf_shard_name, log.as_ref(), source).await
        else {
            log.info(
                source,
                &format!("Block {} is malformed. Dropped", block.block_hash.to_hex()),
            );
            continue;
        };
        let block = verified.message();

        // Renew one overdue request even when its direct children are already
        // stored and will not traverse dependency admission again.
        block_retriever
            .retry_oldest_pending_request(&block.block_hash)
            .await;

        // Ignore blocks older than the DAG before reserving their hash.
        // The old order left rejected hashes stuck in BeginStoreBlock.
        if check_if_known(block, dag.as_ref()).await {
            log.info(
                source,
                &format!(
                    "Block {} is not of interest. Dropped",
                    block.block_hash.to_hex()
                ),
            );
            continue;
        }

        let should_check = {
            let mut guard = state.lock().await;
            let (new_state, should_check) = guard.begin_stored(block.block_hash);
            *guard = new_state;
            should_check
        };
        if !should_check {
            continue;
        }

        // Store the block and resolve its parent dependencies.
        let block_stored = match block_store.contains(&[block.block_hash]).await {
            Ok(present) => present.first().copied().unwrap_or(false),
            Err(e) => {
                // **A read that fails is not "not stored" *silently*.** This erasure is the same shape
                // `send_to_validate` had (C249's class, AUDIT C67's family): "not stored" is a decision
                // about the block, and a store that cannot answer has not made one. The put below would
                // fail too, but only after this line had pretended the store replied.
                log.error(
                    source,
                    &format!(
                        "Failed to read whether block {} is stored, skipping: {e}",
                        block.block_hash.to_hex()
                    ),
                );
                let mut guard = state.lock().await;
                *guard = guard.abort_stored(&block.block_hash);
                continue;
            }
        };
        // **The body and the obligation are one write** (C350, U19, F-U19-01/05/07). The row used to
        // be a second transaction in another LMDB environment, so a crash between them left a body
        // nothing owed. One transaction cannot span environments, so the ledger shares the body's and
        // `store_body_and_mark_pending` commits both together: either both are durable or neither is.
        if !block_stored {
            if let Err(e) = body_writer
                .store_body_and_mark_pending(block, PendingStage::Stored)
                .await
            {
                // **A full disk is not a skipped block** (C301's D3). The transaction aborted, so
                // the body is not stored; every later block would fail the same way, and the
                // ordinary "skip and let the peer offer it again" would leave a node that logs and
                // falls behind. Stop, and leave the condition readable without the log.
                if is_storage_exhausted(&e) {
                    log.error(
                        source,
                        &format!(
                            "the block store is full while storing block {}: {e} — the receiver is \
                             stopping rather than skipping; free space and restart",
                            block.block_hash.to_hex()
                        ),
                    );
                    STORAGE_EXHAUSTED.store(true, Ordering::SeqCst);
                    break;
                }
                // The transaction aborted, so the body is *not* stored: the block is not ours to
                // settle and the peer or retriever offers it again.
                log.error(
                    source,
                    &format!(
                        "Failed to store block {} (or to record its disposition), skipping: {e}",
                        block.block_hash.to_hex()
                    ),
                );
                let mut guard = state.lock().await;
                *guard = guard.abort_stored(&block.block_hash);
                continue;
            }
        } else if let Err(e) = disposition
            .mark_pending(block.block_hash, block.block_number, PendingStage::Stored)
            .await
        {
            // **The same full-disk distinction on the disposition write** (C301's D3): the store
            // cannot take the record either, and continuing would only repeat this line per block.
            if is_storage_exhausted(&e) {
                log.error(
                    source,
                    &format!(
                        "the block store is full while recording the disposition of block {}: {e} \
                         — the receiver is stopping rather than skipping; free space and restart",
                        block.block_hash.to_hex()
                    ),
                );
                STORAGE_EXHAUSTED.store(true, Ordering::SeqCst);
                break;
            }
            // A re-delivery of a body already in the store: there is no body write to pair this with
            // (and re-marking an existing row is idempotent), so a failure here is the fault surface.
            block_processor::note_pipeline_fault(block, "disposition write", &e);
            log.error(
                source,
                &format!(
                    "Could not record the disposition of stored block {}: {e}",
                    block.block_hash.to_hex()
                ),
            );
        }

        // The loop's own failure idiom (as for `end_stored` below): log with the block, skip it, and
        // let the peer or the retriever offer it again.
        let parents = match parents_not_stored(&block_store, &block.justifications).await {
            Ok(parents) => parents,
            Err(e) => {
                log.error(
                    source,
                    &format!(
                        "Failed to read whether block {}'s parents are stored, skipping: {e}",
                        block.block_hash.to_hex()
                    ),
                );
                let mut guard = state.lock().await;
                *guard = guard.abort_stored(&block.block_hash);
                continue;
            }
        };

        // **The parents not yet in the DAG are read under the state lock (#223)**, and they are the block's
        // dependencies: a parent's `finished` takes the same lock after its DAG insert, so a parent read as
        // absent here is one whose `finished` has not run yet and will release this block when it does.
        let missing_dependencies: BTreeSet<BlockHash> = parents
            .iter()
            .filter(|(_, not_stored)| *not_stored)
            .map(|(hash, _)| *hash)
            .collect();
        let (mut pending_requests, has_all_deps) = {
            let mut guard = state.lock().await;
            let repr = dag.get_representation().await;
            let awaiting: BTreeSet<BlockHash> = block
                .justifications
                .iter()
                .filter(|h| !repr.contains(h))
                .copied()
                .collect();
            let has_all_deps = awaiting.is_empty();
            match guard.end_stored_awaiting(block.block_hash, parents, awaiting) {
                Ok((new_state, unseen)) => {
                    *guard = new_state;
                    (unseen, has_all_deps)
                }
                Err(e) => {
                    *guard = guard.abort_stored(&block.block_hash);
                    log.error(source, &e.to_string());
                    continue;
                }
            }
        };

        // An earlier request may have lost its reply during a partition. A new
        // child still needs that parent even when receiver state already marks
        // it Requested. The retriever reserves and rate-limits renewed demand.
        pending_requests.extend(missing_dependencies);

        block_retriever.ack_received(&block.block_hash).await;

        let mut parents_to_validate = BTreeSet::new();
        for hash in &block.justifications {
            let validated = match not_validated(&block_store, dag.as_ref(), hash).await {
                Ok(validated) => validated,
                Err(e) => {
                    log.error(
                        source,
                        &format!(
                            "Failed to read whether block {} is validated, skipping: {e}",
                            hash.to_hex()
                        ),
                    );
                    continue;
                }
            };
            if validated {
                parents_to_validate.insert(*hash);
            }
        }

        if has_all_deps {
            chan::unbounded_send(&out_tx, block.block_hash);
        } else {
            if !pending_requests.is_empty() {
                request_missing_dependencies(&pending_requests, block_retriever.as_ref()).await;
            }
            if !parents_to_validate.is_empty() {
                if let Err(e) = send_to_validate(
                    &parents_to_validate,
                    &block_store,
                    put_to_incoming_queue.as_ref(),
                )
                .await
                {
                    log.error(
                        source,
                        &format!(
                            "Failed to re-send block {}'s stored parents for re-validation: {e}",
                            block.block_hash.to_hex()
                        ),
                    );
                }
            }
        }
    }
}

/// A sampled queue depth and whether its consumer is alive. Depth excludes the
/// item currently being processed and does not measure the payload's heap bytes.
pub type QueueObserver = Arc<dyn Fn(usize, bool) + Send + Sync>;

struct QueueObservation(QueueObserver);

impl Drop for QueueObservation {
    fn drop(&mut self) {
        // The receiver is being dropped: any remaining queued items are discarded.
        (self.0)(0, false);
    }
}

/// The two things [`consume_observed_queue`] asks of a queue: how deep it is, and the next item.
///
/// **Why this exists rather than a concrete receiver type.** `tokio::mpsc::Receiver` and
/// `UnboundedReceiver` share no public trait — `recv` and `len` are inherent on each — and the ingress path
/// uses both: C175 bounded the validated-blocks queue and the tap beside it, while the queue observers'
/// own unit tests drive unbounded ones. Without this, the observation loop would be written twice and the
/// two copies would drift, which is the failure mode the observer exists to prevent one level up.
///
/// The trait is public because a public generic function cannot name a private bound.
pub trait ObservedQueue<T> {
    /// How many items are waiting: a *sample*, not a guarantee.
    fn depth(&self) -> usize;
    /// The next item, or `None` once every sender is gone.
    fn recv(&mut self) -> impl std::future::Future<Output = Option<T>> + Send;
}

impl<T: Send> ObservedQueue<T> for mpsc::Receiver<T> {
    fn depth(&self) -> usize {
        self.len()
    }
    async fn recv(&mut self) -> Option<T> {
        mpsc::Receiver::recv(self).await
    }
}

impl<T: Send> ObservedQueue<T> for mpsc::UnboundedReceiver<T> {
    fn depth(&self) -> usize {
        self.len()
    }
    async fn recv(&mut self) -> Option<T> {
        mpsc::UnboundedReceiver::recv(self).await
    }
}

/// Consume the original queue without introducing a forwarding queue or copying
/// items. Sample every 100 ms, including while asynchronous processing waits.
/// Synchronous work that blocks this executor can delay sampling; the maximum
/// reported by the observer must therefore be described as a sampled maximum.
pub async fn consume_observed_queue<R, T, F, Fut>(
    mut rx: R,
    observer: Option<QueueObserver>,
    mut consume: F,
) where
    R: ObservedQueue<T> + Send,
    T: Send,
    F: FnMut(T) -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let Some(observer) = observer else {
        while let Some(item) = rx.recv().await {
            consume(item).await;
        }
        return;
    };
    let _observation = QueueObservation(observer.clone());
    let mut interval = tokio::time::interval(std::time::Duration::from_millis(100));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        observer(rx.depth(), true);
        let item = tokio::select! {
            item = rx.recv() => item,
            _ = interval.tick() => continue,
        };
        let Some(item) = item else {
            break;
        };
        let work = consume(item);
        tokio::pin!(work);
        loop {
            tokio::select! {
                _ = &mut work => break,
                _ = interval.tick() => observer(rx.depth(), true),
            }
        }
    }
}

/// Process validated blocks (port of `validatedBlocks`): update state and forward the next
/// dependency-free blocks to the output queue.
async fn validated_blocks(
    finished_processing_rx: mpsc::Receiver<BlockMessage>,
    state: Arc<tokio::sync::Mutex<BlockReceiverState<BlockHash>>>,
    out_tx: mpsc::UnboundedSender<BlockHash>,
    log: Arc<dyn Log>,
    observer: Option<QueueObserver>,
) {
    let source = LogSource::new("casper.blocks.BlockReceiver");
    consume_observed_queue(finished_processing_rx, observer, move |block| {
        let state = state.clone();
        let out_tx = out_tx.clone();
        let log = log.clone();
        async move {
            let parents: BTreeSet<BlockHash> = block.justifications.iter().copied().collect();
            let next = {
                let mut guard = state.lock().await;
                match guard.finished_if_present(block.block_hash, parents) {
                    Ok((new_state, next)) => {
                        *guard = new_state;
                        next
                    }
                    Err(e) => {
                        log.error(source, &e.to_string());
                        return;
                    }
                }
            };
            for hash in next {
                chan::unbounded_send(&out_tx, hash);
            }
        }
    })
    .await;
}

/// Wire the incoming and validated block streams to a shared validation queue (port of
/// `BlockReceiver.apply`). Returns the queue of block hashes ready for validation.
pub fn apply(
    state: Arc<tokio::sync::Mutex<BlockReceiverState<BlockHash>>>,
    incoming_blocks_rx: mpsc::Receiver<BlockMessage>,
    finished_processing_rx: mpsc::Receiver<BlockMessage>,
    released_processing_rx: mpsc::Receiver<BlockMessage>,
    conf_shard_name: String,
    block_store: BlockStore,
    disposition: BlockDispositionStore,
    body_writer: BodyDispositionWriter,
    dag: Arc<dyn BlockDagStorage>,
    block_retriever: Arc<BlockRetriever>,
    put_to_incoming_queue: Arc<dyn Fn(BlockMessage) + Send + Sync>,
    log: Arc<dyn Log>,
) -> mpsc::UnboundedReceiver<BlockHash> {
    apply_with_queue_observer(
        state,
        incoming_blocks_rx,
        finished_processing_rx,
        released_processing_rx,
        conf_shard_name,
        block_store,
        disposition,
        body_writer,
        dag,
        block_retriever,
        put_to_incoming_queue,
        log,
        None,
    )
}

/// The existing receiver wiring, with optional validated-queue depth observation.
pub fn apply_with_queue_observer(
    state: Arc<tokio::sync::Mutex<BlockReceiverState<BlockHash>>>,
    incoming_blocks_rx: mpsc::Receiver<BlockMessage>,
    finished_processing_rx: mpsc::Receiver<BlockMessage>,
    released_processing_rx: mpsc::Receiver<BlockMessage>,
    conf_shard_name: String,
    block_store: BlockStore,
    disposition: BlockDispositionStore,
    body_writer: BodyDispositionWriter,
    dag: Arc<dyn BlockDagStorage>,
    block_retriever: Arc<BlockRetriever>,
    put_to_incoming_queue: Arc<dyn Fn(BlockMessage) + Send + Sync>,
    log: Arc<dyn Log>,
    observer: Option<QueueObserver>,
) -> mpsc::UnboundedReceiver<BlockHash> {
    let (out_tx, out_rx) = mpsc::unbounded_channel::<BlockHash>();

    tokio::spawn(incoming_blocks(
        incoming_blocks_rx,
        state.clone(),
        Arc::from(conf_shard_name),
        block_store,
        disposition,
        body_writer,
        dag.clone(),
        block_retriever,
        put_to_incoming_queue,
        out_tx.clone(),
        log.clone(),
    ));
    // Accepted blocks release through the validated stream (and its taps). A refused insert is
    // not a validation success, but it is still a DAG entry and must release children that were
    // already waiting on its parent relation; give that stream its own consumer so it cannot
    // trigger autopropose/attestation taps.
    tokio::spawn(validated_blocks(
        finished_processing_rx,
        state.clone(),
        out_tx.clone(),
        log.clone(),
        observer,
    ));
    tokio::spawn(validated_blocks(
        released_processing_rx,
        state,
        out_tx,
        log,
        None,
    ));

    out_rx
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **F-U19-11's aggregate backlog** — the two mpsc stage samples are recorded and read
    /// together. Global statics; this test owns both values and restores them.
    #[test]
    fn the_queue_sample_reports_every_stage() {
        observe_validated_queue(3);
        observe_incoming_queue(5);
        assert_eq!(queue_sample(), (3, 5));
        observe_validated_queue(0);
        observe_incoming_queue(0);
        assert_eq!(queue_sample(), (0, 0));
    }

    /// **Law 100c** — the receiver's shard gate. The same signed block is of interest to its own
    /// shard and not to a sibling shard. The positive control is the point: without it, a false
    /// answer could be an invalid fixture (a bad hash or signature) rather than the shard check.
    #[tokio::test]
    async fn a_block_from_another_shard_is_not_of_interest_at_the_receiver() {
        use rchain_models::block::state_hash::StateHash;
        use rchain_models::casper::protocol::casper_message::RholangState;
        use rchain_models::validator::Validator;
        use rchain_shared::log::NopLog;
        use rchain_shared::refined::{BlockHeight, SeqNum};

        let identity = crate::validator_identity::ValidatorIdentity::from_hex(
            "67e56582298859ddae725f972992a07c6c4fb9f62a8fff58ce3ca926a1063530",
        )
        .expect("identity");
        let block = crate::proto_util::unsigned_block_proto(
            1,
            "root".to_string(),
            BlockHeight::try_from(0).expect("height"),
            Validator::from_slice(identity.public_key.bytes()),
            SeqNum::try_from(0).expect("seq"),
            StateHash::new([0u8; 32]),
            StateHash::new([0u8; 32]),
            vec![],
            BTreeMap::new(),
            BTreeSet::new(),
            RholangState::default(),
            0,
        );
        let signed = identity.sign_block(&block).expect("sign");

        assert!(
            check_if_of_interest(&signed, "root", &NopLog, LogSource::new("test"))
                .await
                .is_some(),
            "the fixture is a valid block for its own shard"
        );
        assert!(
            check_if_of_interest(&signed, "/root/child", &NopLog, LogSource::new("test"))
                .await
                .is_none(),
            "a block whose shard differs from the node's is not of interest"
        );
    }

    #[test]
    fn pending_blocks_counts_the_blocks_st_queue_the_cap_is_on() {
        let state = BlockReceiverState::<String>::new();
        assert_eq!(state.pending_blocks(), 0);
        let (state, proceed) = state.begin_stored("b".to_string());
        assert!(proceed);
        let (state, released) = state
            .end_stored_awaiting("b".to_string(), Vec::new(), BTreeSet::new())
            .expect("admitted");
        assert!(released.is_empty());
        assert_eq!(state.pending_blocks(), 1);
        let (state, _ready) = state
            .finished("b".to_string(), BTreeSet::new())
            .expect("finished");
        assert_eq!(state.pending_blocks(), 0);
    }

    #[test]
    fn the_gauge_records_the_sample_and_keeps_a_peak() {
        observe_pending(3);
        let (pending, peak) = pending_sample();
        assert_eq!(pending, 3);
        assert!(peak >= 3);
        observe_pending(1);
        let (pending, after) = pending_sample();
        assert_eq!(pending, 1);
        assert_eq!(after, peak, "the peak does not fall");
    }

    #[tokio::test]
    async fn queue_observer_sees_backlog_while_processing_waits_and_keeps_order() {
        use std::sync::Mutex;
        use std::time::Duration;
        let (tx, rx) = mpsc::unbounded_channel::<usize>();
        let samples = Arc::new(Mutex::new(Vec::new()));
        let backlog_seen = Arc::new(tokio::sync::Notify::new());
        let started = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Semaphore::new(0));
        let received = Arc::new(Mutex::new(Vec::new()));
        let observer: QueueObserver = Arc::new({
            let samples = samples.clone();
            let backlog_seen = backlog_seen.clone();
            move |depth, active| {
                samples.lock().unwrap().push((depth, active));
                if depth == 5 && active {
                    backlog_seen.notify_one();
                }
            }
        });
        let task = tokio::spawn(consume_observed_queue(rx, Some(observer), {
            let started = started.clone();
            let release = release.clone();
            let received = received.clone();
            move |item| {
                let started = started.clone();
                let release = release.clone();
                let received = received.clone();
                async move {
                    if item == 0 {
                        started.notify_one();
                        let permit = release.acquire().await.unwrap();
                        permit.forget();
                    }
                    received.lock().unwrap().push(item);
                }
            }
        }));
        tx.send(0).unwrap();
        tokio::time::timeout(Duration::from_secs(2), started.notified())
            .await
            .unwrap();
        for item in 1..=5 {
            tx.send(item).unwrap();
        }
        // The consumer is still blocked; this must be a timer sample, not a dequeue sample.
        tokio::time::timeout(Duration::from_secs(2), backlog_seen.notified())
            .await
            .unwrap();
        assert!(received.lock().unwrap().is_empty());
        release.add_permits(1);
        drop(tx);
        tokio::time::timeout(Duration::from_secs(2), task)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(*received.lock().unwrap(), vec![0, 1, 2, 3, 4, 5]);
        assert_eq!(samples.lock().unwrap().last(), Some(&(0, false)));
    }

    #[tokio::test]
    async fn queue_observer_marks_cancelled_consumer_inactive() {
        use std::sync::Mutex;
        use std::time::Duration;
        let (tx, rx) = mpsc::unbounded_channel::<usize>();
        let latest = Arc::new(Mutex::new((0, false)));
        let started = Arc::new(tokio::sync::Notify::new());
        let observer: QueueObserver = Arc::new({
            let latest = latest.clone();
            move |depth, active| {
                *latest.lock().unwrap() = (depth, active);
            }
        });
        let task = tokio::spawn(consume_observed_queue(rx, Some(observer), {
            let started = started.clone();
            move |_| {
                let started = started.clone();
                async move {
                    started.notify_one();
                    std::future::pending::<()>().await;
                }
            }
        }));
        tx.send(1).unwrap();
        tokio::time::timeout(Duration::from_secs(2), started.notified())
            .await
            .unwrap();
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        assert_eq!(*latest.lock().unwrap(), (0, false));
        assert!(tx.send(2).is_err());
    }

    #[tokio::test]
    async fn queue_observer_disabled_preserves_delivery() {
        let (tx, rx) = mpsc::unbounded_channel();
        tx.send(1).unwrap();
        tx.send(2).unwrap();
        drop(tx);
        let received = Arc::new(std::sync::Mutex::new(Vec::new()));
        consume_observed_queue(rx, None, {
            let received = received.clone();
            move |item| {
                let received = received.clone();
                async move {
                    received.lock().unwrap().push(item);
                }
            }
        })
        .await;
        assert_eq!(*received.lock().unwrap(), vec![1, 2]);
    }

    /// **The bounded half of `ObservedQueue`, which no other test in this file reaches.** Every other test
    /// here drives `consume_observed_queue` with an unbounded channel, so without this the `mpsc::Receiver`
    /// arm added for C175 would run only in production — the shape of green test that measures the path the
    /// node does not take.
    ///
    /// The assertion is the *producer's* wait, because that is the whole content of the bound: a queue that
    /// never makes its sender wait would be bounded in name only. The consumer is held inside its closure
    /// while the queue is filled, and the send past the bound must not complete.
    #[tokio::test]
    async fn a_bounded_queue_makes_its_producer_wait() {
        use std::sync::Mutex;
        use std::time::Duration;

        let (tx, rx) = mpsc::channel::<usize>(2);
        let received = Arc::new(Mutex::new(Vec::new()));
        let started = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Semaphore::new(0));
        let task = tokio::spawn(consume_observed_queue(rx, None, {
            let received = received.clone();
            let started = started.clone();
            let release = release.clone();
            move |item| {
                let received = received.clone();
                let started = started.clone();
                let release = release.clone();
                async move {
                    if item == 0 {
                        started.notify_one();
                        let permit = release.acquire().await.unwrap();
                        permit.forget();
                    }
                    received.lock().unwrap().push(item);
                }
            }
        }));

        tx.send(0).await.unwrap(); // taken by the consumer, which then blocks inside the closure
        started.notified().await;
        tx.send(1).await.unwrap(); // one slot left
        tx.send(2).await.unwrap(); // and now the queue is full
        assert!(
            tokio::time::timeout(Duration::from_millis(200), tx.send(3))
                .await
                .is_err(),
            "a full queue must make its producer wait; this one did not"
        );

        release.add_permits(1);
        drop(tx);
        tokio::time::timeout(Duration::from_secs(2), task)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(*received.lock().unwrap(), vec![0, 1, 2]);
    }

    /// A block store whose every read fails, so a read error is observable as one.
    struct FailingBlockStore;

    #[async_trait::async_trait]
    impl rchain_shared::typed_store::KeyValueTypedStore<BlockHash, BlockMessage> for FailingBlockStore {
        async fn get(&self, _keys: &[BlockHash]) -> Result<Vec<Option<BlockMessage>>, String> {
            Err("the block store is down".to_string())
        }
        async fn put(&self, _pairs: &[(BlockHash, BlockMessage)]) -> Result<(), String> {
            Err("the block store is down".to_string())
        }
        async fn delete(&self, _keys: &[BlockHash]) -> Result<usize, String> {
            Err("the block store is down".to_string())
        }
        async fn contains(&self, _keys: &[BlockHash]) -> Result<Vec<bool>, String> {
            Err("the block store is down".to_string())
        }
        async fn to_map(
            &self,
        ) -> Result<std::collections::BTreeMap<BlockHash, BlockMessage>, String> {
            Err("the block store is down".to_string())
        }
    }

    /// A `BlockDagStorage` that is never reached: `not_validated` returns on the failing block-store
    /// read before it looks at the DAG, so this stub only has to exist.
    struct UnusedDag;

    #[async_trait::async_trait]
    impl BlockDagStorage for UnusedDag {
        async fn get_representation(
            &self,
        ) -> Arc<rchain_block_storage::dag::representation::DagRepresentation> {
            todo!("not_validated returns before this on a failing block store")
        }
        async fn insert(
            &self,
            _block_metadata: rchain_models::block_metadata::BlockMetadata,
            _block: BlockMessage,
        ) -> Result<(), String> {
            todo!("unreachable")
        }
        async fn lookup(
            &self,
            _block_hash: &BlockHash,
        ) -> Result<Option<rchain_models::block_metadata::BlockMetadata>, String> {
            todo!("unreachable")
        }
        async fn lookup_by_deploy_id(
            &self,
            _deploy_id: &rchain_block_storage::dag::dag_storage::DeployId,
        ) -> Result<Option<BlockHash>, String> {
            todo!("unreachable")
        }
        async fn add_deploy(
            &self,
            _deploy: rchain_models::casper::protocol::casper_message::SignedDeployData,
        ) -> Result<(), String> {
            todo!("unreachable")
        }
        async fn pooled_deploys(
            &self,
        ) -> Result<
            std::collections::BTreeMap<
                rchain_block_storage::dag::dag_storage::DeployId,
                rchain_models::casper::protocol::casper_message::SignedDeployData,
            >,
            String,
        > {
            todo!("unreachable")
        }
        async fn contains_deploy_in_pool(
            &self,
            _deploy_id: &rchain_block_storage::dag::dag_storage::DeployId,
        ) -> Result<bool, String> {
            todo!("unreachable")
        }
    }

    /// **A store that cannot be read is not "not validated".**
    ///
    /// `false` is what an *already validated* block answers too, so a flattened store error is a
    /// meaning the caller cannot tell from a legitimate one — it re-fetches a block it has, silently
    /// (AUDIT C67). The oracle's `contains` is in `F`, so the Scala's failure reaches its caller.
    ///
    /// Falsifier, both forms. Pre-fix this site carried the *same* `unwrap_or_default()` expression
    /// `block_is_known` carried, and that one's witnessing form was run pre-fix
    /// (`a_store_that_cannot_be_read_is_not_an_unknown_block`, 2026-09-24); after the fix
    /// `not_validated` **delegates** to that checked read, so the two cannot drift. Here the refusal is
    /// asserted through this function's own signature.
    #[tokio::test]
    async fn a_store_that_cannot_be_read_is_not_an_unvalidated_block() {
        let block_store: BlockStore = Arc::new(FailingBlockStore);
        let dag = UnusedDag;
        let hash = BlockHash::new([0x11; 32]);

        let err = not_validated(&block_store, &dag, &hash)
            .await
            .expect_err("a block store that cannot be read must not answer \"not validated\"");
        assert!(
            err.contains("the block store is down"),
            "and the refusal must name the failure, got: {err}"
        );
    }

    /// **A store that cannot be read is not "the parent is not stored".**
    ///
    /// The oracle reads presence inside `F` (`BlockStore[F].contains`, `NodeRunning.scala:127,231`),
    /// so a store error is an error there; the port's `unwrap_or_default()` answered `true` — "not
    /// stored" — which only causes a redundant request (the *conservative* direction), but silently:
    /// the operator never learns that the block store is failing (AUDIT C67's owed log line).
    ///
    /// Falsifier, both forms. Pre-fix (witnessing): a failing store was answered with
    /// `vec![(hash, true)]` — "not stored" — silently, and that assertion **passed on exactly that**
    /// (run 2026-09-24 before the change). Post-fix: an `Err` naming the failure.
    #[tokio::test]
    async fn a_store_that_cannot_be_read_is_not_an_unstored_parent() {
        let block_store: BlockStore = Arc::new(FailingBlockStore);
        let hash = BlockHash::new([0x11; 32]);

        let err = parents_not_stored(&block_store, &[hash])
            .await
            .expect_err("a block store that cannot be read must not answer \"not stored\"");
        assert!(
            err.contains("the block store is down"),
            "and the refusal must name the failure, got: {err}"
        );
    }

    /// **A store that cannot be read is not "there is nothing to re-send"** — the third site of AUDIT
    /// C67's class, beside the two tests above.
    ///
    /// `send_to_validate` re-injects a stored, validated parent so the receiver's state machine can run
    /// `finished` for it and release the block waiting on it. It read the store with `.ok()`, so a
    /// store failure was answered with *silence*: the hash left the batch, nothing was logged, and
    /// nothing re-offered it (C249's F-U8-01).
    ///
    /// Falsifier, both forms. **Pre-fix, witnessed**: the pre-fix body was run verbatim against this
    /// store during this change and printed `forwarded=0` — no error, no log line, nothing re-offered —
    /// so the `expect_err` below fails on exactly the old behaviour. Post-fix: an `Err` naming the
    /// failure — and still nothing forwarded, because a failed read is not a re-send.
    #[tokio::test]
    async fn a_store_that_cannot_be_read_is_not_a_parent_with_nothing_to_re_send() {
        let block_store: BlockStore = Arc::new(FailingBlockStore);
        let hash = BlockHash::new([0x22; 32]);
        let hashes: BTreeSet<BlockHash> = std::iter::once(hash).collect();
        let forwarded = Arc::new(std::sync::Mutex::new(0usize));
        let sink = {
            let forwarded = forwarded.clone();
            move |_: BlockMessage| *forwarded.lock().unwrap() += 1
        };

        let err = send_to_validate(&hashes, &block_store, &sink)
            .await
            .expect_err("a store that cannot be read must not answer \"nothing to re-send\"");
        assert!(
            err.contains("the block store is down"),
            "and the refusal must name the failure, got: {err}"
        );
        assert_eq!(
            *forwarded.lock().unwrap(),
            0,
            "a failed read forwards nothing, so the error is the only signal there is"
        );
    }

    type MId = String;

    fn parents(items: &[(&str, bool)]) -> Vec<(MId, bool)> {
        items
            .iter()
            .map(|(id, stored)| (id.to_string(), *stored))
            .collect()
    }

    fn phase(state: &BlockReceiverState<MId>, id: &str) -> Option<&'static str> {
        state.entries.get(id).map(Tracked::phase_label)
    }

    fn missing<'a>(state: &'a BlockReceiverState<MId>, id: &str) -> Option<&'a BTreeSet<MId>> {
        match state.entries.get(id) {
            Some(Tracked::Waiting { missing, .. }) => Some(missing.as_set()),
            _ => None,
        }
    }

    fn children(state: &BlockReceiverState<MId>, parent: &str) -> BTreeSet<MId> {
        state.children_of(&parent.to_string())
    }

    fn insert_waiting(
        state: &mut BlockReceiverState<MId>,
        id: &str,
        parents: BTreeSet<MId>,
        missing: BTreeSet<MId>,
    ) {
        let missing = MissingParents::try_new(missing).expect("test waiting missing is non-empty");
        state
            .entries
            .insert(id.to_string(), Tracked::Waiting { parents, missing });
    }

    fn insert_pending(state: &mut BlockReceiverState<MId>, id: &str, parents: BTreeSet<MId>) {
        state
            .entries
            .insert(id.to_string(), Tracked::PendingValidation { parents });
    }

    #[test]
    fn begin_stored_true_if_unknown() {
        let (st, is_receiving) = BlockReceiverState::<MId>::new().begin_stored("A1".to_string());
        assert_eq!(phase(&st, "A1"), Some("storing"));
        assert!(is_receiving);
    }

    #[test]
    fn begin_stored_false_if_not_requested() {
        let (st, _) = BlockReceiverState::<MId>::new().begin_stored("A1".to_string());
        let (new_st, is_receiving) = st.begin_stored("A1".to_string());
        assert_eq!(phase(&new_st, "A1"), Some("storing"));
        assert!(!is_receiving);
    }

    #[test]
    fn begin_stored_true_if_requested() {
        let (st, _) = BlockReceiverState::<MId>::new().begin_stored("A2".to_string());
        let (new_st, _) = st
            .end_stored("A2".to_string(), parents(&[("A1", true)]))
            .unwrap();
        assert_eq!(phase(&new_st, "A1"), Some("requested"));
        let (_, is_receiving) = new_st.begin_stored("A1".to_string());
        assert!(is_receiving);
    }

    #[test]
    fn a_full_receiver_admits_the_dependency_that_can_drain_it() {
        let parent = "missing-parent".to_string();
        let mut state = BlockReceiverState::<MId>::new();
        for n in 0..MAX_PENDING_BLOCKS {
            let id = format!("orphan-{n:04}");
            insert_waiting(
                &mut state,
                &id,
                BTreeSet::from([parent.clone()]),
                BTreeSet::from([parent.clone()]),
            );
        }
        state.entries.insert(parent.clone(), Tracked::Requested);

        let (begun, accepted) = state.begin_stored(parent.clone());
        assert!(accepted);
        let (admitted, _) = begun.end_stored(parent.clone(), Vec::new()).unwrap();
        assert_eq!(admitted.pending_blocks(), MAX_PENDING_BLOCKS + 1);
        assert_eq!(phase(&admitted, &parent), Some("ready"));
        assert_eq!(children(&admitted, &parent).len(), MAX_PENDING_BLOCKS);

        let (released, ready) = admitted.finished(parent.clone(), BTreeSet::new()).unwrap();
        assert_eq!(ready.len(), MAX_PENDING_BLOCKS);
        assert_eq!(phase(&released, &parent), None);
    }

    /// **A re-offer claim is taken once** (Law 88c). A held `Ready` body moves to
    /// `PendingValidation`, which `begin_stored` refuses, so a concurrent delivery cannot dispatch
    /// it a second time; an unheld body is the sweep's (`NotHeld`), and an in-flight one is not.
    #[test]
    fn a_reoffer_claim_is_taken_once_and_never_steals_an_inflight_block() {
        let state = BlockReceiverState::<MId>::new();
        let (state, _) = state.begin_stored("held".to_string());
        let (mut state, _) = state.end_stored("held".to_string(), Vec::new()).unwrap();
        assert_eq!(
            state.claim_reoffer(&"held".to_string()),
            ReofferClaim::Claimed
        );
        assert_eq!(
            phase(&state, "held"),
            Some("pending-validation"),
            "the claim moves the receiver's own state"
        );
        assert_eq!(
            state.claim_reoffer(&"held".to_string()),
            ReofferClaim::Owned
        );
        assert_eq!(
            state.claim_reoffer(&"absent".to_string()),
            ReofferClaim::NotHeld,
            "an overflow-refused body has no in-memory claim"
        );
    }

    #[test]
    fn dependency_headroom_is_finite_and_unrelated_blocks_are_refused() {
        let mut state = BlockReceiverState::<MId>::new();
        for n in 0..MAX_PENDING_BLOCKS {
            let id = format!("orphan-{n:04}");
            insert_waiting(
                &mut state,
                &id,
                BTreeSet::from(["missing".to_string()]),
                BTreeSet::from(["missing".to_string()]),
            );
        }
        for n in 0..MAX_DEPENDENCY_HEADROOM {
            let id = format!("parent-{n:02}");
            // The old test inserted a child_relations entry by hand; the one-hot state derives
            // children from an admitted waiter's parent set, so make that waiter reference it.
            if let Some(Tracked::Waiting { parents, .. }) =
                state.entries.get_mut(&format!("orphan-{n:04}"))
            {
                parents.insert(id.clone());
            }
            let (begun, can_start) = state.begin_stored(id.clone());
            assert!(can_start);
            let (next, _) = begun.end_stored(id, Vec::new()).unwrap();
            state = next;
        }
        assert_eq!(
            state.pending_blocks(),
            MAX_PENDING_BLOCKS + MAX_DEPENDENCY_HEADROOM
        );
        // Make one more missing parent referenceable by an already-admitted waiter, which is what
        // the old child_relations map did manually.
        if let Some(Tracked::Waiting { parents, .. }) = state.entries.get_mut("orphan-0000") {
            parents.insert("one-more-parent".to_string());
        }
        let needed = "one-more-parent".to_string();
        let (begun, _) = state.begin_stored(needed.clone());
        assert!(begun.end_stored(needed, Vec::new()).is_err());
        let unrelated = "unrelated".to_string();
        let (begun, _) = state.begin_stored(unrelated.clone());
        assert!(begun.end_stored(unrelated, Vec::new()).is_err());
    }

    #[test]
    fn capacity_refusal_does_not_poison_the_hash_for_later_retry() {
        let mut state = BlockReceiverState::<MId>::new();
        for n in 0..MAX_PENDING_BLOCKS {
            let id = format!("ready-{n:04}");
            insert_pending(&mut state, &id, BTreeSet::new());
        }
        let hash = "new-head".to_string();
        let (begun, accepted) = state.begin_stored(hash.clone());
        assert!(accepted);
        assert!(begun.end_stored(hash.clone(), Vec::new()).is_err());
        let recovered = begun.abort_stored(&hash);
        assert_eq!(phase(&recovered, &hash), None);
        assert!(recovered.begin_stored(hash).1);
    }

    #[test]
    fn end_stored_errors_if_not_begin_store_block() {
        let (st, _) = BlockReceiverState::<MId>::new().begin_stored("A1".to_string());
        let (new_st, _) = st.end_stored("A1".to_string(), Vec::new()).unwrap();
        // A1 is now Ready, not Storing.
        assert!(new_st.end_stored("A1".to_string(), Vec::new()).is_err());
    }

    #[test]
    fn end_stored_updates_state_and_child_relations() {
        let (st, _) = BlockReceiverState::<MId>::new().begin_stored("A2".to_string());
        let (new_st, unseen_parents) = st
            .end_stored("A2".to_string(), parents(&[("A1", true)]))
            .unwrap();

        assert_eq!(phase(&st, "A2"), Some("storing"));
        assert_eq!(phase(&new_st, "A2"), Some("waiting"));
        assert_eq!(phase(&st, "A1"), None);
        assert_eq!(phase(&new_st, "A1"), Some("requested"));
        assert_eq!(unseen_parents, BTreeSet::from(["A1".to_string()]));
        assert_eq!(
            missing(&new_st, "A2"),
            Some(&BTreeSet::from(["A1".to_string()]))
        );
        assert_eq!(children(&new_st, "A1"), BTreeSet::from(["A2".to_string()]));
    }

    #[test]
    fn finished_errors_if_block_not_in_state() {
        assert!(BlockReceiverState::<MId>::new()
            .finished("A1".to_string(), BTreeSet::new())
            .is_err());
    }

    /// A refused-before-end block has no stored entry; releasing it must be a no-op, while a
    /// refused-but-inserted block still releases its waiting child.
    #[test]
    fn finished_if_present_releases_a_waiting_child_and_ignores_an_unknown_block() {
        let state = BlockReceiverState::<MId>::new();
        let (next, released) = state
            .finished_if_present("unknown".to_string(), BTreeSet::new())
            .unwrap();
        assert_eq!(next, state);
        assert!(released.is_empty());

        let (parent, _) = state.begin_stored("parent".to_string());
        let (parent, _) = parent.end_stored("parent".to_string(), Vec::new()).unwrap();
        let (child, _) = parent.begin_stored("child".to_string());
        let (child, _) = child
            .end_stored("child".to_string(), parents(&[("parent", true)]))
            .unwrap();
        let (after, released) = child
            .finished_if_present("parent".to_string(), BTreeSet::new())
            .unwrap();
        assert_eq!(released, BTreeSet::from(["child".to_string()]));
        assert_eq!(phase(&after, "child"), Some("pending-validation"));
    }

    #[test]
    fn finished_errors_if_block_not_received() {
        let (st, _) = BlockReceiverState::<MId>::new().begin_stored("A1".to_string());
        assert!(st.finished("A1".to_string(), BTreeSet::new()).is_err());
    }

    #[test]
    fn finished_returns_empty_state_if_all_processed() {
        let (st1, _) = BlockReceiverState::<MId>::new().begin_stored("A1".to_string());
        let (st2, _) = st1.end_stored("A1".to_string(), Vec::new()).unwrap();
        // A1 has no dependencies; finishing it removes it from the state.
        let (st3, _) = st2.finished("A1".to_string(), BTreeSet::new()).unwrap();
        assert!(st3.entries.is_empty());
        assert_eq!(st3.pending_blocks(), 0);
    }

    /// **The falsifier for #223.** A block whose two parents are stored but not yet validated — what a
    /// rejoining validator receives in a burst — must not be released when the *first* parent finishes: its
    /// validation would read the second from the DAG, find nothing, and drop it for good. On the
    /// not-stored dependency set it was released at once; on the not-validated set it waits for both.
    #[test]
    fn a_block_waits_for_every_parent_not_yet_validated() {
        let mut st = BlockReceiverState::<MId>::new();
        for p in ["P1", "P2"] {
            let (s, _) = st.begin_stored(p.to_string());
            let (s, _) = s
                .end_stored_awaiting(p.to_string(), Vec::new(), BTreeSet::new())
                .unwrap();
            st = s;
        }
        let (st, _) = st.begin_stored("C".to_string());
        let both = BTreeSet::from(["P1".to_string(), "P2".to_string()]);
        let (st, unseen) = st
            .end_stored_awaiting(
                "C".to_string(),
                parents(&[("P1", false), ("P2", false)]),
                both,
            )
            .unwrap();
        assert!(
            unseen.is_empty(),
            "both parents are stored, so nothing is requested"
        );

        let (st, next) = st.finished("P1".to_string(), BTreeSet::new()).unwrap();
        assert!(
            next.is_empty(),
            "C was released with P2 still unvalidated: {next:?}"
        );
        assert_eq!(phase(&st, "C"), Some("waiting"));
        let (_, next) = st.finished("P2".to_string(), BTreeSet::new()).unwrap();
        assert_eq!(next, BTreeSet::from(["C".to_string()]));
    }

    /// The control: on the old dependency set (only the parents missing from the store), the same sequence
    /// releases C when P1 finishes — the order #223's two `missing justification` refusals came from.
    #[test]
    fn on_the_not_stored_set_the_first_parent_releases_the_block() {
        let mut st = BlockReceiverState::<MId>::new();
        for p in ["P1", "P2"] {
            let (s, _) = st.begin_stored(p.to_string());
            let (s, _) = s.end_stored(p.to_string(), Vec::new()).unwrap();
            st = s;
        }
        let (st, _) = st.begin_stored("C".to_string());
        let (st, _) = st
            .end_stored("C".to_string(), parents(&[("P1", false), ("P2", false)]))
            .unwrap();
        let (_, next) = st.finished("P1".to_string(), BTreeSet::new()).unwrap();
        assert_eq!(next, BTreeSet::from(["C".to_string()]));
    }

    #[test]
    fn finished_removes_resolved_deps_and_returns_next() {
        let (st1, _) = BlockReceiverState::<MId>::new().begin_stored("A2".to_string());
        assert_eq!(phase(&st1, "A2"), Some("storing"));

        let (st2, a2_unseen) = st1
            .end_stored("A2".to_string(), parents(&[("A1", true)]))
            .unwrap();
        assert_eq!(
            missing(&st2, "A2"),
            Some(&BTreeSet::from(["A1".to_string()]))
        );
        assert_eq!(phase(&st2, "A2"), Some("waiting"));
        assert_eq!(phase(&st2, "A1"), Some("requested"));
        assert_eq!(children(&st2, "A1"), BTreeSet::from(["A2".to_string()]));
        assert_eq!(a2_unseen, BTreeSet::from(["A1".to_string()]));

        let (st3, _) = st2.begin_stored("A1".to_string());
        assert_eq!(phase(&st3, "A1"), Some("storing"));

        let (st4, a1_unseen) = st3.end_stored("A1".to_string(), Vec::new()).unwrap();
        assert_eq!(phase(&st4, "A1"), Some("ready"));
        assert!(a1_unseen.is_empty());

        // Finishing A1 removes it from the state; child A2 becomes PendingValidation.
        let (st5, deps_validated) = st4.finished("A1".to_string(), BTreeSet::new()).unwrap();
        assert_eq!(phase(&st5, "A1"), None);
        assert_eq!(phase(&st5, "A2"), Some("pending-validation"));
        assert_eq!(deps_validated, BTreeSet::from(["A2".to_string()]));
    }

    /// The one-hot state has no second map to drift: every child relation is derived from the
    /// entries, and a claim never steals a block still waiting on a parent.
    #[test]
    fn a_tracked_block_has_one_phase() {
        let mut state = BlockReceiverState::<MId>::new();
        let (next, _) = state.begin_stored("child".to_string());
        state = next;
        let (next, _) = state
            .end_stored("child".to_string(), parents(&[("parent", true)]))
            .unwrap();
        state = next;
        assert_eq!(phase(&state, "child"), Some("waiting"));
        assert_eq!(phase(&state, "parent"), Some("requested"));
        assert_eq!(
            children(&state, "parent"),
            BTreeSet::from(["child".to_string()])
        );
        assert_eq!(
            state.claim_reoffer(&"child".to_string()),
            ReofferClaim::Claimed,
            "a stored block claimed by the re-offer sweep moves to one pending-validation phase"
        );
        assert_eq!(phase(&state, "child"), Some("pending-validation"));
    }
}
