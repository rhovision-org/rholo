//! Block processing (port of `blocks/BlockProcessor.scala`).

use rchain_shared::chan;
use std::collections::BTreeSet;
use std::sync::Arc;

use rchain_block_storage::block_store::BlockStore;
use rchain_block_storage::dag::dag_storage::BlockDagStorage;
use rchain_crypto::hash::blake2b256_hash::Blake2b256Hash;
use rchain_models::block::state_hash::StateHash;
use rchain_models::block_hash::BlockHash;
use rchain_models::block_metadata::BlockMetadata;
use rchain_models::casper::protocol::casper_message::BlockMessage;
use rchain_shared::lock::Unpoison;
use rchain_shared::log::{Log, LogSource};
use rchain_shared::refined::BlockHeight;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::task::{JoinError, JoinHandle, JoinSet};

use crate::block_disposition::{
    BlockDispositionStore, EQUIVOCATION_VERDICT_STAGE, MAX_FAULT_RETRIES,
};
use crate::block_status::BlockStatus;
use crate::interpreter_util::ShardHealth;
use crate::merging::BlockIndex;
use crate::multi_parent_casper::ValidateError;
use crate::protocol::comm_util::CommUtil;
use crate::runtime_manager::RuntimeManager;
use rchain_models::validator::Validator;

/// **This validator's own key has equivocated, as proven by a verdict this node holds** (#576).
///
/// The H-1 gate's refusal of a block by *this* key is a fact about the key, not about the block:
/// the DAG holds a different block at the same sender and sequence, so another copy of this
/// validator — a wiped store that signed before it caught up, or a stolen key — has signed twice.
/// Proposing again would deepen the fork, so every proposal trigger refuses from here.
///
/// **The state is derived, not stored.** The C367 verdict row is durable and the refused body is in
/// the block store, so the start-up seed reconstructs the sentence; a restart cannot silently
/// resume a forked key. Nothing clears it: a validator whose key equivocated rotates the key or
/// unbonds. The process cell exists so the proposer and the status surface read the same fact.
static OWN_KEY_EQUIVOCATION: std::sync::OnceLock<Mutex<Option<String>>> =
    std::sync::OnceLock::new();

fn own_key_equivocation_cell() -> &'static Mutex<Option<String>> {
    OWN_KEY_EQUIVOCATION.get_or_init(|| Mutex::new(None))
}

/// The proof, as the sentence the operator needs, or `None` while this key has no recorded offence.
pub fn own_key_equivocation() -> Option<String> {
    own_key_equivocation_cell().lock().unpoison().clone()
}

/// Seed the halt at startup from the durable verdict rows (see [`own_key_equivocation`]). The first
/// offence is the record; a later call does not replace it.
pub fn seed_own_key_equivocation(reason: Option<String>) {
    if let Some(reason) = reason {
        let mut cell = own_key_equivocation_cell().lock().unpoison();
        if cell.is_none() {
            *cell = Some(reason);
        }
    }
}

fn record_own_key_equivocation(reason: String) {
    seed_own_key_equivocation(Some(reason));
}

/// Tests only: the production halt has no clear (see the static's note).
#[cfg(test)]
pub(crate) fn clear_own_key_equivocation() {
    *own_key_equivocation_cell().lock().unpoison() = None;
}

/// **How many received blocks this process has dropped before a DAG entry**, and the most recent
/// one. The live private-chain incident had no counter for this state: the only trace was one
/// `log.error`, and the node's surfaces still reported a healthy height. The process-wide cell is
/// the P0 loudness half; the disposition ledger (U19) is the durable per-shard half.
static PIPELINE_FAULTS: AtomicU64 = AtomicU64::new(0);
static LAST_PIPELINE_FAULT: Mutex<Option<String>> = Mutex::new(None);
/// **The fault latch reads the current view, not its history** (Law 54a).
///
/// `PIPELINE_FAULTS` is a lifetime counter kept for evidence; the gates used to
/// fold it into readiness, so one transient fault held `ready=false` and refused
/// deploys for the rest of the process even after the block was retried and
/// settled. The outstanding set is the obligation the node still owes: a fault
/// inserts its block, a settled verdict removes it, and a restart seeds it from
/// the durable disposition ledger.
static PIPELINE_FAULTED_BLOCKS: std::sync::OnceLock<Mutex<BTreeSet<BlockHash>>> =
    std::sync::OnceLock::new();
static PIPELINE_FAULT_LEDGER_UNKNOWN: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

fn faulted_blocks() -> &'static Mutex<BTreeSet<BlockHash>> {
    PIPELINE_FAULTED_BLOCKS.get_or_init(|| Mutex::new(BTreeSet::new()))
}

pub fn pipeline_faults() -> u64 {
    PIPELINE_FAULTS.load(Ordering::Relaxed)
}

/// Blocks this process still owes a verdict for. This is what readiness and the
/// propose/deploy gates read.
pub fn pipeline_faults_outstanding() -> u64 {
    // A ledger that could not be read is unknown, and unknown is not clean.
    if PIPELINE_FAULT_LEDGER_UNKNOWN.load(Ordering::Relaxed) {
        return 1;
    }
    faulted_blocks().lock().unpoison().len() as u64
}

pub fn clear_pipeline_fault(hash: &BlockHash) {
    faulted_blocks().lock().unpoison().remove(hash);
}

pub fn pipeline_fault_is_outstanding(hash: &BlockHash) -> bool {
    faulted_blocks().lock().unpoison().contains(hash)
}

/// Seed the latch from the durable ledger at startup, so a restart does not read
/// a fresh empty process cell as a clean pipeline.
pub fn seed_pipeline_faults(hashes: impl IntoIterator<Item = BlockHash>) {
    faulted_blocks().lock().unpoison().extend(hashes);
    PIPELINE_FAULT_LEDGER_UNKNOWN.store(false, Ordering::Relaxed);
}

/// The durable ledger could not be read at startup. Readiness fails closed:
/// publishing a zero would claim there is no outstanding obligation when the
/// record of one is unavailable.
pub fn mark_pipeline_fault_ledger_unreadable() {
    PIPELINE_FAULT_LEDGER_UNKNOWN.store(true, Ordering::Relaxed);
}

pub fn last_pipeline_fault() -> Option<String> {
    LAST_PIPELINE_FAULT.lock().unpoison().clone()
}

/// **Tests only: start the next node as a fresh process would.** Production boots one node per
/// process, so these cells are process-wide by design. A test process that boots successive nodes
/// (a suite that stops one node and starts the next in the same binary) must clear the previous
/// node's pipeline-fault, deferral and own-key cells between phases; otherwise a fault left by an
/// earlier node blocks the next node's proposals and deploys (`pipeline_faults_outstanding() > 0`),
/// and the node looks like it never started producing. Do not call while another node is running in
/// this process: the observer-pair phase clears it only after both of its nodes have stopped.
pub fn clear_process_block_processor_state() {
    *own_key_equivocation_cell().lock().unpoison() = None;
    faulted_blocks().lock().unpoison().clear();
    PIPELINE_FAULT_LEDGER_UNKNOWN.store(false, Ordering::Relaxed);
    PIPELINE_FAULTS.store(0, Ordering::Relaxed);
    *LAST_PIPELINE_FAULT.lock().unpoison() = None;
    deferred_ancestry().lock().unpoison().clear();
    *LAST_DEFERRAL_REASON.lock().unpoison() = None;
}

/// **Blocks this process has deferred for unavailable ancestry** (Law 116's deferral arm; RC-4 item
/// C). A deferred block is not a verdict: it is an obligation to fetch the missing inputs and offer
/// the block again. Keyed by hash so a re-deferral counts once; the last reason names the missing
/// hash an operator can compare with the peer tip.
static DEFERRED_ANCESTRY: std::sync::OnceLock<Mutex<BTreeSet<BlockHash>>> =
    std::sync::OnceLock::new();
static LAST_DEFERRAL_REASON: Mutex<Option<String>> = Mutex::new(None);

fn deferred_ancestry() -> &'static Mutex<BTreeSet<BlockHash>> {
    DEFERRED_ANCESTRY.get_or_init(|| Mutex::new(BTreeSet::new()))
}

pub fn deferred_blocks() -> u64 {
    deferred_ancestry().lock().unpoison().len() as u64
}

pub fn last_deferral_reason() -> Option<String> {
    LAST_DEFERRAL_REASON.lock().unpoison().clone()
}

/// The block's inputs arrived: it is no longer an outstanding deferral.
pub fn clear_deferral(hash: &BlockHash) {
    deferred_ancestry().lock().unpoison().remove(hash);
}

fn note_deferral(block: &BlockMessage, missing: &[BlockHash]) {
    deferred_ancestry()
        .lock()
        .unpoison()
        .insert(block.block_hash);
    *LAST_DEFERRAL_REASON.lock().unpoison() = Some(format!(
        "{} at height {}: {} justification(s) not yet validated (first: {})",
        block.block_hash.to_hex(),
        block.block_number,
        missing.len(),
        missing
            .first()
            .map(|hash| hash.to_hex())
            .unwrap_or_else(|| "none".to_string())
    ));
}

/// **How many missing hashes one deferral asks for.** Justifications are a bounded set, but the
/// request path is network-facing; eight is the per-block fan-out the retriever's own capacity
/// bounds are sized for.
const MAX_ANCESTRY_REQUESTS: usize = 8;

pub(crate) fn note_pipeline_fault(block: &BlockMessage, stage: &str, error: &str) {
    PIPELINE_FAULTS.fetch_add(1, Ordering::Relaxed);
    faulted_blocks().lock().unpoison().insert(block.block_hash);
    *LAST_PIPELINE_FAULT.lock().unpoison() = Some(format!(
        "{} at {}: {error}",
        block.block_hash.to_hex(),
        stage
    ));
}

/// **The deadline on one block's validation** (HAZOP F-U19-09, RCA S2/S7).
///
/// The processor awaits each validation future serially. A replay that stops making progress — a
/// stalled store read, a detached reducer task, a merge search that never returns — therefore holds
/// every later block behind it, and the node's height stands still with no fault anywhere. There was
/// no deadline at all; this is the bound.
///
/// The value is policy, not a measured optimum: a block at the largest deploy count on a slow host
/// can legitimately take minutes, and a false timeout is a fault on a healthy node. Ten minutes is
/// deliberately far above any observed validation on the testnet; an operator can only shorten the
/// wedge by restarting, never lengthen this without a rebuild. Aborting is **not** assumed to leave a
/// clean replay: the aborted task may have written checkpoints or roots, so the timeout arms the
/// same `pipelineFaults` latch that withholds proposals and deploy admission and requires an operator
/// restart or resume. The alternative — waiting for ever behind a silent task — is the failure this
/// bound exists to refuse.
pub const BLOCK_VALIDATION_TIMEOUT: Duration = Duration::from_secs(600);

/// Await one validation task, or fault the pipeline and abort it at the deadline.
///
/// Returns `None` on timeout (the caller skips the block); `Some(joined)` otherwise, leaving the
/// panic arm to the caller so both failure shapes are recorded the same way.
async fn validation_within_deadline<T: Send + 'static>(
    mut handle: JoinHandle<T>,
    timeout: Duration,
    block: &BlockMessage,
    log: &Arc<dyn Log>,
    source: LogSource,
) -> Option<Result<T, JoinError>> {
    match tokio::time::timeout(timeout, &mut handle).await {
        Ok(joined) => Some(joined),
        Err(_) => {
            // **Abort before returning, not instead of it.** Dropping the handle would leave the task
            // running detached and silent — the very shape this bound exists to make impossible. The
            // caller records the fault (process cell + durable ledger).
            handle.abort();
            log.error(
                source,
                &format!(
                    "Block #{} {} validation did not return within {timeout:?}; the replay task \
                     was aborted and the pipeline is faulted. Restart or resume the node only after \
                     deciding whether the aborted replay left partial runtime state",
                    block.block_number,
                    block.block_hash.to_hex()
                ),
            );
            None
        }
    }
}

/// Record a retryable node fault in the durable ledger **and** the process-wide fault cell.
///
/// Both are needed and neither substitutes for the other: the ledger is what survives a restart and
/// what the retry loop reads; the cell is what `/health` and the propose/deploy gates read now. A
/// ledger write that fails is itself logged as a fault, because the alternative is a stored body
/// with no record — the orphan state U19 exists to forbid.
/// **The stage a validation `Internal` failure is recorded under** (Law 88d). The height and
/// sequence checks produce `missing justification <hex>` for a justification the node cannot
/// resolve; that failure is named, so an operator (and the retry sweep) can tell it from a store or
/// runtime fault. The verdict is unchanged — the block still fails and is still retried.
fn internal_fault_stage(reason: &str) -> &'static str {
    // The lookup's own error is wrapped by the summary ("block summary failed: missing
    // justification <hex>"), so the marker is matched anywhere in the sentence, not at its start.
    if reason.contains("missing justification") {
        "missing justification"
    } else {
        "validation internal"
    }
}

/// **The hash a missing-justification error names.** The error text is the only carrier the replay
/// path provides; the sentence is fixed ("... missing justification <hex>") and the last hex run is
/// the block. A parse failure returns `None`, and the caller keeps the fault arm — an unparsable
/// message must still be visible rather than silently deferred.
fn missing_justification_hash(reason: &str) -> Option<BlockHash> {
    let marker = "missing justification ";
    let start = reason.rfind(marker)? + marker.len();
    let hex: String = reason[start..]
        .chars()
        .take_while(|c| c.is_ascii_hexdigit())
        .collect();
    BlockHash::try_from_hex(&hex).ok()
}

/// **A deferral is an obligation, not a fault** (Law 116's deferral arm; RC-4 item C). The body stays
/// in the durable ledger as a `Deferred` pending row; the sweep re-offers it on the next tick once
/// the missing parents validate. The missing hashes are requested from peers (bounded), and the
/// process gauge names the last deferral for `/health`.
async fn record_deferral(
    disposition: &BlockDispositionStore,
    retriever: Option<&Arc<crate::blocks::block_retriever::BlockRetriever>>,
    block: &BlockMessage,
    missing: &[BlockHash],
    log: &Arc<dyn Log>,
    source: LogSource,
) {
    note_deferral(block, missing);
    match disposition
        .mark_pending(
            block.block_hash,
            block.block_number,
            crate::block_disposition::PendingStage::Deferred,
        )
        .await
    {
        Ok(()) => log.warn(
            source,
            &format!(
                "Block #{} {} deferred: {} justification(s) not yet validated; the ancestry is \
                 requested and the block will be re-offered (Law 116, RC-4 item C)",
                block.block_number,
                block.block_hash.to_hex(),
                missing.len()
            ),
        ),
        Err(e) => log.error(
            source,
            &format!(
                "Block #{} {} deferred, but the disposition ledger could not record it: {e}",
                block.block_number,
                block.block_hash.to_hex()
            ),
        ),
    }
    if let Some(retriever) = retriever {
        for hash in missing.iter().take(MAX_ANCESTRY_REQUESTS) {
            retriever.request_missing_dependency(hash).await;
        }
    }
}

async fn record_block_fault(
    disposition: &BlockDispositionStore,
    block: &BlockMessage,
    stage: &str,
    reason: &str,
    log: &Arc<dyn Log>,
    source: LogSource,
) {
    note_pipeline_fault(block, stage, reason);
    match disposition
        .mark_faulted(block.block_hash, block.block_number, stage, reason)
        .await
    {
        Ok(attempts) if attempts >= MAX_FAULT_RETRIES => log.error(
            source,
            &format!(
                "Block #{} {} faulted at {stage} ({reason}); the retry budget is spent after \
                 {attempts} attempts and the block is quarantined until an operator reset",
                block.block_number,
                block.block_hash.to_hex()
            ),
        ),
        Ok(attempts) => log.error(
            source,
            &format!(
                "Block #{} {} faulted at {stage} ({reason}); recorded for retry {attempts}/{MAX_FAULT_RETRIES}",
                block.block_number,
                block.block_hash.to_hex()
            ),
        ),
        Err(e) => log.error(
            source,
            &format!(
                "Block #{} {} faulted at {stage} ({reason}) but the disposition could not be \
                 recorded: {e}; if the node restarts before the next attempt the body may be \
                 orphaned",
                block.block_number,
                block.block_hash.to_hex()
            ),
        ),
    }
}

/// **An equivocation at insert is a verdict, not an obligation** (AUDIT C367).
///
/// The DAG's H-1 gate refuses a second, distinct block by one sender at one `seq_num` before any
/// write: the DAG can never hold both, so no retry can change the outcome. Recording it as a
/// retryable fault instead left the body in the disposition ledger for eight escalating retries
/// (~20 minutes), and the process-wide fault latch — which the proposer gate reads — stopped
/// *this* node producing for as long as the row lived, re-seeded from the ledger on every
/// restart. One equivocating validator therefore took every honest node out of production.
///
/// The refusal is the outcome: the DAG's own equivocation-evidence record is the durable offence
/// (C200), the body's ledger row is marked as a verdict that owes nothing (so the orphan audit
/// still sees it accounted for, while the latch and the start-up seed do not), and production is
/// left alone. The log names the height, sender and sequence number so the two sides of the
/// collision are joinable.
///
/// **One case is not left alone**: when the refused block is by *this node's* key, the proof is
/// about the key, and proposing again would deepen a fork — see [`own_key_equivocation`] (#576).
fn is_equivocation_refusal(error: &str) -> bool {
    error.starts_with(crate::dag::EQUIVOCATION_PREFIX)
}

async fn record_equivocation_verdict(
    disposition: &BlockDispositionStore,
    block: &BlockMessage,
    reason: &str,
    own_key: Option<&Validator>,
    log: &Arc<dyn Log>,
    source: LogSource,
) {
    // **A refusal of this key's own block is a fact about the key** (#576). Another copy of this
    // validator signed a different block at the same sequence — a wiped store that signed before
    // it caught up, or a stolen key. Refusing to propose is the only safe continuation: the fork is
    // real, and extending it would add weight to a branch this node cannot know is wrong.
    if own_key.is_some_and(|key| block.sender == *key) {
        let sentence = format!(
            "this validator's key equivocated: block #{} {} (sequence {}) was refused because the \
             DAG holds a different block by this key at that sequence, so another copy of this \
             validator has signed twice ({reason})",
            block.block_number,
            block.block_hash.to_hex(),
            block.seq_num,
        );
        record_own_key_equivocation(sentence.clone());
        log.error(
            source,
            &format!(
                "{sentence}; every proposal trigger now refuses until the key is rotated or its \
                 bond withdrawn — POST /api/v1/autopropose/resume does not clear this, because the \
                 proof is a verdict, not a transient fault"
            ),
        );
    } else {
        log.error(
            source,
            &format!(
                "Block #{} {} from {} refused at dag insert: the DAG already holds a different block \
                 by this sender at sequence {}; the refusal is final (no retry) and does not block \
                 this node's production",
                block.block_number,
                block.block_hash.to_hex(),
                rchain_shared::base16::encode(&block.sender.as_bytes()[..8]),
                block.seq_num,
            ),
        );
    }
    // The row stays as the body's accounting (the orphan audit reads rows) with the budget spent,
    // so the start-up seed and the re-offer skip it; only the owner of a lost row would fault.
    if let Err(e) = disposition
        .mark_terminal_fault(
            block.block_hash,
            block.block_number,
            EQUIVOCATION_VERDICT_STAGE,
            reason,
        )
        .await
    {
        log.error(
            source,
            &format!(
                "Block {} equivocation verdict could not be recorded: {e}; the body may read as \
                 an orphan to the next ownership audit",
                block.block_hash.to_hex()
            ),
        );
    }
    // An earlier attempt at the same body may have latched a retryable fault; the verdict
    // discharges it. This node must not stop producing because a peer equivocated.
    clear_pipeline_fault(&block.block_hash);
}

/// A fault no retry can fix is parked with the budget already spent; it stays loud and only an
/// operator clears it.
async fn record_terminal_fault(
    disposition: &BlockDispositionStore,
    block: &BlockMessage,
    stage: &str,
    reason: &str,
    log: &Arc<dyn Log>,
    source: LogSource,
) {
    note_pipeline_fault(block, stage, reason);
    if let Err(e) = disposition
        .mark_terminal_fault(block.block_hash, block.block_number, stage, reason)
        .await
    {
        log.error(
            source,
            &format!(
                "Block {} terminal fault could not be recorded: {e}",
                block.block_hash.to_hex()
            ),
        );
    }
}

/// **A verdict settles the obligation.** Accepted and refused blocks are both DAG metadata now; the
/// ledger row is deleted. A failed delete is not fatal — the next start reads the DAG first and
/// settles a row whose block is already inserted — but it is logged because the row would otherwise
/// look like an open obligation.
async fn settle_block(
    disposition: &BlockDispositionStore,
    block: &BlockMessage,
    log: &Arc<dyn Log>,
    source: LogSource,
) {
    match disposition.settle(block.block_hash).await {
        // The obligation is discharged: the fault no longer blocks readiness, and a deferral is no
        // longer outstanding (Law 116's deferral arm; RC-4 item C).
        Ok(_) => {
            clear_pipeline_fault(&block.block_hash);
            clear_deferral(&block.block_hash);
        }
        Err(e) => log.warn(
            source,
            &format!(
                "could not settle the disposition of block {} after its verdict: {e}; the next \
                 start reconciles it from the DAG",
                block.block_hash.to_hex()
            ),
        ),
    }
}

/// Cap on the number of blocks validated concurrently (per batch). The receiver only emits
/// dependency-free blocks, so a batch of siblings is mutually independent and replayable in parallel.
fn max_parallel_block_validation() -> usize {
    std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
}

/// Bound pending hash-only announcements independently of replay validation.
/// An unavailable peer may consume the transport timeout for every announcement;
/// awaiting that timeout after every DAG insert serializes the whole receiver.
const MAX_PENDING_HASH_ANNOUNCEMENTS: usize = 32;

struct BlockHashAnnouncements {
    tasks: JoinSet<()>,
    limit: usize,
    log: Arc<dyn Log>,
}

impl BlockHashAnnouncements {
    fn new(log: Arc<dyn Log>) -> Self {
        Self {
            tasks: JoinSet::new(),
            limit: MAX_PENDING_HASH_ANNOUNCEMENTS,
            log,
        }
    }

    fn report(&self, result: Result<(), JoinError>) {
        if let Err(error) = result {
            self.log.error(
                LogSource::new("casper.blocks.BlockProcessor"),
                &format!("block hash announcement task failed: {error}"),
            );
        }
    }

    async fn enqueue<F>(&mut self, announcement: F)
    where
        F: std::future::Future<Output = ()> + Send + 'static,
    {
        while let Some(result) = self.tasks.try_join_next() {
            self.report(result);
        }
        while self.tasks.len() >= self.limit {
            if let Some(result) = self.tasks.join_next().await {
                self.report(result);
            }
        }
        self.tasks.spawn(announcement);
    }

    async fn finish(&mut self) {
        while let Some(result) = self.tasks.join_next().await {
            self.report(result);
        }
    }
}

/// **Publish an accepted block's post-state as `CURRENT_ROOT`** (law 80, B40, HAZOP F-U17-10).
///
/// Only a block at the DAG's top publishes: `latest_block_number()` is one past the highest height,
/// so `block_num + 1 == latest` is the tip (a same-height sibling is also accepted; either
/// post-state is a state an accepted block carried). An older acceptance does not move the pointer
/// backwards.
///
/// A refusal (`Ok(false)`: no checkpoint recorded the root) or a store error is **logged, not
/// returned** — the insert has already succeeded, and the boot reconciliation republishes the latest
/// accepted root on the next start.
pub(crate) async fn publish_accepted_root(
    dag: &dyn BlockDagStorage,
    runtime: &RuntimeManager,
    block_num: BlockHeight,
    post_state: StateHash,
    log: &Arc<dyn Log>,
) {
    let latest = dag.get_representation().await.latest_block_number();
    if i64::from(block_num) + 1 < latest {
        return;
    }
    let root = Blake2b256Hash::from_byte_array(post_state.as_bytes());
    let source = LogSource::new("casper.block-processor");
    match runtime.publish_accepted_root(root).await {
        Ok(true) => {}
        Ok(false) => log.warn(
            source,
            &format!(
                "accepted block at height {block_num} names a post-state no checkpoint recorded; \
                 CURRENT_ROOT stays where it was (law 80)"
            ),
        ),
        Err(e) => log.warn(
            source,
            &format!(
                "could not publish the accepted root at height {block_num}: {e}; the boot \
                 reconciliation retries"
            ),
        ),
    }
}

// **Why nothing here defers a `missing justification` refusal** (AUDIT C211, #223).
//
// This loop used to hold a bounded list of blocks refused for a justification that had not arrived,
// retrying them with the next delivered batch. It was removed on 2026-10-04, after C211's cause was
// fixed at its source, because the refusal it protected against **cannot reach this loop at all**:
//
// * the **only** producer into this processor is `pump_validated_blocks`, fed by the receiver's
//   `out_tx` (`node/src/runtime/node_runtime.rs:852-863`), and `out_tx` is sent a hash **only when
//   that block's dependency set is empty** — `block_receiver.rs`'s `has_all_deps` and `finished`'s
//   release set, both now computed as "every justification is in the DAG", under the receiver's lock
//   (`end_stored_awaiting`, #223's fix). The receiver's *other* outlet, `send_to_validate`'s
//   `put_to_incoming_queue`, goes back into the **receiver** (`incoming_blocks_tx`), not here.
// * the DAG index those two read only ever grows, and `BlockMetadataStore::add` writes the **store
//   first** and the index second (`block_metadata_store.rs:57-70`, AUDIT C172), so
//   `index contains j ⟹ store contains j` for every `j`.
// * `validate::block_number` / `sequence_number` read the **store** (`dag.lookup`), so a released
//   block's every justification is readable and the summary cannot fail this way.
//
// Measured too: the two `fixed-run1`/`fixed-run2` rejoins in `spec/audit/evidence/n223-rejoin-blocks/`
// record **zero** refusals across a full rejoin burst. A deferral here would therefore be dead code —
// and not inert if it ever did fire: a parked block rides **every** subsequent batch, so an
// unresolvable one would be replayed up to the cap on each delivery, for ever.

/// The receiver and disposition sweeps may offer the same stored body concurrently.
/// Keep exact hash duplicates out of replay; different hashes must still reach
/// validation even when they share a sender and sequence number.
fn unique_received_blocks(batch: Vec<BlockMessage>) -> Vec<BlockMessage> {
    let mut seen = BTreeSet::new();
    batch
        .into_iter()
        .filter(|block| seen.insert(block.block_hash))
        .collect()
}

/// Process incoming blocks: validate a batch concurrently, insert serially in topological order,
/// notify the validated queue, and broadcast the block hash (port of `BlockProcessor.apply`).
pub async fn apply<F, Fut>(
    mut input_blocks: mpsc::Receiver<BlockMessage>,
    validated_tx: mpsc::Sender<BlockMessage>,
    released_tx: mpsc::Sender<BlockMessage>,
    shard_id: String,
    min_phlo_price: i64,
    max_number_of_parents: i32,
    // This node's validator key, when it has one. Only an equivocation refused against **this**
    // key stops production (#576); a peer's offence is a verdict (C367).
    own_key: Option<Validator>,
    dag: Arc<dyn BlockDagStorage>,
    block_store: BlockStore,
    disposition: BlockDispositionStore,
    runtime: Arc<RuntimeManager>,
    comm_util: Arc<CommUtil>,
    // **How a deferred block's missing ancestry is requested** (Law 116's deferral arm; RC-4 item
    // C). `None` in a fixture that does not drive the receive path; the node always attaches it.
    retriever: Option<Arc<crate::blocks::block_retriever::BlockRetriever>>,
    block_index: F,
    log: Arc<dyn Log>,
    health: ShardHealth,
    // **The runtime's admissible pre-state roots** (review R2). A received block is replayed only
    // from the accepted root or a root this node derived by accepting a validated post-anchor
    // block (a state it holds); a certified window root is a *read* permission, not a replay base
    //. A block that fails the gate is refused as an uncertified pre-state — a verdict, not
    // an internal fault. `None` (before boot installs the window) is a retryable internal fault,
    // never an acceptance.
    accepted_window: crate::engine::anchor::SharedAcceptedWindow,
) where
    F: Fn(BlockHash) -> Fut + Clone + Send + Sync + 'static,
    Fut: std::future::Future<Output = Result<Arc<BlockIndex>, String>> + Send + 'static,
{
    let source = LogSource::new("casper.blocks.BlockProcessor");
    let mut announcements = BlockHashAnnouncements::new(log.clone());
    while let Some(first) = input_blocks.recv().await {
        // Drain a batch of dependency-free blocks, bounded by the concurrency cap.
        let mut batch = vec![first];
        while batch.len() < max_parallel_block_validation() {
            match input_blocks.try_recv() {
                Ok(block) => batch.push(block),
                Err(_) => break,
            }
        }

        // A disposition sweep can race the receiver's handoff. Deduplicate within
        // this batch, then discard deliveries committed by an earlier batch. All
        // validation tasks in the previous batch have finished before this point.
        let mut uninserted = Vec::new();
        for block in unique_received_blocks(batch) {
            if dag.get_representation().await.contains(&block.block_hash) {
                settle_block(&disposition, &block, &log, source).await;
                // A late receiver handoff may still hold dependency state.
                // Release that state without replay, rebroadcast or proposer taps.
                chan::send(&released_tx, block).await;
                continue;
            }
            uninserted.push(block);
        }
        let batch = uninserted;

        // Validate each block concurrently. Validation is verify-only (replay) and forks its own
        // replay runtime per block, so blocks in the batch are independent.
        let mut handles = Vec::with_capacity(batch.len());
        // One snapshot for the batch: a block accepted earlier in this batch feeds `derived` only
        // after its insert, and its children arrive in a later batch.
        let window = accepted_window.read().await.clone();
        for block in &batch {
            let dag = dag.clone();
            let block_store = block_store.clone();
            let runtime = runtime.clone();
            let shard_id = shard_id.clone();
            let block_index = block_index.clone();
            let block = block.clone();
            let log = log.clone();
            let health = health.clone();
            let accepted_window = accepted_window.clone();
            // **The gate runs before replay.** A missing window is a retryable fault; an unpermitted
            // pre-state is a verdict about this node's accepted history, not about the block's
            // execution, and it never reaches the runtime.
            let justifications_committed =
                justifications_are_committed(dag.as_ref(), window.as_ref(), &block.justifications)
                    .await;
            let committed_history =
                is_committed_history(dag.as_ref(), window.as_ref(), &block).await;
            let ancestry = classify_ancestry(window.as_ref(), &block);
            let refusal = pre_replay_refusal(
                window.as_ref(),
                &block,
                justifications_committed,
                committed_history,
                &ancestry,
            );
            handles.push(tokio::spawn(async move {
                if let Some(refusal) = refusal {
                    return refusal;
                }
                crate::multi_parent_casper::validate_with_window(
                    dag.as_ref(),
                    &block_store,
                    runtime.as_ref(),
                    &block,
                    &shard_id,
                    min_phlo_price,
                    max_number_of_parents,
                    &block_index,
                    &log,
                    &health,
                    Some(&accepted_window),
                )
                .await
            }));
        }

        // Insert serially in drained order (a valid topological order: parents are emitted before
        // children), then forward/broadcast only blocks that validated successfully.
        for (block, handle) in batch.into_iter().zip(handles) {
            let Some(joined) =
                validation_within_deadline(handle, BLOCK_VALIDATION_TIMEOUT, &block, &log, source)
                    .await
            else {
                record_block_fault(
                    &disposition,
                    &block,
                    "validation timeout",
                    "no verdict within the deadline",
                    &log,
                    source,
                )
                .await;
                continue;
            };
            let result = match joined {
                Ok(r) => r,
                Err(e) => {
                    record_block_fault(
                        &disposition,
                        &block,
                        "validator task panicked",
                        &e.to_string(),
                        &log,
                        source,
                    )
                    .await;
                    continue;
                }
            };
            let (block_meta, status) = match result {
                Ok(meta) => (meta, Ok(())),
                Err(ValidateError::ValidationFailed(meta, status)) => (meta, Err(status)),
                Err(ValidateError::SelfEquivocation) => {
                    record_terminal_fault(
                        &disposition,
                        &block,
                        "self-equivocation",
                        "a received block cannot self-equivocate; retry cannot change this",
                        &log,
                        source,
                    )
                    .await;
                    continue;
                }
                // Only the proposer's `SelfBuilt` path constructs this (#564). A received block
                // reaching it is a wiring fault, not a verdict about the block, so it is recorded as
                // terminal and named rather than folded into a retryable internal failure.
                Err(ValidateError::SelfReplayFailed(failure)) => {
                    record_terminal_fault(
                        &disposition,
                        &block,
                        "self-replay-failure",
                        &format!(
                            "a received block was validated as self-built; this is a wiring fault: {}",
                            failure.describe()
                        ),
                        &log,
                        source,
                    )
                    .await;
                    continue;
                }
                // **Defer, do not condemn** (Law 116's deferral arm; RC-4 item C). A block whose
                // justifications are not yet available is kept in the durable ledger and its missing
                // hashes are requested. This path deliberately does not touch `pipeline_faults`:
                // that latch halts production process-wide, and a transient ancestor gap is not a
                // fault of this node's pipeline.
                Err(ValidateError::MissingAncestry { missing }) => {
                    record_deferral(
                        &disposition,
                        retriever.as_ref(),
                        &block,
                        &missing,
                        &log,
                        source,
                    )
                    .await;
                    continue;
                }
                Err(ValidateError::Internal(e)) => {
                    // **A missing justification is a deferral, not a pipeline fault** (Law 116's
                    // deferral arm; RC-4 item C). It can arrive here when a parent disappears
                    // between the receiver's dependency check and the replay (a rewind, or a
                    // re-offer of a stored body), and the fault latch would halt production
                    // process-wide for a block whose input is merely late. The error names the hash;
                    // defer, request it, and let the sweep re-offer.
                    if internal_fault_stage(&e) == "missing justification" {
                        if let Some(hash) = missing_justification_hash(&e) {
                            record_deferral(
                                &disposition,
                                retriever.as_ref(),
                                &block,
                                &[hash],
                                &log,
                                source,
                            )
                            .await;
                            continue;
                        }
                    }
                    // An `Internal` failure is retryable by the disposition ledger's schedule, not
                    // droppable. A `missing justification` that cannot name its hash is kept here
                    // rather than folded into "validation internal", where it is indistinguishable
                    // from a store or runtime fault (Law 88d).
                    record_block_fault(
                        &disposition,
                        &block,
                        internal_fault_stage(&e),
                        &e,
                        &log,
                        source,
                    )
                    .await;
                    continue;
                }
            };
            // A validated block's roots become admissible only if the insert commits; keep the
            // metadata for the note below.
            let accepted_meta = status.is_ok().then(|| block_meta.clone());
            if let Err(e) = dag.insert(block_meta, block.clone()).await {
                if is_equivocation_refusal(&e) {
                    record_equivocation_verdict(
                        &disposition,
                        &block,
                        &e,
                        own_key.as_ref(),
                        &log,
                        source,
                    )
                    .await;
                } else {
                    record_block_fault(&disposition, &block, "dag insert", &e, &log, source).await;
                }
                continue;
            }
            // The insert committed, so either verdict is a DAG record; the durable obligation is
            // discharged before the notification below.
            settle_block(&disposition, &block, &log, source).await;
            match status {
                Ok(()) => {
                    // **The block's derived roots are now inputs a child may build on.** Noted beside
                    // the accepted insert, so a rejected block never widens the window.
                    if let Some(meta) = accepted_meta {
                        let mut guard = accepted_window.write().await;
                        if let Some(window) = guard.as_mut() {
                            window.note_roots(&meta);
                        }
                    }
                    // **The block-age stamp.** Only a new highest height moves it (the cell compares),
                    // so a same-height sibling or a backfilled block does not make an idle shard look
                    // live. This is the writer `lastBlockAgeMs` reads.
                    health.note_block_height(i64::from(block.block_number));
                    // **Awaiting, so a full queue backpressures this processor instead of growing**
                    // (C175). The queue is what the block receiver consumes to advance the round/fringe
                    // state, and the producer here is CPU-bound replay validation — exactly the shape R15
                    // bounded on the other half of this pipeline. `let _ =` stays: a send fails only when
                    // every receiver is gone, which is shutdown, and the block is already in the DAG.
                    chan::send(&validated_tx, block.clone()).await;
                    // Keep the completion notification and DAG insertion on the
                    // acceptance path. Network timeouts belong to a separate,
                    // bounded set of hash-only tasks, not to the next replay.
                    let comm = comm_util.clone();
                    let hash = block.block_hash;
                    let creator = block.sender.as_bytes().to_vec();
                    announcements
                        .enqueue(async move {
                            comm.send_block_hash(&hash, &creator).await;
                        })
                        .await;
                }
                // **The `Display` sentence, not the `Debug` variant name** (#139). `{status:?}` printed
                // `InvalidStateHash` and nothing else, so an operator could not tell a pre-state
                // disagreement from a post-state one — the two are now different statuses — nor read
                // what either means. The hash-carrying line is the interpreter's
                // (`casper.interpreter.validate`); this one says which block and who sent it.
                Err(status) => {
                    // **A failed insert is still a DAG entry and must release its waiting
                    // children.** Only the accepted arm uses `validated_tx` (and its taps);
                    // this separate stream feeds the receiver's `finished_if_present` without
                    // proposing or attesting to a refused block.
                    chan::send(&released_tx, block.clone()).await;
                    log.warn(
                        source,
                        &format!(
                            "Block #{} {} from {} failed validation: {status}",
                            block.block_number,
                            block.block_hash.to_hex(),
                            rchain_shared::base16::encode(&block.sender.as_bytes()[..8])
                        ),
                    )
                }
            }
        }
    }
    announcements.finish().await;
}

/// **What the pre-replay gate can see of a block's ancestry** (Law 116's deferral arm; RC-4 item C).
#[derive(Clone, Debug, PartialEq, Eq)]
enum Ancestry {
    /// Every justification is the anchor or a validated block.
    Ready,
    /// At least one justification is absent, unvalidated, or present as a failed record.
    Unavailable(Vec<BlockHash>),
    /// The block names no justifications at all — the malformed shape the gate still refuses.
    Empty,
}

/// **Classify a block's justifications as inputs this node can replay from.**
///
/// The predicate is the accepted window's own (`permits_justifications`): a justification is
/// available when it is the anchor or in `validated` — *blocks this node validated*. Mirroring the
/// window rather than the DAG's `validation_failed` flags matters: a block validated before a
/// restart is in the DAG and in the boot-seeded window, and a fetched block justifying it must be
/// admitted, not condemned. Everything else (absent, unvalidated, failed) is unavailable and the
/// block is deferred. A missing window is the gate's retryable `Internal` arm, not a classification.
fn classify_ancestry(
    window: Option<&crate::engine::anchor::AcceptedWindow>,
    block: &BlockMessage,
) -> Ancestry {
    if block.justifications.is_empty() {
        return Ancestry::Empty;
    }
    let Some(window) = window else {
        return Ancestry::Ready;
    };
    let unavailable: Vec<BlockHash> = block
        .justifications
        .iter()
        .copied()
        .filter(|justification| !window.permits_justifications(std::slice::from_ref(justification)))
        .collect();
    if unavailable.is_empty() {
        Ancestry::Ready
    } else {
        Ancestry::Unavailable(unavailable)
    }
}

/// **The pre-replay gate's decision** (review R2). `None` admits the block to replay; `Some` is the
/// outcome the processor records instead — a retryable internal fault when the boot has not installed
/// the window, a `MissingAncestry` deferral when an input is unavailable, or a `ValidationFailed`
/// with the failed metadata when the pre-state is not admissible.
/// A multi-parent block's pre-state is a fresh merge, not a parent root; it is admissible when every
/// justification is the anchor or a block this node validated (C402), or when every justification is
/// **committed history**: a post-anchor block routinely justifies a same-height sibling and a
/// validator's stale block below it, and neither is a state the merge reads — the merge starts from
/// the certificate's signed fringe state. **Committed history is the anchor's seen closure, not every
/// block at or below its height** (`Rchain.MergeScope.IsCommittedHistory`); a post-certificate
/// sibling at the anchor's height is a latest message, and refusing it by height alone made every
/// post-anchor block disagree about the pre-state (2026-11-17 cold join). The store is still not
/// permission: replay recomputes that pre-state from the same justifications.
fn pre_replay_refusal(
    window: Option<&crate::engine::anchor::AcceptedWindow>,
    block: &BlockMessage,
    justifications_committed: bool,
    // **Committed history is the anchor's closure, not every block at or below its height**
    // (`Rchain.MergeScope.IsCommittedHistory`). A post-certificate sibling at the anchor's height is
    // a latest message the next block's merge must read; refusing it by height alone made every
    // post-anchor block disagree about the pre-state (the 2026-11-17 cold-join run).
    committed_history: bool,
    // **What this node holds of the block's inputs** (Law 116's deferral arm; RC-4 item C).
    ancestry: &Ancestry,
) -> Option<Result<BlockMetadata, ValidateError>> {
    match window {
        None => Some(Err(ValidateError::Internal(
            "the accepted validation window is not installed yet".to_string(),
        ))),
        Some(_window) if committed_history => {
            let status = BlockStatus::UncertifiedPreState;
            Some(Err(ValidateError::ValidationFailed(
                crate::multi_parent_casper::mark_failed(&BlockMetadata::from_block(block), status),
                status,
            )))
        }
        Some(window)
            if !window.permits_block(block.pre_state_hash, &block.justifications)
                && !justifications_committed =>
        {
            // **No divergence verdict without available inputs** (Law 116's deferral arm; RC-4 item
            // C). If every justification were available, `permits_justifications` would have admitted
            // the block; reaching here with a nonempty set means at least one input is missing or
            // failed. That is a gap to fetch, not a disagreement to condemn. The empty shape is the
            // only refusal left.
            if let Ancestry::Unavailable(missing) = ancestry {
                return Some(Err(ValidateError::MissingAncestry {
                    missing: missing.clone(),
                }));
            }
            let status = BlockStatus::UncertifiedPreState;
            Some(Err(ValidateError::ValidationFailed(
                crate::multi_parent_casper::mark_failed(&BlockMetadata::from_block(block), status),
                status,
            )))
        }
        Some(_) => None,
    }
}

/// **Every justification is committed history at or below the anchor's height**. The height
/// comes from the DAG's records; an unknown justification is never committed. An empty set is not an
/// exemption (the genesis shape is not a received post-anchor block).
async fn justifications_are_committed(
    dag: &dyn BlockDagStorage,
    window: Option<&crate::engine::anchor::AcceptedWindow>,
    justifications: &[BlockHash],
) -> bool {
    let Some(window) = window else {
        return false;
    };
    if justifications.is_empty() {
        return false;
    }
    for justification in justifications {
        match dag.lookup(justification).await {
            Ok(Some(meta)) if i64::from(meta.block_num) <= window.anchor_height() => {}
            _ => return false,
        }
    }
    true
}

/// **Is this block in the anchor's seen closure?** The predicate is `Rchain.MergeScope.IsCommittedHistory`:
/// committed history is the anchor's closure, not every block at or below its height. The anchor
/// itself is left to the other gate arms, as before. A DAG that does not hold the anchor's message is
/// not evidence of history; the block is admitted and the later gates decide.
async fn is_committed_history(
    dag: &dyn BlockDagStorage,
    window: Option<&crate::engine::anchor::AcceptedWindow>,
    block: &BlockMessage,
) -> bool {
    let Some(window) = window else {
        return false;
    };
    if block.block_hash == window.anchor_block() {
        return false;
    }
    if i64::from(block.block_number) > window.anchor_height() {
        return false;
    }
    let representation = dag.get_representation().await;
    representation
        .dag_message_state
        .msg_map
        .get(&window.anchor_block())
        .is_some_and(|anchor| anchor.seen.contains(&block.block_hash))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The own-key halt is **process-global by design** (it stops this process's proposer), so the
    /// two tests that write it must not run concurrently. Without this lock the C367 peer case can
    /// clear the latch and then observe the C369 own-key case's latch — a scheduler-dependent red
    /// that says nothing about either behaviour. The production paths need the shared cell; the
    /// tests need only to take turns.
    static OWN_KEY_HALT_TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    /// **The pipeline-fault set is process-global**, so tests that read or write it must not run
    /// concurrently: the deferral test asserts its outstanding count is unchanged, and a recorder
    /// test on another thread can move it between the two samples. The lock is separate from the
    /// own-key one because the cells are independent; no test takes both in the opposite order.
    static PIPELINE_FAULT_TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    /// **A missing justification is recorded under its own stage** (Law 88d): not "validation
    /// internal", where it would be indistinguishable from a store or runtime fault.
    #[test]
    fn a_missing_justification_is_recorded_under_its_own_stage() {
        assert_eq!(
            internal_fault_stage("missing justification abcd"),
            "missing justification"
        );
        assert_eq!(
            internal_fault_stage("block summary failed: store read"),
            "validation internal"
        );
    }

    /// **The latch is a current obligation, not a lifetime count** (Law 54a). Seeding models the
    /// durable ledger at startup; a repeated row is still one obligation; a settled verdict clears
    /// it. Uses a synthetic hash so it cannot collide with the block fixture's obligations.
    #[tokio::test]
    async fn the_fault_latch_is_a_current_obligation() {
        let _guard = PIPELINE_FAULT_TEST_LOCK.lock().await;
        let hash = BlockHash::new([0xcd; 32]);
        assert!(!pipeline_fault_is_outstanding(&hash));
        seed_pipeline_faults([hash]);
        assert!(pipeline_fault_is_outstanding(&hash));
        seed_pipeline_faults([hash]);
        assert!(
            pipeline_fault_is_outstanding(&hash),
            "a repeated obligation is one obligation"
        );
        clear_pipeline_fault(&hash);
        assert!(!pipeline_fault_is_outstanding(&hash));
    }

    #[tokio::test]
    async fn clearing_process_block_processor_state_starts_a_fresh_node() {
        let _fault_guard = PIPELINE_FAULT_TEST_LOCK.lock().await;
        let _halt_guard = OWN_KEY_HALT_TEST_LOCK.lock().await;
        let hash = BlockHash::new([0xce; 32]);
        seed_pipeline_faults([hash]);
        mark_pipeline_fault_ledger_unreadable();
        assert_eq!(pipeline_faults_outstanding(), 1);
        clear_process_block_processor_state();
        assert_eq!(pipeline_faults_outstanding(), 0);
        assert_eq!(pipeline_faults(), 0);
        assert!(own_key_equivocation().is_none());
        assert_eq!(deferred_blocks(), 0);
    }

    /// **An equivocation verdict accounts for its body without owing an outcome** (C367).
    ///
    /// The body is owed after an earlier transient fault and the latch is seeded, which models a
    /// restart that re-reads the durable ledger. The refusal must keep the row (deleting it makes
    /// the body an orphan the ownership audit blocks readiness over) and clear the obligation
    /// (recording it as outstanding would block this node's production for every retry window and
    /// after every restart — how one equivocating validator stalled the node in the M3 join arm).
    #[tokio::test]
    async fn an_equivocation_verdict_accounts_for_the_body_without_owing_it() {
        let _fault_guard = PIPELINE_FAULT_TEST_LOCK.lock().await;
        let _halt_guard = OWN_KEY_HALT_TEST_LOCK.lock().await;
        use crate::block_disposition::BlockDispositionCodec;
        use rchain_block_storage::dag::codecs::BlockHashCodec;
        use rchain_shared::store_manager::{database, InMemoryStoreManager};

        let manager = InMemoryStoreManager::default();
        let kv = database(
            &manager,
            "block-disposition-test",
            Arc::new(BlockHashCodec),
            Arc::new(BlockDispositionCodec),
        )
        .await
        .expect("in-memory ledger");
        let store = BlockDispositionStore::from_store(Arc::new(kv));

        let block = sample_block();
        store
            .mark_faulted(
                block.block_hash,
                block.block_number,
                "dag insert",
                "justification not present in message map",
            )
            .await
            .expect("a prior transient fault");
        seed_pipeline_faults([block.block_hash]);
        assert!(pipeline_fault_is_outstanding(&block.block_hash));

        assert!(is_equivocation_refusal(
            "equivocation detected: sender produced two blocks with the same sequence number"
        ));
        assert!(
            !is_equivocation_refusal("justification not present in message map"),
            "only the H-1 refusal is a verdict; every other insert error stays retryable"
        );

        let log: Arc<dyn Log> = Arc::new(rchain_shared::log::NopLog);
        // **A peer's offence is a verdict and leaves production alone** (C367): the refused block's
        // sender is not this node's key.
        clear_own_key_equivocation();
        record_equivocation_verdict(
            &store,
            &block,
            "equivocation detected: sender produced two blocks with the same sequence number",
            Some(&Validator::new([0x77; 65])),
            &log,
            LogSource::new("casper.blocks.BlockProcessor"),
        )
        .await;
        assert!(
            own_key_equivocation().is_none(),
            "a peer's equivocation must not stop this node's production"
        );

        let row = store
            .get(&block.block_hash)
            .await
            .expect("ledger read")
            .expect("the row is the body's accounting; deleting it makes the body an orphan");
        assert!(
            row.is_equivocation_verdict(),
            "the row must carry the verdict stage with the retry budget spent"
        );
        assert!(
            store
                .outstanding()
                .await
                .expect("outstanding read")
                .is_empty(),
            "a verdict owes no outcome: the start-up seed and the re-offer must skip it"
        );
        assert_eq!(
            store.unsettled().await.expect("unsettled read").len(),
            1,
            "the body stays accounted for"
        );
        assert!(
            !pipeline_fault_is_outstanding(&block.block_hash),
            "a permanently refused block must not hold readiness or the proposer gate"
        );
    }

    /// **A refusal of this key's own block latches the proposal halt** (#576): the proof is about
    /// the key, not the block, so proposing again would deepen the fork.
    #[tokio::test]
    async fn an_own_key_equivocation_verdict_latches_the_proposal_halt() {
        // `record_equivocation_verdict` clears the block's pipeline-fault entry; the same sample
        // block hash is used by the deferral test's outstanding-count assertion, so this recorder
        // test belongs under the same lock (pipeline-fault first, own-key second).
        let _fault_guard = PIPELINE_FAULT_TEST_LOCK.lock().await;
        let _halt_guard = OWN_KEY_HALT_TEST_LOCK.lock().await;
        use crate::block_disposition::BlockDispositionCodec;
        use rchain_block_storage::dag::codecs::BlockHashCodec;
        use rchain_shared::store_manager::{database, InMemoryStoreManager};

        clear_own_key_equivocation();
        let manager = InMemoryStoreManager::default();
        let kv = database(
            &manager,
            "block-disposition-test-own-key",
            Arc::new(BlockHashCodec),
            Arc::new(BlockDispositionCodec),
        )
        .await
        .expect("in-memory ledger");
        let store = BlockDispositionStore::from_store(Arc::new(kv));
        let block = sample_block();
        let own = block.sender.clone();
        let log: Arc<dyn Log> = Arc::new(rchain_shared::log::NopLog);
        record_equivocation_verdict(
            &store,
            &block,
            "equivocation detected: sender produced two blocks with the same sequence number",
            Some(&own),
            &log,
            LogSource::new("casper.blocks.BlockProcessor"),
        )
        .await;

        let reason = own_key_equivocation().expect("an own-key refusal must latch the halt");
        assert!(
            reason.contains(&block.block_hash.to_hex()),
            "the halt must name the refused block: {reason}"
        );
        assert!(
            reason.contains(&block.seq_num.to_string()),
            "the halt must name the sequence: {reason}"
        );
        // The durable half is still written: the start-up seed reconstructs the halt from it.
        assert!(store
            .get(&block.block_hash)
            .await
            .expect("ledger read")
            .expect("the verdict row")
            .is_equivocation_verdict());
        clear_own_key_equivocation();
        assert!(own_key_equivocation().is_none());
    }

    /// A minimal block for the fault/deadline tests. `block-storage`'s shared fixture is
    /// `#[cfg(test)]` inside that crate, so it is not reachable from here (CI caught exactly that).
    fn sample_block() -> BlockMessage {
        use rchain_models::block::state_hash::StateHash;
        use rchain_models::casper::protocol::casper_message::RholangState;
        use rchain_models::validator::Validator;
        use rchain_shared::refined::SeqNum;
        use std::collections::{BTreeMap, BTreeSet};

        BlockMessage {
            version: 1,
            shard_id: "root".to_string(),
            block_hash: BlockHash::new([0xab; 32]),
            block_number: BlockHeight::zero(),
            sender: Validator::new([0x11; 65]),
            seq_num: SeqNum::zero(),
            pre_state_hash: StateHash::new([1u8; 32]),
            post_state_hash: StateHash::new([2u8; 32]),
            justifications: vec![],
            bonds: BTreeMap::new(),
            rejected_deploys: BTreeSet::new(),
            rejected_blocks: BTreeSet::new(),
            rejected_senders: BTreeSet::new(),
            state: RholangState {
                deploys: vec![],
                system_deploys: vec![],
            },
            sig_algorithm: "secp256k1".to_string(),
            sig: vec![1],
            timestamp: 0,
        }
    }

    #[test]
    fn concurrent_receiver_and_retry_deliveries_are_replayed_once() {
        let first = sample_block();
        let mut sibling = first.clone();
        sibling.block_hash = BlockHash::new([0xcd; 32]);
        let selected = unique_received_blocks(vec![
            first.clone(),
            first.clone(),
            sibling.clone(),
            first.clone(),
            sibling.clone(),
        ]);
        assert_eq!(selected.len(), 2);
        assert_eq!(selected[0].block_hash, first.block_hash);
        assert_eq!(selected[1].block_hash, sibling.block_hash);
        // A conflicting block at the same sender/sequence is not an exact
        // duplicate. It must still pass through the existing equivocation checks.
        assert_eq!(selected[0].sender, selected[1].sender);
        assert_eq!(selected[0].seq_num, selected[1].seq_num);
    }

    #[tokio::test]
    async fn a_stalled_hash_announcement_does_not_hold_the_next_one() {
        let mut announcements = BlockHashAnnouncements::new(Arc::new(rchain_shared::log::NopLog));
        let (release, held) = tokio::sync::oneshot::channel();
        announcements
            .enqueue(async move {
                held.await.unwrap();
            })
            .await;
        let (accepted, observed) = tokio::sync::oneshot::channel();
        announcements
            .enqueue(async move {
                accepted.send(()).unwrap();
            })
            .await;

        tokio::time::timeout(std::time::Duration::from_secs(1), observed)
            .await
            .expect("a stalled peer must not serialize later announcements")
            .unwrap();
        release.send(()).unwrap();
        announcements.finish().await;
    }

    /// **A validation that never returns is a fault, not a wait.** The processor used to await the
    /// task with no deadline, so one hung replay held every later block and the height stood still
    /// with nothing recorded (HAZOP F-U19-09). The deadline aborts the task and increments the
    /// process-wide fault the readiness/refusal gates read.
    #[tokio::test]
    async fn a_hung_validation_times_out_and_faults_the_pipeline() {
        let _guard = PIPELINE_FAULT_TEST_LOCK.lock().await;
        use crate::block_disposition::{BlockDisposition, BlockDispositionCodec, PendingStage};
        use rchain_block_storage::dag::codecs::BlockHashCodec;
        use rchain_shared::store_manager::{database, InMemoryStoreManager};

        let block = sample_block();
        let log: Arc<dyn Log> = Arc::new(rchain_shared::log::NopLog);
        let kv = database(
            &InMemoryStoreManager::default(),
            "block-disposition",
            Arc::new(BlockHashCodec),
            Arc::new(BlockDispositionCodec),
        )
        .await
        .expect("in-memory ledger");
        let store = BlockDispositionStore::from_store(Arc::new(kv));
        store
            .mark_pending(block.block_hash, block.block_number, PendingStage::Stored)
            .await
            .expect("pending row");
        let before = pipeline_faults();
        let handle = tokio::spawn(std::future::pending::<()>());
        let outcome = validation_within_deadline(
            handle,
            Duration::from_millis(10),
            &block,
            &log,
            LogSource::new("casper.blocks.BlockProcessor"),
        )
        .await;
        assert!(
            outcome.is_none(),
            "a hung validation must not be awaited to completion"
        );
        record_block_fault(
            &store,
            &block,
            "validation timeout",
            "no verdict within the deadline",
            &log,
            LogSource::new("casper.blocks.BlockProcessor"),
        )
        .await;
        assert!(
            pipeline_faults() > before,
            "a timeout must be visible as a fault"
        );
        assert!(
            pipeline_fault_is_outstanding(&block.block_hash),
            "a faulted block is an outstanding obligation the gates read"
        );
        assert!(
            last_pipeline_fault().is_some_and(
                |f| f.contains("validation timeout") && f.contains(&block.block_hash.to_hex())
            ),
            "the fault must name the stage and the block"
        );
        assert!(matches!(
            store.get(&block.block_hash).await.expect("ledger read"),
            Some(BlockDisposition::Faulted { attempts: 1, .. })
        ));
    }

    /// The deadline is a *deadline*, not a fixed delay: a validation that returns first is
    /// unaffected.
    #[tokio::test]
    async fn a_validation_that_returns_before_the_deadline_is_delivered() {
        let block = sample_block();
        let log: Arc<dyn Log> = Arc::new(rchain_shared::log::NopLog);
        let handle = tokio::spawn(async { 7u8 });
        let outcome = validation_within_deadline(
            handle,
            Duration::from_secs(5),
            &block,
            &log,
            LogSource::new("casper.blocks.BlockProcessor"),
        )
        .await;
        assert_eq!(outcome.map(|joined| joined.unwrap()), Some(7));
    }

    #[tokio::test]
    async fn hash_announcement_capacity_backpressures_and_shutdown_drains() {
        let mut announcements = BlockHashAnnouncements::new(Arc::new(rchain_shared::log::NopLog));
        announcements.limit = 2;
        let mut releases = Vec::new();
        for _ in 0..2 {
            let (release, held) = tokio::sync::oneshot::channel();
            releases.push(release);
            announcements
                .enqueue(async move {
                    held.await.unwrap();
                })
                .await;
        }
        let (accepted, observed) = tokio::sync::oneshot::channel();
        let mut next = Box::pin(announcements.enqueue(async move {
            accepted.send(()).unwrap();
        }));
        std::future::poll_fn(|cx| {
            assert!(std::future::Future::poll(next.as_mut(), cx).is_pending());
            std::task::Poll::Ready(())
        })
        .await;
        releases.remove(0).send(()).unwrap();
        next.await;
        releases.remove(0).send(()).unwrap();
        announcements.finish().await;
        observed.await.unwrap();
        assert!(announcements.tasks.is_empty());
    }

    /// The concurrency cap is never zero: a zero would mean no block is ever validated concurrently —
    /// or, if it were used as a batch size, that a batch of blocks is never processed at all. The
    /// host fallback is the only arm that can go wrong here, and it cannot return zero.
    #[test]
    fn the_parallel_validation_cap_is_never_zero() {
        let cap = max_parallel_block_validation();
        assert!(cap >= 1, "a zero cap would stall block validation: {cap}");
        assert_eq!(
            cap,
            std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(4),
            "the cap follows the host's parallelism"
        );
    }

    /// **Review R2 — the pre-replay gate consults the accepted window, not the store.** A root that
    /// is merely historical is refused with the named status; the anchor root is admitted; and a
    /// boot that has not installed the window yet is a retryable fault, never an acceptance.
    #[test]
    fn the_pre_replay_gate_refuses_an_uncertified_historical_pre_state() {
        use crate::engine::anchor::{AcceptedState, GenesisPin};

        let genesis = sample_block();
        let pin = GenesisPin {
            block: genesis.block_hash,
            post_state: genesis.post_state_hash,
        };
        let accepted = AcceptedState::from_genesis(pin, &genesis).expect("genesis anchor");
        let window = crate::engine::anchor::AcceptedWindow::from_accepted(&accepted);

        let mut child = sample_block();
        child.block_number = BlockHeight::try_from(10).expect("height");
        child.block_hash = BlockHash::new([0xcd; 32]);
        child.pre_state_hash = StateHash::new([9u8; 32]);
        match pre_replay_refusal(Some(&window), &child, false, false, &Ancestry::Empty) {
            Some(Err(ValidateError::ValidationFailed(meta, status))) => {
                assert_eq!(status, BlockStatus::UncertifiedPreState);
                assert!(
                    meta.validation_failed,
                    "the refusal must be recorded as a failed validation"
                );
                assert_eq!(
                    meta.failure_cause,
                    Some(rchain_models::block_metadata::FailureCause::Divergence),
                    "a local view of the accepted history is a divergence, not the block's fault"
                );
            }
            _ => panic!("an uncertified historical pre-state must be refused before replay"),
        }

        child.pre_state_hash = genesis.post_state_hash;
        assert!(
            pre_replay_refusal(Some(&window), &child, false, false, &Ancestry::Empty).is_none(),
            "the anchor root is an admissible pre-state"
        );

        assert!(
            matches!(
                pre_replay_refusal(None, &child, false, false, &Ancestry::Empty),
                Some(Err(ValidateError::Internal(_)))
            ),
            "an uninstalled window is a retryable fault, not an acceptance"
        );
    }

    /// **C402 — the merged pre-state of a multi-parent block is not a parent root.** The gate must
    /// admit the block when every justification is the anchor or a block this node validated, and
    /// leave replay to recompute the merge. The same block with an unknown or empty justification set
    /// stays refused; that is the C393 property.
    #[test]
    fn the_pre_replay_gate_admits_a_merged_pre_state_over_validated_justifications() {
        use crate::engine::anchor::{AcceptedState, GenesisPin};
        use rchain_models::block::state_hash::StateHash;

        let genesis = sample_block();
        let pin = GenesisPin {
            block: genesis.block_hash,
            post_state: genesis.post_state_hash,
        };
        let accepted = AcceptedState::from_genesis(pin, &genesis).expect("genesis anchor");
        let mut window = crate::engine::anchor::AcceptedWindow::from_accepted(&accepted);

        let mut parent_a = BlockMetadata::from_block(&sample_block());
        parent_a.block_hash = BlockHash::new([0xaa; 32]);
        parent_a.post_state_hash = StateHash::new([0xa1; 32]);
        parent_a.fringe_state_hash = StateHash::new([0xa2; 32]);
        parent_a.validated = true;
        parent_a.validation_failed = false;
        window.note_roots(&parent_a);

        let mut parent_b = BlockMetadata::from_block(&sample_block());
        parent_b.block_hash = BlockHash::new([0xbb; 32]);
        parent_b.post_state_hash = StateHash::new([0xb1; 32]);
        parent_b.fringe_state_hash = StateHash::new([0xb2; 32]);
        parent_b.validated = true;
        parent_b.validation_failed = false;
        window.note_roots(&parent_b);

        let mut child = sample_block();
        child.block_number = BlockHeight::try_from(2).expect("height");
        child.block_hash = BlockHash::new([0xcf; 32]);
        child.pre_state_hash = StateHash::new([0x77; 32]);
        child.justifications = vec![genesis.block_hash, parent_a.block_hash, parent_b.block_hash];

        assert!(
            !window.permits(child.pre_state_hash),
            "the fixture must exercise the gap: the merged pre-state is not a recorded root"
        );
        assert!(
            pre_replay_refusal(Some(&window), &child, false, false, &Ancestry::Empty).is_none(),
            "a multi-parent block with validated justifications must be admitted to replay"
        );

        let mut unknown = child.clone();
        unknown.justifications = vec![BlockHash::new([0x99; 32])];
        assert!(
            matches!(
                pre_replay_refusal(
                    Some(&window),
                    &unknown,
                    false,
                    false,
                    &Ancestry::Unavailable(unknown.justifications.clone())
                ),
                Some(Err(ValidateError::MissingAncestry { missing }))
                    if missing == unknown.justifications
            ),
            "an unknown justification is deferred, not condemned (Law 116, RC-4 item C)"
        );

        let mut orphan = child.clone();
        orphan.justifications.clear();
        assert!(
            matches!(
                pre_replay_refusal(Some(&window), &orphan, false, false, &Ancestry::Empty),
                Some(Err(ValidateError::ValidationFailed(
                    _,
                    BlockStatus::UncertifiedPreState
                )))
            ),
            "an empty justification set is not an ancestry exemption"
        );
    }

    /// **committed history justifies a merged pre-state records cannot explain.** A
    /// post-anchor block routinely justifies a sibling at the anchor's height and a validator's stale
    /// block below it; neither is a block this node validated, and neither state is read by the
    /// merge (it starts from the certificate's signed fringe state). The caller establishes the
    /// height rule from the DAG and passes the verdict; the gate must honour it, and must still
    /// refuse without it.
    #[test]
    fn the_pre_replay_gate_honours_committed_justifications() {
        use crate::engine::anchor::{AcceptedState, GenesisPin};

        let genesis = sample_block();
        let pin = GenesisPin {
            block: genesis.block_hash,
            post_state: genesis.post_state_hash,
        };
        let accepted = AcceptedState::from_genesis(pin, &genesis).expect("genesis anchor");
        let window = crate::engine::anchor::AcceptedWindow::from_accepted(&accepted);

        let mut child = sample_block();
        child.block_number = BlockHeight::try_from(1).expect("height");
        child.block_hash = BlockHash::new([0xce; 32]);
        child.pre_state_hash = StateHash::new([0x55; 32]);
        child.justifications = vec![BlockHash::new([0x99; 32])];

        assert!(
            matches!(
                pre_replay_refusal(
                    Some(&window),
                    &child,
                    false,
                    false,
                    &Ancestry::Unavailable(child.justifications.clone())
                ),
                Some(Err(ValidateError::MissingAncestry { .. }))
            ),
            "an unavailable justification is deferred until the caller's committed-history rule \
             admits it"
        );
        assert!(
            pre_replay_refusal(
                Some(&window),
                &child,
                true,
                false,
                &Ancestry::Unavailable(vec![BlockHash::new([0x99; 32])])
            )
            .is_none(),
            "the caller's committed-history rule admits the merged pre-state to replay"
        );
    }

    /// **A missing justification is deferred, not failed** (Law 116's deferral arm; RC-4 item C).
    /// The pre-replay gate returns the deferral, the durable row is `Deferred`, the process gauge
    /// names the missing hash — and crucially, no pipeline fault is raised: that latch halts
    /// production process-wide, and a transient ancestor gap is an obligation to fetch, not a fault.
    /// **The missing-justification sentence names the hash the deferral must request.** A parse
    /// failure keeps the fault arm, so this must be exact.
    #[test]
    fn a_missing_justification_error_names_its_hash() {
        let hash = BlockHash::new([0xab; 32]);
        let text = format!(
            "block summary failed: missing justification {}",
            hash.to_hex()
        );
        assert_eq!(missing_justification_hash(&text), Some(hash));
        assert_eq!(
            missing_justification_hash("validation internal: store"),
            None
        );
    }

    #[tokio::test]
    async fn a_missing_justification_is_deferred_not_failed() {
        let _guard = PIPELINE_FAULT_TEST_LOCK.lock().await;
        use crate::block_disposition::{BlockDisposition, BlockDispositionCodec, PendingStage};
        use rchain_block_storage::dag::codecs::BlockHashCodec;
        use rchain_shared::store_manager::{database, InMemoryStoreManager};

        let manager = InMemoryStoreManager::default();
        let kv = database(
            &manager,
            "block-disposition-test-deferred",
            Arc::new(BlockHashCodec),
            Arc::new(BlockDispositionCodec),
        )
        .await
        .expect("in-memory ledger");
        let store = BlockDispositionStore::from_store(Arc::new(kv));
        let block = sample_block();
        let missing = vec![BlockHash::new([0x99; 32])];
        let log: Arc<dyn Log> = Arc::new(rchain_shared::log::NopLog);
        let before = pipeline_faults_outstanding();
        record_deferral(
            &store,
            None,
            &block,
            &missing,
            &log,
            LogSource::new("casper.blocks.BlockProcessor"),
        )
        .await;

        assert_eq!(
            pipeline_faults_outstanding(),
            before,
            "a deferral must not raise a pipeline fault"
        );
        let row = store
            .get(&block.block_hash)
            .await
            .expect("ledger read")
            .expect("a deferred row");
        assert!(
            matches!(
                row,
                BlockDisposition::Pending {
                    stage: PendingStage::Deferred,
                    ..
                }
            ),
            "a deferral is a pending row, not a verdict"
        );
        assert!(
            crate::block_disposition::eligible_stored_pending(
                &row,
                crate::block_disposition::now_unix_millis()
            ),
            "the next sweep must re-offer the deferred block"
        );
        assert!(deferred_blocks() >= 1);
        assert!(last_deferral_reason()
            .expect("a named deferral")
            .contains(&missing[0].to_hex()));
        clear_deferral(&block.block_hash);
    }

    /// **A refused merge is recorded for retry, not dropped** (F-U4-01).
    ///
    /// The three merge refusals — the search budget, the native-relation conflict and the
    /// number-channel overflow — become `ValidateError::Internal` and arrive at this recorder. The
    /// contract this pins is: a durable `Faulted` row at `validation internal`, the pipeline
    /// obligation set, and the row due on the retry schedule; the attempt count grows and the row
    /// leaves the due set when the budget is spent. The producer path is read, not run — the three
    /// causes are expensive to construct — so this is the recording/retry contract for the exact
    /// reason classes, not an end-to-end merge.
    #[tokio::test]
    async fn the_three_merge_refusals_are_recorded_for_retry() {
        let _guard = PIPELINE_FAULT_TEST_LOCK.lock().await;
        use crate::block_disposition::{
            now_unix_millis, BlockDisposition, BlockDispositionCodec, BlockDispositionStore,
            FIRST_RETRY_DELAY_MS, MAX_FAULT_RETRIES, MAX_RETRY_DELAY_MS,
        };
        use rchain_block_storage::dag::codecs::BlockHashCodec;
        use rchain_shared::store_manager::{database, InMemoryStoreManager};

        let manager = InMemoryStoreManager::default();
        let kv = database(
            &manager,
            "block-disposition-test-merge-refusals",
            Arc::new(BlockHashCodec),
            Arc::new(BlockDispositionCodec),
        )
        .await
        .expect("in-memory ledger");
        let store = BlockDispositionStore::from_store(Arc::new(kv));
        let log: Arc<dyn Log> = Arc::new(rchain_shared::log::NopLog);

        let reasons = [
            "merge search exceeded its budget (H-U4-01)",
            "blocks 0000000000000000000000000000000000000000000000000000000000000001 and \
             0000000000000000000000000000000000000000000000000000000000000002 both write \
             native slot <0, 0>; neither has seen the other",
            "number channel diff accumulation overflow: 9223372036854775807 + 1 does not fit i64",
        ];
        for (i, reason) in reasons.iter().enumerate() {
            let mut block = sample_block();
            block.block_hash = BlockHash::new([0x80 + i as u8; 32]);
            record_block_fault(
                &store,
                &block,
                internal_fault_stage(reason),
                reason,
                &log,
                LogSource::new("casper.blocks.BlockProcessor"),
            )
            .await;

            let row = store
                .get(&block.block_hash)
                .await
                .expect("ledger read")
                .expect("a fault row");
            match &row {
                BlockDisposition::Faulted {
                    stage,
                    attempts,
                    reason: stored,
                    ..
                } => {
                    assert_eq!(
                        stage, "validation internal",
                        "the fault's stage names the funnel"
                    );
                    assert_eq!(*attempts, 1, "the first fault is attempt one");
                    assert_eq!(stored, reason, "the refusal is preserved for the operator");
                }
                other => panic!("a refused merge must be Faulted, not {other:?}"),
            }
            assert!(
                pipeline_fault_is_outstanding(&block.block_hash),
                "the refused merge is an outstanding pipeline obligation"
            );
            let due = store
                .due_retries(now_unix_millis() + FIRST_RETRY_DELAY_MS + 1)
                .await
                .expect("the due set");
            assert!(
                due.iter().any(|(hash, _)| *hash == block.block_hash),
                "a refused merge must be due for a retry, not dropped"
            );

            // The budget: the row stays Faulted but stops being due once it is spent.
            for _ in 1..MAX_FAULT_RETRIES {
                record_block_fault(
                    &store,
                    &block,
                    internal_fault_stage(reason),
                    reason,
                    &log,
                    LogSource::new("casper.blocks.BlockProcessor"),
                )
                .await;
            }
            let spent = store
                .get(&block.block_hash)
                .await
                .expect("ledger read")
                .expect("a fault row");
            assert_eq!(
                spent.attempts(),
                MAX_FAULT_RETRIES,
                "the count reaches the budget and does not exceed it"
            );
            let due = store
                .due_retries(now_unix_millis() + MAX_RETRY_DELAY_MS + 1)
                .await
                .expect("the due set");
            assert!(
                !due.iter().any(|(hash, _)| *hash == block.block_hash),
                "a quarantined fault owes no retry"
            );

            // Negative control: a settled row is not due.
            store.settle(block.block_hash).await.expect("settle");
            let due = store
                .due_retries(now_unix_millis() + MAX_RETRY_DELAY_MS + 1)
                .await
                .expect("the due set");
            assert!(
                !due.iter().any(|(hash, _)| *hash == block.block_hash),
                "a settled verdict leaves no retry obligation"
            );
            clear_pipeline_fault(&block.block_hash);
        }
    }
}
