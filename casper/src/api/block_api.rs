//! Block API surface (port of `BlockApi.scala`): the `BlockApi` trait plus the block-info
//! constructors shared with `BlockApiImpl`.

use async_trait::async_trait;

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use rchain_block_storage::dag::dag_storage::DeployId;
use rchain_models::ast::Par;
use rchain_models::block_metadata::BlockMetadata;
use rchain_models::casper::protocol::casper_message::{
    BlockMessage, ChainDomain, SignedDeployData,
};
use rchain_models::casper::protocol::checkpoint::{
    Checkpoint, CheckpointAttestation, CheckpointCertificate,
};
use rchain_models::casper::protocol::deploy_service::{
    BlockInfo, BondInfo, ContinuationsWithBlockInfo, DataWithBlockInfo, DeployExecStatus,
    FinalityAttestation, LightBlockInfo, RawBlock, Status, VerifiedCertificate,
};
use rchain_models::validator::Validator;
use rchain_shared::base16;
use rchain_shared::refined::NonNegI64;
use serde::{Deserialize, Serialize};

use rchain_block_storage::dag::dag_storage::{
    BlockDagStorage, HaltRecord, SelfReplayRecord, SelfReplayStage,
};
use rchain_shared::lock::Unpoison;

use crate::gateway::ledger::TxnLedger;
use crate::runtime_manager::CapturedReply;

/// Milliseconds since the unix epoch, or `0` for a clock before it.
///
/// Total rather than fallible: a halt whose date could not be read is still a halt, and the count
/// beside it is what a reader acts on.
fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// A block-api error (the Scala `BlockApi.Error = String`).
pub type ApiErr<A> = Result<A, String>;

/// The deploy-status label for a deploy the pool holds but no block includes yet (#487). Shared by
/// the producer and the settlement route so the `pooled` stage cannot drift from the status string.
pub const POOLED_DEPLOY_STATUS: &str = "Pooled";

/// What the node knows about one deployer key (`GET /api/v1/deployer/{pubkey}`): a block that
/// includes a deploy it signed — which means the key is public — and how far down the index reaches.
/// `block: None` is "not in any block" only when `indexed_from_height` is 0; above 0 the node is
/// still backfilling the blocks below that height after an upgrade, or (after last-finalized-state
/// sync) does not hold them at all. A multi-shard node searches every member shard and reports the
/// highest member's `indexed_from_height`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeployerInfo {
    pub block: Option<LightBlockInfo>,
    pub indexed_from_height: i64,
}

/// The node's block-creation mode + deploy-gating capabilities, exposed to apps so a wallet can
/// decide whether to surface `propose` / the faucet instead of hardcoding a devnet flag.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Capabilities {
    /// Continuous block production (`--autopropose`).
    pub autopropose: bool,
    /// Propose immediately after a deploy is accepted (`--propose-on-deploy`).
    pub propose_on_deploy: bool,
    /// Blocks are produced only by an explicit `propose` (neither of the above).
    pub manual_propose: bool,
    /// The admin HTTP surface (`POST /api/v1/propose` on 40405) is published and reachable from a
    /// browser (`--admin` + `--api-enable-devnet-cors`).
    pub admin_http: bool,
    /// Dev mode is on (`--dev-mode`).
    pub dev_mode: bool,
    /// **This node holds a validator identity for the shard and can propose at all.** Not a claim of
    /// being bonded or in the active set — that is a consensus read, and `manual_propose` cannot
    /// stand in for it: an unkeyed observer with no `--autopropose` computes
    /// `manual_propose = true`, exactly like a manual-mode validator. A client that wants to know
    /// whether a node can include a deploy reads this, not `manual_propose`.
    pub proposer: bool,
}

/// **The shard's autopropose halt, as the surface reads it** (W-N10-01, F-U10-02).
///
/// Three facts rather than the one boolean that used to stand for them: when the shard last halted,
/// how many times it has, and whether the record of the latest one reached the store. The flag alone
/// could not tell "halted" from "never halted" after a restart, and the operator's *prescribed* remedy
/// for a halt is a restart — so the remedy was what destroyed the record of the fault.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HaltStatus {
    /// When the shard last halted, in milliseconds since the unix epoch. `None` is **no halt on
    /// record**, which is a different fact from "halted at the epoch".
    pub at: Option<i64>,
    /// How many times this shard's timer has halted — the durable count, so it climbs across restarts
    /// where a per-process one would restart at zero.
    pub episodes: u64,
    /// Whether the latest halt reached the store. `false` means this process is honouring a halt the
    /// next one will not know about — said rather than implied.
    pub durable: bool,
}

/// **The operator's view of a divergence halt** (F-U26-02, #658). The block is base16 so the operator
/// can pass it back as the acknowledgement; `durable` carries the same "unknown, not never" meaning
/// [`HaltStatus::durable`] does.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DivergenceHaltStatus {
    pub at_ms: i64,
    pub block: String,
    pub seq_num: i64,
    pub episodes: u64,
    pub durable: bool,
}

/// **The shard's divergence-halt state, as one observation** (F-U26-04, #658).
///
/// Three states, not a nullable record beside a boolean: a null `divergenceHalt` used to mean both
/// "no halt" and "the record could not be read", and those are opposite instructions to a proposer.
/// `Unreadable` is a halt — production stops and serving continues — and only a successful read
/// retires it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum DivergenceHaltObservation {
    #[default]
    Clear,
    Halted(DivergenceHaltStatus),
    /// The durable record could not be read. **Unknown is not absence.**
    Unreadable {
        reason: String,
    },
}

impl DivergenceHaltObservation {
    /// Whether production is stopped by this observation. Serving is unaffected by either halt.
    pub fn halted(&self) -> bool {
        !matches!(self, Self::Clear)
    }
}

/// The durable own-signed-sequence record (Law 122, D26-02), as the operator surface reads it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OwnSequenceRecordStatus {
    /// The record on disk. `None` with `error: None` means no record; `None` with `error: Some`
    /// means the read failed — **unknown**, not absent.
    pub record: Option<OwnSequenceRecord>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OwnSequenceRecord {
    pub height: i64,
    pub seq_num: i64,
    pub block: String,
}

/// The durable equivocation evidence (D26-13): the validators whose offence is stored.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EquivocationEvidenceStatus {
    pub validators: Vec<String>,
    /// Why the evidence could not be read; **unknown**, not "no evidence".
    pub error: Option<String>,
}

/// The committed RSpace root (D26-15).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RspaceRootStatus {
    pub root: Option<String>,
    /// Why the root could not be read; **unknown**, not "no root".
    pub error: Option<String>,
}

/// The node-local gateway coordinator ledger (D26-14).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GatewayTxnStatus {
    pub total: u64,
    pub in_flight: u64,
    /// Why the ledger could not be read, or why none is attached.
    pub error: Option<String>,
}

/// **The four durable-state surfaces the U26 census owed** (D26-02/13/14/15, F-U26-01, #658).
///
/// Every status carries its own `error`: a read failure is published as unknown, never as an empty
/// reading, so the surface cannot quietly turn a store failure into "nothing on record".
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DurableStateSurfaces {
    pub own_sequence_record: OwnSequenceRecordStatus,
    pub equivocation_evidence: EquivocationEvidenceStatus,
    pub rspace_root: RspaceRootStatus,
    pub gateway_txn: GatewayTxnStatus,
}

/// **A shard's proposer health, as the API reports it.**
///
/// **The flag names its trigger, and that is the point.** Three paths feed the proposer queue — the
/// autopropose tap, the attest-on-new-blocks tap, and the admin `POST /api/propose` — and only the
/// autopropose *timer* stops when the failure count reaches `AUTOPROPOSE_MAX_CONSECUTIVE_FAILURES`
/// (`node/src/runtime/node_runtime.rs`). The other two keep running, so a node whose timer has halted
/// can still produce blocks on inbound traffic or on demand. A field called `halted` would claim more
/// than the code does; this one says which trigger stopped, and the counter is reported beside it
/// because that is what an operator needs to tell "quiet" from "broken" (#148's probe needs exactly
/// that witness — the API could not tell the three causes apart).
/// **The last self-validation refusal** (#485, #564): the proposer built a block and then refused it.
/// The code is [`crate::block_status::BlockStatus::code`], `internal-error`, or one of the replay
/// codes — a closed vocabulary, not the prose message, because a machine reads it.
///
/// **The detail fields are the incident's missing evidence** (#564). The old record carried only the
/// code and the block; a self-replay refusal needs the variant's payload (the cost pair), the deploy
/// ids that could not be rebuilt, how many attempts the identical set has taken, and whether the set
/// is now held out of selection. Every field is always present (null/empty/0) so a consumer sees one
/// stable shape. The closed codes are the only thing exposed on the public `/health` summary; the
/// detail stays on the operator surface.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelfValidationRefusal {
    /// The closed code. A `String`, not a literal, because a boot-seeded record carries the code the
    /// previous process wrote; refusing to show it would lose the incident's own vocabulary.
    pub code: String,
    pub block_number: i64,
    pub seq_num: i64,
    pub at_unix_ms: i64,
    /// `ReplayCostMismatch`'s two costs; `None` for every other refusal.
    pub initial_cost: Option<i64>,
    pub replay_cost: Option<i64>,
    /// Refused deploy ids, base16, capped at the surface's display limit. `deploy_count` is the true
    /// count, so a truncation is visible rather than implied.
    pub deploy_ids: Vec<String>,
    pub deploy_count: usize,
    /// Run length for this exact `(deploy set, code)` pair. A counted refusal is `1`.
    pub attempts: u64,
    /// Whether this refusal's deploy set is now held out of the proposer's selection.
    pub excluded: bool,
    /// **The shadow replay's state verdict** (#564): `Some(true/false)` when the diagnostic second
    /// pass reached the checkpoint, `None` when it did not. The enforcing path decides the cost
    /// before the state, so without this the operator cannot tell a state-correct refusal from a
    /// divergence.
    pub state_hash_matched: Option<bool>,
    pub replayed_state_hash: Option<String>,
    /// **Whether the durable record holds the refused block body** (#564, C359/C365). The body is
    /// capped at `SELF_REPLAY_BODY_MAX`; `refused_body_len` is the true length, so an over-cap body
    /// is visible rather than implied.
    pub refused_body_available: bool,
    pub refused_body_len: u64,
    /// Whether this fault's finalised anchor has had its one reset attempt (#564).
    pub reset_attempted: bool,
    /// The anchor that attempt named, base16.
    pub reset_anchor: Option<String>,
}

impl SelfValidationRefusal {
    /// A counted refusal with no replay detail — the shape the generic `ValidationFailed` and
    /// `Internal` arms record.
    pub fn counted(code: &'static str, block_number: i64, seq_num: i64) -> Self {
        Self {
            code: code.to_string(),
            block_number,
            seq_num,
            at_unix_ms: now_ms(),
            initial_cost: None,
            replay_cost: None,
            deploy_ids: Vec::new(),
            deploy_count: 0,
            attempts: 1,
            excluded: false,
            state_hash_matched: None,
            replayed_state_hash: None,
            refused_body_available: false,
            refused_body_len: 0,
            reset_attempted: false,
            reset_anchor: None,
        }
    }
}

/// The shared cell behind [`SelfValidationRefusal`]: the proposer writes, the snapshot reads, and a
/// successful propose or the operator's resume clears it. The quarantine count lives beside the
/// record because both are written by the same arm and read by the same surface.
#[derive(Clone, Debug, Default)]
pub struct SelfValidationRefusalSink {
    cell: Arc<Mutex<Option<SelfValidationRefusal>>>,
    quarantined: Arc<AtomicU64>,
    /// **The self-replay fault latch** (#564). Distinct from the autopropose timer halt and from
    /// `PROPOSAL_ISOLATED`: it is set only when the attestation fallback also fails, and it is
    /// consulted by every proposal trigger (timer, attest tap, retry, explicit propose). The reason
    /// is a closed code so the operator surface can say why the shard stopped.
    self_replay_halted: Arc<AtomicBool>,
    self_replay_halt_reason: Arc<Mutex<Option<String>>>,
}

impl SelfValidationRefusalSink {
    /// Record one counted refusal. Called on the same paths that bump the consecutive counter.
    pub fn note(&self, code: &'static str, block_number: i64, seq_num: i64) {
        self.note_record(SelfValidationRefusal::counted(code, block_number, seq_num));
    }

    /// Record a self-replay refusal with the variant's payload and the bounded-retry state (#564).
    #[allow(clippy::too_many_arguments)]
    pub fn note_self_replay(
        &self,
        code: &'static str,
        block_number: i64,
        seq_num: i64,
        cost_pair: Option<(i64, i64)>,
        deploy_ids: Vec<String>,
        deploy_count: usize,
        attempts: u64,
        excluded: bool,
        state_hash_matched: Option<bool>,
        replayed_state_hash: Option<String>,
        refused_body_available: bool,
        refused_body_len: usize,
    ) {
        let (initial_cost, replay_cost) = match cost_pair {
            Some((initial, replay)) => (Some(initial), Some(replay)),
            None => (None, None),
        };
        self.note_record(SelfValidationRefusal {
            code: code.to_string(),
            block_number,
            seq_num,
            at_unix_ms: now_ms(),
            initial_cost,
            replay_cost,
            deploy_ids,
            deploy_count,
            attempts,
            excluded,
            state_hash_matched,
            replayed_state_hash,
            refused_body_available,
            refused_body_len: refused_body_len as u64,
            reset_attempted: false,
            reset_anchor: None,
        });
    }

    /// **Record the reset decision on the standing refusal** (#564). Called after the reset closure
    /// returns; the refusal itself is not replaced, so the body/ids/cost evidence stays.
    pub fn note_self_replay_reset(&self, reset_attempted: bool, reset_anchor: Option<String>) {
        if let Some(record) = self.cell.lock().unpoison().as_mut() {
            record.reset_attempted = reset_attempted;
            record.reset_anchor = reset_anchor;
        }
    }

    fn note_record(&self, record: SelfValidationRefusal) {
        *self.cell.lock().unpoison() = Some(record);
    }

    /// **Seed the operator surface from the durable record** (#564, C359/C365). A restart used to
    /// lose the refusal and with it the refused body's availability; the record is the evidence
    /// that outlives the process, so the surface reads it. `attempts` and `excluded` are
    /// process-local run counters, not fault evidence, and seed as zero/false.
    pub fn seed_record(&self, record: &SelfReplayRecord) {
        let deploy_ids: Vec<String> = record
            .deploy_ids
            .iter()
            .map(|id| base16::encode(id))
            .collect();
        self.note_record(SelfValidationRefusal {
            code: record.code.clone(),
            block_number: record.height,
            seq_num: record.seq_num,
            at_unix_ms: record.at_ms,
            initial_cost: record.initial_cost,
            replay_cost: record.replay_cost,
            deploy_ids,
            deploy_count: record.deploy_count as usize,
            attempts: 0,
            excluded: false,
            state_hash_matched: record.state_hash_matched,
            replayed_state_hash: record.replayed_state_hash.map(|h| base16::encode(&h)),
            // **Durable availability** (#564): a record in hand was read from the store, so the
            // `durable` marker is what makes the body's availability a fact rather than a hope.
            refused_body_available: record.durable && record.body.is_some(),
            refused_body_len: record.body_len as u64,
            reset_attempted: record.reset_attempted,
            reset_anchor: record.reset_anchor.map(|anchor| base16::encode(&anchor)),
        });
    }

    /// Clear the record. Called by the successful propose that clears the counter, and by
    /// [`ProposeHealth::clear_halt`].
    pub fn clear(&self) {
        *self.cell.lock().unpoison() = None;
    }

    /// The current record, or `None` when no refusal stands.
    pub fn snapshot(&self) -> Option<SelfValidationRefusal> {
        self.cell.lock().unpoison().clone()
    }

    /// Publish how many deploy ids are currently held out of selection.
    pub fn set_quarantined(&self, count: u64) {
        self.quarantined.store(count, Ordering::Relaxed);
    }

    /// The number of deploy ids currently held out of selection.
    pub fn quarantined(&self) -> u64 {
        self.quarantined.load(Ordering::Relaxed)
    }

    /// Latch the self-replay fault. Every proposal trigger reads this; the reason is the closed
    /// code plus the sentence the operator needs. Idempotent: a second refusal at the same fault
    /// does not replace the first reason.
    pub fn set_self_replay_halted(&self, reason: impl Into<String>) {
        let mut cell = self.self_replay_halt_reason.lock().unpoison();
        if cell.is_none() {
            *cell = Some(reason.into());
        }
        self.self_replay_halted.store(true, Ordering::Relaxed);
    }

    /// Clear the latch (the operator's explicit resume). The durable record is cleared by the same
    /// caller, store-first, so a restart cannot re-seed a fault the operator has cleared.
    pub fn clear_self_replay_halted(&self) {
        self.self_replay_halted.store(false, Ordering::Relaxed);
        *self.self_replay_halt_reason.lock().unpoison() = None;
    }

    pub fn self_replay_halted(&self) -> bool {
        self.self_replay_halted.load(Ordering::Relaxed)
    }

    pub fn self_replay_halt_reason(&self) -> Option<String> {
        self.self_replay_halt_reason.lock().unpoison().clone()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProposerHealth {
    /// Self-validation failures recorded in a row. The proposer clears it on a successful propose —
    /// "consecutive" is the whole quantity, since one success in between is a node that recovered.
    pub consecutive_self_validation_failures: u64,
    /// **Why the last counted failure happened** (#485): the closed reason code and the refused
    /// block, with the replay detail when the refusal was a self-replay failure (#564). `None` after
    /// a successful propose or an operator resume. Process-local.
    pub self_validation_refusal: Option<SelfValidationRefusal>,
    /// **Pooled deploy ids held out of selection after repeated self-replay refusals** (#564). A
    /// proposer-local liveness bound, not a pool capacity figure: the deploys stay in the pool and
    /// remain valid for every other node. Zero on a healthy proposer.
    pub pool_quarantined: u64,
    /// **A self-replay fault has latched this shard** (#564): the attestation fallback also failed,
    /// so proposing and attesting are stopped until an operator resumes. Distinct from
    /// `autopropose_timer_halted` (the timer's own halt) and from the isolation latch.
    pub self_replay_fault_halted: bool,
    /// The reason behind [`Self::self_replay_fault_halted`], when it is set.
    pub self_replay_fault_reason: Option<String>,
    /// **The divergence-halt state** (F-U26-02/F-U26-04, #658): a block's restore budget was spent,
    /// so the node stopped proposing and kept serving; or the durable record could not be read, which
    /// is a halt of its own. The halted record names the block the operator must acknowledge; there
    /// is no automatic exit.
    pub divergence_halt: DivergenceHaltObservation,
    /// **This validator's own key has equivocated** (#576): a block by this key was refused because
    /// a different block by the same key already held its sequence. Proposing is stopped
    /// **permanently** — the proof is a durable verdict, and the operator resume does not clear it;
    /// the key is rotated or the bond withdrawn.
    pub key_equivocation_halted: bool,
    /// The refused block behind [`Self::key_equivocation_halted`], as the sentence the operator
    /// needs, when it is set.
    pub key_equivocation_reason: Option<String>,
    /// The shard's autopropose timer has stopped. The value is sticky — a later success does **not**
    /// clear it — and two things restart it: the process (the halt is durable, re-seeded at boot) and
    /// the operator's `POST /api/v1/autopropose/resume`. Not the same as production having stopped:
    /// the tap and the admin `POST /api/propose` keep running.
    pub autopropose_timer_halted: bool,
    /// **The shard's autopropose halt** — when, how many, and whether it is on record.
    ///
    /// This replaces an in-memory episode count whose own doc said it did *not* survive a restart. It
    /// did not, and saying so is what left F-U10-02 open; the record is durable now, and **obeyed**: a
    /// shard whose record stands does not start its timer, so a restart cannot silently resume
    /// production on a fault nobody has cleared. See [`HaltStatus`].
    pub autopropose_halt: HaltStatus,
    /// Autopropose requests the validated-block tap refused because the timer is halted (W-N4-08).
    pub autopropose_tap_suppressed: u64,
    /// Stale-snapshot self-equivocations (§48): the node's own block collided with its already-synced
    /// block at the sequence number it derived. Not a self-validation failure — the DAG advanced under
    /// the proposal — so it is counted separately and does **not** halt the timer.
    pub stale_snapshot_self_equivocations: u64,
}

/// The autopropose timer's typed halt state. `Running` and `Halted` are exclusive, and the
/// durable flag lives with the halt it describes rather than in a sibling atomic that can disagree.
#[derive(Clone, Debug)]
enum TimerState {
    Running {
        durable: bool,
    },
    Halted {
        record: Option<HaltRecord>,
        durable: bool,
    },
}

impl Default for TimerState {
    fn default() -> Self {
        TimerState::Running { durable: false }
    }
}

/// The per-shard cell behind [`ProposerHealth`]: the proposer bumps the counter, the autopropose loop
/// records the halt, and the API reads both. Shared by `Clone` (every field is an `Arc`), so all three
/// holders see one cell rather than three copies.
#[derive(Clone, Debug, Default)]
pub struct ProposeHealth {
    failures: Arc<AtomicU64>,
    timer: Arc<Mutex<TimerState>>,
    /// Monotone, and bumped only when the flag *transitions* to set — see [`ProposeHealth::note_timer_halted`].
    /// **Seeded from the durable record at boot**, so it is the shard's count and not this process's.
    timer_halt_episodes: Arc<AtomicU64>,
    /// Autopropose requests the validated-block tap refused because the timer is halted (W-N4-08).
    /// Counted rather than silently dropped: the halt is only a halt if the tap obeys it, and a
    /// refusal nobody can see is the shape that row is about.
    tap_suppressed_halted: Arc<AtomicU64>,
    /// **Why the last counted self-validation failure happened** (#485). Written by the proposer on
    /// the same paths that bump `failures`, cleared by the success that clears it.
    self_validation_refusal: SelfValidationRefusalSink,
    /// **The clear's wake.** A halted timer parks here instead of breaking, so the admin route resumes
    /// it in-process rather than the operator needing a second restart to get a live timer back.
    resume: Arc<tokio::sync::Notify>,
    stale_snapshot_equivocations: Arc<AtomicU64>,
    /// The shard this cell reports, when the runtime knows it. Used to read **this shard's**
    /// divergence halt from the process registry; `None` falls back to the conservative any-shard
    /// answer, which is what a proposer-only test wants.
    shard_id: Option<String>,
}

impl ProposeHealth {
    pub fn new() -> Self {
        Self::default()
    }

    /// Name the shard this cell reports, so a divergence halt is read per shard rather than
    /// conservatively across the process. The runtime knows the id; the proposer-only tests do not.
    pub fn with_shard_id(mut self, shard_id: impl Into<String>) -> Self {
        let shard_id = shard_id.into();
        // **A production shard is unknown until its record has been read.** This constructor is the
        // only place that knows the id, and the boot seed runs after it; marking the shard unknown
        // here closes the window in which a proposer could read an empty registry as "no halt". A
        // seed that is dropped entirely is now a stopped proposer, not a fail-open one.
        crate::divergence_halt::seed_unreadable(
            &shard_id,
            "the shard's durable halt record has not been read",
        );
        self.shard_id = Some(shard_id);
        self
    }

    /// The counter the proposer bumps on a self-validation failure and clears on success — the same
    /// `Arc<AtomicU64>` `Proposer::apply` already takes, so the proposer needs no metrics handle of
    /// its own to be observable.
    pub fn failures(&self) -> Arc<AtomicU64> {
        self.failures.clone()
    }

    /// The sink the proposer writes the reason into on the same paths that bump [`Self::failures`],
    /// and clears on the success that clears it (#485).
    pub fn self_validation_refusal(&self) -> SelfValidationRefusalSink {
        self.self_validation_refusal.clone()
    }

    /// The counter the proposer bumps on a stale-snapshot self-equivocation (§48) — observable so a
    /// node that never recovers from the race is still visible, without counting toward the halt.
    pub fn stale_snapshot_equivocations(&self) -> Arc<AtomicU64> {
        self.stale_snapshot_equivocations.clone()
    }

    /// The counter the validated-block tap bumps when it refuses to propose (W-N4-08).
    pub fn tap_suppressed_halted(&self) -> &Arc<AtomicU64> {
        &self.tap_suppressed_halted
    }

    /// Whether the autopropose timer has stopped. The cell the timer stops on, and the one the
    /// validated-block tap has to consult: a halt that the tap ignores is not a halt (W-N4-08).
    pub fn timer_halted(&self) -> bool {
        matches!(*self.timer.lock().unpoison(), TimerState::Halted { .. })
    }

    /// **Seed the cell from the durable record at boot** (W-N10-01) — the read that lets a halt
    /// outlive the process that took it.
    ///
    /// Called after the shard's store exists and **before its timer is spawned**; a seed placed after
    /// the spawn races the first tick, which is the way this is most likely to be got wrong.
    pub fn seed_halt(&self, record: Option<HaltRecord>) {
        let mut state = self.timer.lock().unpoison();
        match record {
            Some(mut record) => {
                record.durable = true;
                self.timer_halt_episodes
                    .store(record.episodes, Ordering::Relaxed);
                *state = TimerState::Halted {
                    record: Some(record),
                    durable: true,
                };
            }
            None => {
                self.timer_halt_episodes.store(0, Ordering::Relaxed);
                if matches!(*state, TimerState::Halted { .. }) {
                    *state = TimerState::Halted {
                        record: None,
                        durable: false,
                    };
                } else {
                    *state = TimerState::Running { durable: false };
                }
            }
        }
    }

    /// **Read this shard's halt record from the store and seed the cell from it** — the boot read that
    /// lets a halt outlive the process that took it (W-N10-01, F-U10-02).
    ///
    /// Extracted from `setup_shard_runtime` so the seed — the line most likely to be dropped without a
    /// test noticing — is a function a test drives through the *real* store rather than a
    /// re-implementation of it. It must be called after the shard's store exists and **before its timer
    /// is spawned**; a seed placed after the spawn races the first tick.
    ///
    /// **A read that fails is not a boot refusal**, and the error is returned rather than swallowed so
    /// the caller can say so: this is the record of an observability fact, and refusing to start over
    /// it would trade a silence for an outage. The cell is seeded empty either way, which reads as
    /// `durable: false` — **"unknown", not "never halted"**.
    pub async fn seed_halt_from_store(&self, dag: &dyn BlockDagStorage) -> Result<(), String> {
        match dag.read_halt_record().await {
            Ok(record) => {
                self.seed_halt(record);
                Ok(())
            }
            Err(e) => {
                self.seed_halt(None);
                Err(e)
            }
        }
    }

    /// **Seed the self-replay fault latch from the durable record** (#564). A record whose stage is
    /// `ResetRequested` or `Halted` means the previous process reached the node-level rung; this one
    /// must not retry the same input. `Refused` and `Recovered` are evidence, not a stop, so they do
    /// not latch. A read that fails leaves the latch clear and returns the error so the caller can
    /// say "unknown" — a boot refusal would trade a silence for an outage.
    pub async fn seed_self_replay_from_store(
        &self,
        dag: &dyn BlockDagStorage,
    ) -> Result<(), String> {
        match dag.read_self_replay_record().await {
            Ok(Some(record)) => {
                // **The evidence outlives the process** (#564, C359/C365): the body's availability,
                // the ids, the cost pair and the reset attempt are read from the record even when
                // the stage is not latching, so a restart cannot erase the fault it must explain.
                self.self_validation_refusal.seed_record(&record);
                if matches!(
                    record.stage,
                    SelfReplayStage::ResetRequested | SelfReplayStage::Halted
                ) {
                    self.self_validation_refusal.set_self_replay_halted(format!(
                        "boot seed: {:?} at block {} (seq {}) — {}",
                        record.stage,
                        base16::encode(&record.block_hash),
                        record.seq_num,
                        record.code
                    ));
                }
                Ok(())
            }
            Ok(None) => Ok(()),
            Err(e) => Err(e),
        }
    }

    /// **Seed the divergence halt from its durable record** (F-U26-02/F-U26-04, #658). A record left
    /// by the previous process means that process gave up on a block and stopped proposing; this one
    /// must not resume on the same divergent view.
    ///
    /// **A read that fails is a halt, not an empty registry.** The shard is marked `Unreadable`
    /// before the read and on its failure, so the proposer refuses every trigger; the runtime still
    /// boots and serves. Only a successful read retires the unknown state. `seed_boot` never weakens
    /// a halt a live detection recorded while this read was in flight.
    pub async fn seed_divergence_halt_from_store(
        &self,
        dag: &dyn BlockDagStorage,
    ) -> Result<(), String> {
        let Some(shard_id) = self.shard_id.clone() else {
            return Ok(());
        };
        crate::divergence_halt::seed_unreadable(&shard_id, "the boot read has not completed");
        let _transition = crate::divergence_halt::transition(&shard_id).await;
        match dag.read_divergence_halt().await {
            Ok(record) => {
                crate::divergence_halt::seed_boot(&shard_id, record);
                Ok(())
            }
            Err(e) => {
                crate::divergence_halt::seed_unreadable(
                    &shard_id,
                    format!("the boot read failed: {e}"),
                );
                Err(e)
            }
        }
    }

    /// This shard's divergence-halt state, in the operator surface's shape.
    pub fn divergence_halt_status(&self) -> DivergenceHaltObservation {
        let state = match &self.shard_id {
            Some(shard_id) => crate::divergence_halt::state_for_shard(shard_id),
            None => crate::divergence_halt::any_state().map(|(_, state)| state),
        };
        match state {
            Some(crate::divergence_halt::HaltCell::Halted(halt)) => {
                DivergenceHaltObservation::Halted(DivergenceHaltStatus {
                    at_ms: halt.at_ms,
                    block: rchain_shared::base16::encode(&halt.block_hash),
                    seq_num: halt.seq_num,
                    episodes: halt.episodes,
                    durable: halt.durable,
                })
            }
            Some(crate::divergence_halt::HaltCell::Unreadable { reason }) => {
                DivergenceHaltObservation::Unreadable { reason }
            }
            None => DivergenceHaltObservation::Clear,
        }
    }

    /// Whether production is stopped for this shard (or, when the shard is unknown, for any):
    /// a named halt and an unreadable record are both stops.
    pub fn divergence_halted(&self) -> bool {
        match &self.shard_id {
            Some(shard_id) => crate::divergence_halt::state_for_shard(shard_id).is_some(),
            None => crate::divergence_halt::halted(),
        }
    }

    /// Record that the autopropose timer has stopped, and hand back **the record the caller must
    /// persist** — the timer cannot write the store itself, and it has already decided to stop, so it
    /// cannot refuse either.
    ///
    /// **The episode is counted on the transition, not on the call**: `swap` returns the previous
    /// value, so a second call in one process is not a second halt. The count starts from what the
    /// store held, so it is the shard's count across restarts.
    pub fn note_timer_halted(&self) -> HaltRecord {
        let mut state = self.timer.lock().unpoison();
        if let TimerState::Halted {
            record: Some(record),
            ..
        } = &*state
        {
            return record.clone();
        }
        let first = matches!(*state, TimerState::Running { .. });
        let episodes = if first {
            self.timer_halt_episodes.fetch_add(1, Ordering::Relaxed) + 1
        } else {
            self.timer_halt_episodes.load(Ordering::Relaxed)
        };
        // `durable: false` until the caller's write returns — the pessimistic half, because a reading
        // that claims durability the write has not established is the defect this record exists for.
        let record = HaltRecord {
            at_ms: now_ms(),
            episodes,
            durable: false,
        };
        *state = TimerState::Halted {
            record: Some(record.clone()),
            durable: false,
        };
        record
    }

    /// Record whether [`Self::note_timer_halted`]'s write reached the store.
    pub fn mark_halt_durable(&self, durable: bool) {
        let mut state = self.timer.lock().unpoison();
        match &mut *state {
            TimerState::Running {
                durable: running_durable,
            } => *running_durable = durable,
            TimerState::Halted { record, durable: d } => {
                *d = durable;
                if let Some(record) = record.as_mut() {
                    record.durable = durable;
                }
            }
        }
    }

    /// **The one way out of a halt**: forget it, and wake a parked timer so production resumes without
    /// a restart. Reached by `POST /api/v1/autopropose/resume` on the admin listener.
    ///
    /// **The failure counter is cleared with the flag, or the resume is a formality.** The halt fires on
    /// `consecutive_self_validation_failures >= MAX`, and a halted timer is not proposing — so nothing
    /// clears that counter while the halt stands. Waking the timer with it still at the threshold would
    /// re-halt on the very next tick, before any proposal could succeed and clear it, which would make
    /// the operator's one way out a no-op. Clearing it is what lets the retry the halt was deferring
    /// actually happen; a successful propose then clears it the ordinary way if the fault is gone, and a
    /// persisting fault re-halts after `MAX` more — which is the honest outcome, not a lost cause.
    pub fn clear_halt(&self) {
        *self.timer.lock().unpoison() = TimerState::Running { durable: true };
        self.failures.store(0, Ordering::Relaxed);
        self.self_validation_refusal.clear();
        // **The self-replay fault is a halt too** (#564): an operator resume clears it and wakes the
        // parked timer, or the one way out would leave the shard stopped.
        self.self_validation_refusal.clear_self_replay_halted();
        // **The key-equivocation halt is deliberately not cleared here** (#576). It is not a
        // transient fault: a durable verdict records that this key signed twice, and resuming it
        // would put a forked key back into production. The operator's exit is a rotated key or a
        // withdrawn bond, not this route. A resume that silently did nothing about it would also be
        // the "reported but not obeyed" defect, so the status surface names it separately.
        // Running with a finished write is the clean state; the record is gone as one transition.

        // `notify_one`, not `notify_waiters`: a permit is *stored* when nobody is parked, so a clear
        // that lands between the timer's halt and its park is not lost. `notify_waiters` wakes only
        // waiters already registered, which is a lost-wakeup race on the one path out of a halt.
        self.resume.notify_one();
    }

    /// The clear's wake, for a halted timer to park on.
    pub fn resumed(&self) -> Arc<tokio::sync::Notify> {
        self.resume.clone()
    }

    /// **The automatic post-catch-up resume** (#564, F-U23-11): the reset completed and the
    /// catch-up walk has passed its finalised anchor, so the self-replay fault is spent. Clear the
    /// latch and wake a parked timer with the same notify the operator route uses.
    ///
    /// **Narrow on purpose.** Unlike [`Self::clear_halt`], this keeps the refusal cell — the refused
    /// body, the ids and the reset attempt are the evidence the durable record exists to preserve —
    /// and it does not clear an independent autopropose timer halt. The durable record is already
    /// `Recovered` before this runs (the caller writes it store-first), so a restart does not latch.
    pub fn resume_self_replay_after_reset(&self) {
        self.self_validation_refusal.clear_self_replay_halted();
        self.resume.notify_one();
    }

    /// **Park until this shard is not halted** — the autopropose timer's own gate (W-N10-01).
    ///
    /// Extracted from the timer loop so the obedience is a function a test can drive rather than five
    /// lines buried in a spawned task. Its whole content is the flag check: the timer used to consult
    /// only `consecutive_self_validation_failures`, so a halt *seeded from the store at boot* would be
    /// reported by the surface while the loop kept proposing — the tap obeying the halt and the timer
    /// not, which is W-N4-08's defect one level up. Deleting the check (returning immediately) is the
    /// mutation that lets a node report a halt it does not honour.
    ///
    /// It parks on the notify rather than returning an error, so the operator's
    /// `POST /api/v1/autopropose/resume` resumes this shard **in-process**.
    pub async fn park_while_halted(&self) {
        // **Every halt parks here** (#564, #576): the autopropose timer's own, the self-replay
        // fault's, and a key that has equivocated. A timer that ticks through a halt would be the
        // same "reported but not obeyed" defect one level up. The resume wakes the first two; the
        // third has no wake by design, so its park is terminal for this key.
        while self.timer_halted()
            || self.self_validation_refusal.self_replay_halted()
            || self.divergence_halted()
            || crate::blocks::block_processor::own_key_equivocation().is_some()
        {
            self.resume.notified().await;
        }
    }

    /// Whether a self-replay fault has latched this shard (#564). The same cell the proposer and the
    /// taps read; a surface that reads a copy would drift from the decision.
    pub fn self_replay_halted(&self) -> bool {
        self.self_validation_refusal.self_replay_halted()
    }

    /// The sentence behind the self-replay halt, for the operator surface.
    pub fn self_replay_halt_reason(&self) -> Option<String> {
        self.self_validation_refusal.self_replay_halt_reason()
    }

    /// All three values as one observation, so a reader cannot see a count from one instant and a flag
    /// from another.
    pub fn snapshot(&self) -> ProposerHealth {
        // One read, so the flag and its sentence cannot disagree (#576).
        let key_equivocation = crate::blocks::block_processor::own_key_equivocation();
        let (timer_halted, halt_at, halt_durable) = {
            let state = self.timer.lock().unpoison();
            match &*state {
                TimerState::Running { durable } => (false, None, *durable),
                TimerState::Halted { record, durable } => {
                    (true, record.as_ref().map(|r| r.at_ms), *durable)
                }
            }
        };
        ProposerHealth {
            consecutive_self_validation_failures: self.failures.load(Ordering::Relaxed),
            self_validation_refusal: self.self_validation_refusal.snapshot(),
            pool_quarantined: self.self_validation_refusal.quarantined(),
            self_replay_fault_halted: self.self_validation_refusal.self_replay_halted(),
            self_replay_fault_reason: self.self_validation_refusal.self_replay_halt_reason(),
            divergence_halt: self.divergence_halt_status(),
            key_equivocation_halted: key_equivocation.is_some(),
            key_equivocation_reason: key_equivocation,
            autopropose_timer_halted: timer_halted,
            autopropose_halt: HaltStatus {
                at: halt_at,
                episodes: self.timer_halt_episodes.load(Ordering::Relaxed),
                durable: halt_durable,
            },
            autopropose_tap_suppressed: self.tap_suppressed_halted.load(Ordering::Relaxed),
            stale_snapshot_self_equivocations: self
                .stale_snapshot_equivocations
                .load(Ordering::Relaxed),
        }
    }
}

impl crate::engine::reset::SelfReplayResume for ProposeHealth {
    fn resume(&self) {
        self.resume_self_replay_after_reset();
    }
}

/// The merge and finality observations a node can report, in the [`ProposerHealth`] shape.
///
/// **Why this is a surface at all.** The finality-stall *reason* and the merge's report both reached the
/// **log** and nothing else: a node that had stopped advancing said so only to whoever was reading
/// stderr, and the incident that started the failure-mode audit produced no counter and no line
/// anywhere. These are the values the status surface carries (C249's F-U10-01 and F-U4-02); the statics
/// that back them live beside their writers in `crate::interpreter_util`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FinalityHealth {
    /// The gate's verdict on the **last block validated**, rendered — `None` when that derivation
    /// advanced. **Not** a health verdict, and not an alarm: on a producing chain this is usually
    /// `Some(..)` while the chain is perfectly healthy, because a block justifies only the messages
    /// that existed when it was built (#318). Read [`stall_sustained`](Self::stall_sustained) for the
    /// distinction.
    pub stall_reason: Option<String>,
    /// **Whether the derivation has been refused long enough to be stalled** — a run of refusals
    /// reaching twice the partition, so it has outlasted a round. This is the state to alarm on; the
    /// reason beside it is the diagnosis for whichever state the node is in.
    pub stall_sustained: bool,
    /// How many times this process has **entered** a stall — the sustained state above, monotone — so a
    /// reader can tell "stalled now" from "stalled and recovered" without watching.
    pub stall_episodes: u64,
    /// Merges whose report was not quiet: a dropped chain, or an invariant violation (#280). The log
    /// carries the detail; this is the number the live incident would have moved.
    pub non_quiet_merge_reports: u64,
    /// **How many blocks this node has given up on** (C249's R3 gap): a `Divergence` record whose
    /// revalidation budget is spent and which still fails, so the node refuses it and its descendants
    /// for the process lifetime. Nothing acts on this yet — it is the denominator a reset would be
    /// reviewed against, shipped dark.
    pub unrestorable_records: u64,
    /// …and *which* block, as `<hash> (seq <n>)` — the count says it happened, this says where.
    pub unrestorable_block: Option<String>,
    /// **Whether the three counters above are the shard's** (W-N10-02): `true` when they were seeded
    /// from (or written to) the shard's record, `false` when the store could not be reached — in which
    /// case they are this process's and the surface says so rather than letting a restart read as a
    /// shard that never stalled.
    pub counters_durable: bool,
}

/// The LFS sync task's own state, in the [`FinalityHealth`] shape — what `GET /api/v1/status` carries
/// under `sync`.
///
/// **Why a surface at all.** A node stuck in `NodeSyncing` was invisible: the retries logged to
/// stderr and nothing else moved, and the status API carried no trace of it, so a probe could not
/// tell a node that was syncing from one that was fine. The measured incident
/// (`spec/audit/evidence/n-anchor-drill/c268-joiner-page-walk-loop.txt`) was joiners answering the
/// status API at height 0 for ten minutes with no way to see why. The statics that back this live
/// beside their writer in [`crate::engine::node_syncing`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SyncHealth {
    /// Attempts the sync task has **started**.
    pub attempts: u32,
    /// The last named failure's message, verbatim. `None` while the attempt now running has not
    /// failed.
    pub last_failure: Option<String>,
}

/// **One member shard's health**, as the per-shard map carries it (W-N10-04): the shard's proposer
/// (including its autopropose halt) and its finality observations, together, because a consumer
/// reading one shard's health wants both and two maps for two facts is two lookups that can disagree.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ShardHealthEntry {
    pub proposer: ProposerHealth,
    pub finality: FinalityHealth,
}

/// **A deploy refusal that is a bound, not a malformed request** (Law 86a). The pool's count/byte
/// bounds, a deployer's share and the per-deployer rate are all "come back", not "your request is
/// wrong"; the HTTP and gRPC surfaces must say so with 429/`RESOURCE_EXHAUSTED` and a `Retry-After`,
/// never with a 400. The vocabulary and its exact classification live in `casper/src/pool.rs`; this
/// is the one place the two surfaces agree on the answer.
pub fn deploy_refusal_is_bounded(message: &str) -> bool {
    crate::pool::classify(message).is_some_and(crate::pool::PoolError::is_bounded)
}

/// **The deploy pool's capacity**, as the public status surface reads it (Law 86a).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeployPoolStats {
    pub deploys: usize,
    pub max_deploys: usize,
    pub bytes: usize,
    pub max_bytes: usize,
}

impl DeployPoolStats {
    /// Room under both the count and the term-byte bound. Per-deployer shares and the rate limiter
    /// are submitter bounds, not pool capacity; a node with room may still refuse one deployer.
    pub fn has_room(&self) -> bool {
        self.deploys < self.max_deploys && self.bytes < self.max_bytes
    }
}

impl Default for DeployPoolStats {
    fn default() -> Self {
        DeployPoolStats {
            deploys: 0,
            max_deploys: usize::MAX,
            bytes: 0,
            max_bytes: usize::MAX,
        }
    }
}

/// The block API (port of `BlockApi[F]`). Implementations read from the block store/DAG and drive
/// propose via the runtime.
#[async_trait]
pub trait BlockApi: Send + Sync {
    async fn status(&self) -> Status;

    /// **This shard's genesis identity** (D-1). A deploy signature is verified in it; a surface
    /// that cannot state it must refuse rather than verify unbound. The default refuses.
    async fn chain_domain(&self) -> ApiErr<ChainDomain> {
        Err("this surface holds no chain domain".to_string())
    }

    async fn deploy(&self, deploy: &SignedDeployData) -> ApiErr<String>;

    async fn deploy_status(&self, deploy_id: &DeployId) -> ApiErr<DeployExecStatus>;

    /// **The block whose `rejected_deploys` ledger names this deploy**, when a rejection index is
    /// attached. Issue #803: settlement must read this before confirming a finalized inclusion block.
    /// The default refuses so a backend without the index cannot look like "not rejected".
    async fn deploy_rejection(&self, _deploy_id: &DeployId) -> ApiErr<Option<LightBlockInfo>> {
        Err("this surface holds no rejected-deploy index".to_string())
    }

    /// The currently-pooled (not-yet-included) deploys.
    async fn pooled_deploys(&self) -> ApiErr<Vec<SignedDeployData>>;

    /// **The pool's capacity, for the public `acceptsDeploys` answer** (Law 86a). Admission is the
    /// pool's decision, so the status surface reads the pool's own bounds rather than the advisory
    /// resource word. The default is unbounded for stubs that model an API, not a pool.
    async fn deploy_pool_stats(&self) -> ApiErr<DeployPoolStats> {
        Ok(DeployPoolStats::default())
    }

    /// **The four durable-state surfaces the census owed** (D26-02/13/14/15, F-U26-01, #658). The
    /// default is the "nothing attached" answer, and each status carries that as an `error` rather
    /// than as an empty reading, so a stub cannot look like a healthy store.
    async fn durable_state_surfaces(&self) -> DurableStateSurfaces {
        DurableStateSurfaces {
            own_sequence_record: OwnSequenceRecordStatus {
                error: Some("this API has no DAG to read the own-sequence record from".to_string()),
                ..OwnSequenceRecordStatus::default()
            },
            equivocation_evidence: EquivocationEvidenceStatus {
                error: Some("this API has no DAG to read equivocation evidence from".to_string()),
                ..EquivocationEvidenceStatus::default()
            },
            rspace_root: RspaceRootStatus {
                error: Some("this API has no RSpace to read the committed root from".to_string()),
                ..RspaceRootStatus::default()
            },
            gateway_txn: GatewayTxnStatus {
                error: Some("this API has no gateway ledger attached".to_string()),
                ..GatewayTxnStatus::default()
            },
        }
    }

    /// Attach the node-level gateway coordinator ledger, which is opened after the per-shard APIs
    /// exist. The default is a no-op for stubs and test doubles.
    fn attach_gateway_ledger(&self, _ledger: Arc<TxnLedger>) {}

    /// The node's block-creation mode + deploy-gating capabilities.
    async fn capabilities(&self) -> Capabilities;

    /// #157: the shard's proposer health — the consecutive self-validation failure count and whether
    /// the autopropose timer has stopped.
    ///
    /// **The default is for stubs**, which model an API surface rather than a proposer and have no
    /// failing proposer to report; a reader must not take it as "observed healthy". The one
    /// implementation that matters is `BlockApiImpl`'s, which reads the live cell the proposer writes.
    async fn proposer_health(&self) -> ProposerHealth {
        ProposerHealth::default()
    }

    /// C249's F-U10-01: the merge's and finality's observations, **of this implementation's primary
    /// shard**. Every shard's reading is [`health_by_shard`](Self::health_by_shard).
    ///
    /// **A required method now, and the change is the finding.** It used to default to reading seven
    /// process-global statics, with a deliberate argument that a stub "reports the truth rather than a
    /// polite zero". The statics were the defect: a refusal in one shard appeared in every shard's
    /// health (W-N10-03), and a restart zeroed counters the shard's own history had moved (W-N10-02).
    /// With one cell per shard there is no process-wide reading left for a default to return, and a
    /// defaulted method is the #352 defect — a wrapper that does not forward it silently answers the
    /// old thing. So it is required, and a stub's honest answer is `FinalityHealth::default()`, which
    /// this trait's docs say is "nothing observed" and never "observed healthy".
    async fn finality_health(&self) -> FinalityHealth;

    /// **Every member shard's proposer-and-finality health, keyed by shard id** (W-N10-04).
    ///
    /// A node's `proposer_health` and `finality_health` are its **primary's**; a shard whose timer has
    /// halted off the primary was invisible before this. The map is **total over the node's members** —
    /// a partial map beside the total flat fields is a trap for a consumer that zips them — and the
    /// router builds it by merging its members, so a wrapper that failed to forward it would be a
    /// compile error rather than a silent omission.
    async fn health_by_shard(&self) -> BTreeMap<String, ShardHealthEntry>;

    /// Law 69's other half: the LFS sync task's own state — how many attempts it has started and why
    /// the last one failed. **`None` is a reading too**: it means the task has returned, which covers
    /// a restored state *and* a node that never had to sync. It does not mean "the last sync
    /// succeeded", and a surface that reported `Some(default)` here would say exactly that.
    ///
    /// **The default reads this process's own static rather than returning `None` unconditionally**,
    /// for the reason [`finality_health`](Self::finality_health) gives: the value is process-wide state
    /// the sync task writes, so reading it is correct for every implementation and a stub reports the
    /// truth rather than a polite absence.
    async fn sync_health(&self) -> Option<SyncHealth> {
        crate::engine::node_syncing::sync_state().map(|state| SyncHealth {
            attempts: state.attempts(),
            last_failure: state.last_failure().map(str::to_string),
        })
    }

    async fn create_block(&self, is_async: bool) -> ApiErr<String>;

    async fn get_propose_result(&self) -> ApiErr<String>;

    /// [`Self::get_listening_name_data_response`], **without the finality floor** — for reading the
    /// reply channel of a deploy this node submitted itself.
    ///
    /// The floor is a rule about what a *caller* may read: a block above the last finalised one may
    /// yet be rolled back, so a value read out of it is a value from a chain that does not exist yet
    /// (W-N3-04). The OCapN bridge is not that caller. It waits on the reply channel of a deploy it
    /// has just had included, and the value it is waiting for is in a block **this node produced** —
    /// which, on a chain whose finality lags and on every single-validator fixture, where finality
    /// never advances past genesis at all, is above the floor by construction. Waiting for that block
    /// to finalise before answering would make the bridge unable to answer, which is a worse failure
    /// than the one the floor prevents, and it is measured: the three multi-delivery OCapN
    /// integration tests fail on the floored read and pass on this one.
    ///
    /// **Required rather than defaulted, and that is the fix rather than the ceremony.** A default
    /// that forwarded to the floored read did exactly the wrong thing for the one implementation that
    /// mattered — `ShardRoutingBlockApi` routes each call to the shard that owns the data, and a
    /// wrapper that does not forward this one silently answers with the floored read, so the bridge
    /// went back to timing out on chains whose finality lags. Measured: the three multi-delivery OCapN
    /// integration tests fail with the default and pass with the forwarding. An implementation that
    /// does not say what its unfinalised view is now does not compile.
    /// **Clear an autopropose halt and let this shard produce again** (W-N10-01, F-U10-02) — the one
    /// way out of a halt that is now durable, reached by `POST /api/v1/autopropose/resume`.
    ///
    /// **Required rather than defaulted**, for the reason `get_unfinalised_name_data_response` records:
    /// a default would let a wrapper answer this for one shard and silently do nothing for the rest,
    /// which is the same defect as the halt itself — a surface that says one thing and a node that does
    /// another. An implementation that does not say what it clears does not compile.
    /// `acknowledge_divergence` names the refused block when a divergence halt stands (F-U26-02,
    /// #658); it is ignored when none does. A divergence halt has no automatic exit, so a resume
    /// without the matching block hash is refused.
    async fn clear_autopropose_halt(
        &self,
        acknowledge_divergence: Option<&str>,
    ) -> Result<(), String>;

    async fn get_unfinalised_name_data_response(
        &self,
        depth: i32,
        listening_name: &Par,
    ) -> ApiErr<(Vec<DataWithBlockInfo>, i32)>;

    async fn get_listening_name_data_response(
        &self,
        depth: i32,
        listening_name: &Par,
    ) -> ApiErr<(Vec<DataWithBlockInfo>, i32)>;

    async fn get_listening_name_continuation_response(
        &self,
        depth: i32,
        listening_names: &[Par],
    ) -> ApiErr<(Vec<ContinuationsWithBlockInfo>, i32)>;

    async fn get_blocks_by_heights(
        &self,
        start_block_number: i64,
        end_block_number: i64,
    ) -> ApiErr<Vec<LightBlockInfo>>;

    async fn visualize_dag(
        &self,
        depth: i32,
        start_block_number: i32,
        show_justification_lines: bool,
    ) -> ApiErr<Vec<String>>;

    async fn machine_verifiable_dag(&self, depth: i32) -> ApiErr<String>;

    async fn get_blocks(&self, depth: i32) -> ApiErr<Vec<LightBlockInfo>>;

    async fn find_deploy(&self, id: &DeployId) -> ApiErr<LightBlockInfo>;

    /// Whether the key whose `blake2b256` hash is `deployer_hash` has signed a deploy in a block (the
    /// deployer index). The default refuses: a surface without the index cannot say a key is unseen.
    async fn find_deployer(&self, _deployer_hash: &[u8]) -> ApiErr<DeployerInfo> {
        Err("this node keeps no deployer index".to_string())
    }

    async fn get_block(&self, hash: &str) -> ApiErr<BlockInfo>;

    /// **The block's header commitment** — hash, height and the pre/post/fringe state roots. A
    /// body does not carry the fringe state root, so a validation-window audit reads it here. The
    /// default refuses: a surface with no DAG cannot answer for one.
    async fn header_commitment(
        &self,
        _hash: &str,
    ) -> ApiErr<rchain_models::casper::protocol::deploy_service::HeaderCommitment> {
        Err("this surface serves no block header commitment".to_string())
    }

    async fn bond_status(&self, public_key: &[u8]) -> ApiErr<bool>;

    /// The reply *and where it was read from*: a bare `Vec<Par>` cannot say whether the term
    /// produced nothing or replied on a channel the node does not read (AUDIT C38).
    async fn exploratory_deploy(
        &self,
        term: &str,
        block_hash: Option<&str>,
        use_pre_state_hash: bool,
    ) -> ApiErr<(CapturedReply, LightBlockInfo)>;

    async fn get_data_at_par(
        &self,
        par: &Par,
        block_hash: &str,
        use_pre_state_hash: bool,
    ) -> ApiErr<(Vec<Par>, LightBlockInfo)>;

    async fn last_finalized_block(&self) -> ApiErr<BlockInfo>;

    /// **The preimage of a block's hash, so a client can verify what it was given** (AUDIT C261's
    /// missing artefact). `get_block` answers with a summary a client cannot recompute the hash of;
    /// this answers with the bytes the hash *is* taken over. Default refuses, so a surface that has no
    /// block store need not implement it.
    async fn get_raw_block(&self, _hash: &str) -> ApiErr<RawBlock> {
        Err("this surface serves no raw block".to_string())
    }

    /// **The node's own finalised block, signed by its validator key** — the artefact that makes a
    /// finality claim attributable to a bonded validator rather than a node-local assertion. Default
    /// refuses: a surface with no validator identity cannot attest for anyone.
    async fn finality_attestation(&self, _nonce: &str) -> ApiErr<FinalityAttestation> {
        Err("this surface holds no validator identity to attest with".to_string())
    }

    /// **The node's current checkpoint** (sync/verification separation): the finalized anchor, its
    /// post-state, the fringe, the parent digest and the epoch. Default refuses.
    async fn current_checkpoint(&self) -> ApiErr<Checkpoint> {
        Err("this surface serves no checkpoint".to_string())
    }

    /// **The certificate a joiner accepts** — the checkpoint plus the attestations this node holds
    /// for exactly that digest. `digest` names a stored certificate; `None` serves the certificate
    /// for the node's current checkpoint (or, before a quorum has been collected, the statement with
    /// whatever attestations it has and no more). Default refuses.
    /// **The lowest height whose body this node holds** (sync/verification separation). `0` is
    /// full history; a checkpoint joiner reports its backfill frontier here. Default `0` is the
    /// honest answer for a surface with no history tier.
    async fn history_floor(&self) -> i64 {
        0
    }

    async fn checkpoint_certificate(&self, _digest: Option<&str>) -> ApiErr<CheckpointCertificate> {
        Err("this surface holds no checkpoint certificate".to_string())
    }

    /// **The certificate this node holds for an anchor block** (hex block hash). A validator that
    /// restarts behind its peers asks for the certificate that anchors its own accepted fringe;
    /// the caller names the anchor, so the peer serves a stored certificate rather than choosing
    /// one. Default refuses.
    async fn checkpoint_certificate_at_anchor(
        &self,
        _anchor: &str,
    ) -> ApiErr<CheckpointCertificate> {
        Err("this surface holds no checkpoint certificate by anchor".to_string())
    }

    /// **Verify a certificate with this node's own verifier.** The digest is recomputed, every
    /// signature over it is checked against the signer's bonded stake, and the strict quorum rule is
    /// applied. A refusal is an error; a success names the stake that signed. Default refuses.
    async fn verify_checkpoint_certificate(
        &self,
        _certificate: &CheckpointCertificate,
    ) -> ApiErr<VerifiedCertificate> {
        Err("this surface cannot verify checkpoint certificates".to_string())
    }

    /// **This node's signature over its current checkpoint digest.** Default refuses, and the
    /// implementation signs only its own current checkpoint — never a caller-chosen digest, which
    /// would be a signing oracle.
    async fn checkpoint_attestation(&self) -> ApiErr<CheckpointAttestation> {
        Err("this surface holds no validator identity to attest with".to_string())
    }

    /// **The checkpoint surfaces with an explicit shard selector.** A single-shard surface ignores
    /// the selector and behaves exactly as the unqualified method; a multi-shard router uses it to
    /// reach the named member instead of silently answering with the primary's statement. The
    /// default ignores the selector so every existing implementation keeps its old behaviour.
    async fn current_checkpoint_for(&self, _shard: Option<&str>) -> ApiErr<Checkpoint> {
        self.current_checkpoint().await
    }

    async fn checkpoint_certificate_for(
        &self,
        _shard: Option<&str>,
        digest: Option<&str>,
    ) -> ApiErr<CheckpointCertificate> {
        self.checkpoint_certificate(digest).await
    }

    async fn checkpoint_certificate_at_anchor_for(
        &self,
        _shard: Option<&str>,
        anchor: &str,
    ) -> ApiErr<CheckpointCertificate> {
        self.checkpoint_certificate_at_anchor(anchor).await
    }

    async fn checkpoint_attestation_for(
        &self,
        _shard: Option<&str>,
    ) -> ApiErr<CheckpointAttestation> {
        self.checkpoint_attestation().await
    }

    async fn is_finalized(&self, hash: &str) -> ApiErr<bool>;

    async fn get_latest_message(&self) -> ApiErr<BlockMetadata>;
}

/// Build a bond info (port of `bondToBondInfo`).
pub fn bond_to_bond_info(bond: (&Validator, NonNegI64)) -> BondInfo {
    BondInfo {
        validator: base16::encode(bond.0.as_bytes()),
        stake: i64::from(bond.1),
    }
}

/// Build the full block info (port of `getFullBlockInfo`).
pub fn get_full_block_info(block: &BlockMessage) -> BlockInfo {
    construct_block_info(block)
}

/// Build the light block info (port of `getLightBlockInfo`).
pub fn get_light_block_info(block: &BlockMessage) -> LightBlockInfo {
    construct_light_block_info(block)
}

fn construct_block_info(block: &BlockMessage) -> BlockInfo {
    let light_block_info = construct_light_block_info(block);
    let deploys = block
        .state
        .deploys
        .iter()
        .map(|d| d.to_deploy_info())
        .collect();
    BlockInfo {
        block_info: light_block_info,
        deploys,
    }
}

fn construct_light_block_info(block: &BlockMessage) -> LightBlockInfo {
    LightBlockInfo {
        version: block.version,
        shard_id: block.shard_id.clone(),
        block_hash: base16::encode(block.block_hash.as_bytes()),
        block_number: i64::from(block.block_number),
        sender: base16::encode(block.sender.as_bytes()),
        seq_num: i64::from(block.seq_num),
        pre_state_hash: base16::encode(block.pre_state_hash.as_bytes()),
        post_state_hash: base16::encode(block.post_state_hash.as_bytes()),
        justifications: block
            .justifications
            .iter()
            .map(|h| base16::encode(h.as_bytes()))
            .collect(),
        bonds: block
            .bonds
            .iter()
            .map(|(v, s)| bond_to_bond_info((v, *s)))
            .collect(),
        sig_algorithm: block.sig_algorithm.clone(),
        sig: base16::encode(&block.sig),
        block_size: block.to_bytes().len().to_string(),
        deploy_count: block.state.deploys.len() as i32,
        rejected_deploys: block
            .rejected_deploys
            .iter()
            .map(|d| base16::encode(d))
            .collect(),
        timestamp: block.timestamp,
    }
}

#[cfg(test)]
mod tests {
    /// **The self-replay latch is read by every gate and cleared by the same resume as the timer
    /// halt** (#564). The latch is the state the incident lacked: a node-level replay fault that
    /// stops proposing and attesting instead of retrying the unchanged input.
    #[test]
    fn a_self_replay_halt_is_read_by_the_gates_and_cleared_by_the_resume() {
        let health = ProposeHealth::new();
        assert!(!health.self_replay_halted());
        health
            .self_validation_refusal()
            .set_self_replay_halted("the attestation fallback also failed");
        assert!(health.self_replay_halted());
        assert_eq!(
            health.self_replay_halt_reason().as_deref(),
            Some("the attestation fallback also failed")
        );
        assert!(
            health.snapshot().self_replay_fault_halted,
            "the operator snapshot carries the latch"
        );
        health.clear_halt();
        assert!(
            !health.self_replay_halted(),
            "the operator resume is the one way out, and it clears this latch too"
        );
        assert!(health.self_replay_halt_reason().is_none());
    }

    /// **The automatic post-catch-up resume is narrow** (#564, F-U23-11): it clears the self-replay
    /// latch and wakes the parked timer, but keeps the refused-body evidence and an independent
    /// autopropose timer halt. The operator's `clear_halt` remains the full clear.
    #[tokio::test]
    async fn a_self_replay_resume_clears_the_latch_and_keeps_the_evidence() {
        let health = ProposeHealth::new();
        health.self_validation_refusal().note_self_replay(
            "replay-cost-mismatch",
            1115,
            3,
            Some((5576, 5302)),
            vec!["ab".to_string()],
            1,
            1,
            true,
            Some(true),
            None,
            true,
            42,
        );
        health
            .self_validation_refusal()
            .note_self_replay_reset(true, Some("cd".to_string()));
        health
            .self_validation_refusal()
            .set_self_replay_halted("the attestation fallback also failed");
        health.note_timer_halted();

        let wake = health.resumed();
        let waiting = wake.notified();
        health.resume_self_replay_after_reset();
        tokio::time::timeout(std::time::Duration::from_secs(1), waiting)
            .await
            .expect("the parked timer is woken");

        assert!(!health.self_replay_halted());
        let refusal = health
            .snapshot()
            .self_validation_refusal
            .expect("the refused-body evidence survives the resume");
        assert!(refusal.refused_body_available);
        assert_eq!(refusal.refused_body_len, 42);
        assert!(refusal.reset_attempted);
        assert_eq!(refusal.reset_anchor.as_deref(), Some("cd"));
        assert!(
            health.snapshot().autopropose_timer_halted,
            "an independent timer halt is not cleared by the self-replay resume"
        );
    }

    use super::*;
    use rchain_models::block_hash::BlockHash;
    use rchain_models::casper::protocol::casper_message::RholangState;
    use std::collections::{BTreeMap, BTreeSet};

    fn block() -> BlockMessage {
        BlockMessage {
            version: 1,
            shard_id: "root".to_string(),
            block_hash: BlockHash::new([1u8; 32]),
            block_number: 5.try_into().unwrap(),
            sender: Validator::new([2u8; 65]),
            seq_num: 3.try_into().unwrap(),
            pre_state_hash: rchain_models::block::state_hash::StateHash::new([0xab; 32]),
            post_state_hash: rchain_models::block::state_hash::StateHash::new([0xcd; 32]),
            justifications: vec![BlockHash::new([9u8; 32])],
            bonds: BTreeMap::from([(Validator::new([2u8; 65]), 100.try_into().unwrap())]),
            rejected_deploys: BTreeSet::new(),
            rejected_blocks: BTreeSet::new(),
            rejected_senders: BTreeSet::new(),
            state: RholangState::default(),
            sig_algorithm: "secp256k1".to_string(),
            sig: vec![0xee],
            timestamp: 1_700_000_000_000,
        }
    }

    #[test]
    fn light_block_info_renders_hashes_as_hex() {
        let info = get_light_block_info(&block());
        assert_eq!(info.block_number, 5);
        assert_eq!(info.seq_num, 3);
        assert_eq!(info.deploy_count, 0);
        assert_eq!(info.bonds.len(), 1);
        assert_eq!(info.bonds[0].stake, 100);
        assert!(info.block_hash.starts_with("0101"));
        // The new block format's informational timestamp is exposed to clients.
        assert_eq!(info.timestamp, 1_700_000_000_000);
    }

    #[test]
    fn full_block_info_carries_deploys() {
        let info = get_full_block_info(&block());
        assert_eq!(info.block_info.block_number, 5);
        assert!(info.deploys.is_empty());
    }

    /// **The witness #157 is about, at the seam where its two halves meet.**
    ///
    /// The value the API reads is the cell the proposer writes — not a copy taken at setup, which
    /// would read zero for ever — and the two halves of the snapshot keep their distinct semantics: the
    /// count is *consecutive* (a success clears it), while the halt is *sticky* (the timer really has
    /// stopped, and a later success is exactly the case where a reader must not conclude the node is
    /// healthy).
    #[test]
    fn propose_health_is_the_live_cell_and_the_halt_outlives_a_success() {
        let health = ProposeHealth::new();
        assert_eq!(health.snapshot(), ProposerHealth::default());

        // The proposer's handle and the reader's view are the same cell.
        let proposer_handle = health.failures();
        proposer_handle.fetch_add(1, Ordering::Relaxed);
        proposer_handle.fetch_add(1, Ordering::Relaxed);
        assert_eq!(health.snapshot().consecutive_self_validation_failures, 2);
        assert!(!health.snapshot().autopropose_timer_halted);

        health.note_timer_halted();
        // The node recovers and proposes: the count clears, the halt does not.
        proposer_handle.store(0, Ordering::Relaxed);
        let snap = health.snapshot();
        assert_eq!(snap.consecutive_self_validation_failures, 0);
        assert!(
            snap.autopropose_timer_halted,
            "a success clears the count, not the halt"
        );
        assert_eq!(snap.autopropose_halt.episodes, 1, "one halt is one episode");
        assert!(
            snap.autopropose_halt.at.is_some(),
            "a halt on record names when it happened"
        );
        assert!(
            !snap.autopropose_halt.durable,
            "the write has not returned yet, so the record is not yet durable"
        );
        assert_eq!(snap.autopropose_tap_suppressed, 0);
        assert_eq!(snap.stale_snapshot_self_equivocations, 0);
    }

    /// #485: the refusal sink is the live cell the proposer writes. The success that clears the
    /// counter clears it; so does the operator's resume, which is the one way out of a halt.
    #[test]
    fn the_self_validation_refusal_is_the_live_cell_and_clear_halt_clears_it() {
        let health = ProposeHealth::new();
        let sink = health.self_validation_refusal();
        assert!(health.snapshot().self_validation_refusal.is_none());

        sink.note("justification-regression", 3122, 3122);
        let snap = health
            .snapshot()
            .self_validation_refusal
            .expect("the record is visible to the reader");
        assert_eq!(snap.code, "justification-regression");
        assert_eq!(snap.block_number, 3122);
        assert_eq!(snap.seq_num, 3122);

        health.note_timer_halted();
        health.clear_halt();
        assert!(
            health.snapshot().self_validation_refusal.is_none(),
            "the resume clears the reason with the counter"
        );
        assert_eq!(health.snapshot().consecutive_self_validation_failures, 0);

        sink.note("invalid-deploy-signature", 7, 9);
        sink.clear();
        assert!(
            health.snapshot().self_validation_refusal.is_none(),
            "the success path's clear reaches the same cell"
        );
    }

    /// #564: a self-replay refusal carries the variant's payload and the bounded-retry state; a
    /// counted refusal keeps the old shape with explicit empty values, so the wire shape is stable.
    #[test]
    fn a_self_replay_refusal_carries_the_cost_pair_ids_and_attempts() {
        let health = ProposeHealth::new();
        let sink = health.self_validation_refusal();

        sink.note_self_replay(
            "replay-cost-mismatch",
            1115,
            4,
            Some((5576, 5302)),
            vec!["aa".to_string()],
            3,
            5,
            true,
            Some(true),
            Some("deadbeef".to_string()),
            true,
            4096,
        );
        sink.set_quarantined(5);
        let snap = health.snapshot();
        let refusal = snap
            .self_validation_refusal
            .expect("the self-replay refusal is recorded");
        assert_eq!(refusal.code, "replay-cost-mismatch");
        assert_eq!(refusal.initial_cost, Some(5576));
        assert_eq!(refusal.replay_cost, Some(5302));
        assert_eq!(refusal.deploy_ids, vec!["aa".to_string()]);
        assert_eq!(refusal.deploy_count, 3);
        assert_eq!(refusal.attempts, 5);
        assert!(refusal.excluded);
        assert_eq!(refusal.state_hash_matched, Some(true));
        assert_eq!(refusal.replayed_state_hash.as_deref(), Some("deadbeef"));
        assert_eq!(snap.pool_quarantined, 5);

        sink.note("justification-regression", 3122, 3122);
        let counted = health
            .snapshot()
            .self_validation_refusal
            .expect("the counted refusal is recorded");
        assert_eq!(counted.initial_cost, None);
        assert_eq!(counted.replay_cost, None);
        assert!(counted.deploy_ids.is_empty());
        assert_eq!(counted.deploy_count, 0);
        assert_eq!(counted.attempts, 1);
        assert!(!counted.excluded);
        assert_eq!(counted.state_hash_matched, None);
        assert_eq!(counted.replayed_state_hash, None);
    }

    /// **The count is of halts, not of calls** (W-N10-01).
    ///
    /// A second `note_timer_halted` in the same process — a timer that stops twice, or a caller that
    /// records the same halt twice — must not move it. Falsified by dropping the `swap` guard and
    /// storing unconditionally, under which the count is 2 and this says so.
    ///
    /// **This test does not assert anything about a restart, and the first version of this comment
    /// claimed it did.** `autopropose_timer_halted`'s real ambiguity — a restarted node reporting
    /// `false`, indistinguishable from one that never halted — was untouched by the in-memory counter
    /// this test exercises. That case is F-U10-02, and it is answered one level up: the durable record
    /// and the boot seed (see [`ProposeHealth::seed_halt`] and
    /// `casper/tests/reset.rs::a_halt_written_before_the_restart_is_read_at_the_next_boot`). The
    /// in-process count here still counts *transitions*, which is correct whether the seed came from
    /// the store or from zero.
    #[test]
    fn a_second_halt_in_one_process_is_not_a_second_episode() {
        let health = ProposeHealth::new();
        assert_eq!(health.snapshot().autopropose_halt.episodes, 0);

        health.note_timer_halted();
        assert_eq!(
            health.snapshot().autopropose_halt.episodes,
            1,
            "the first halt is an episode"
        );
        health.note_timer_halted();
        health.note_timer_halted();
        assert_eq!(
            health.snapshot().autopropose_halt.episodes,
            1,
            "and further notes of the *same* halt are not: the episode is the transition, not the call"
        );

        // The tap's own count is separate and monotone, so "the halt cost this many proposals" is a
        // fact beside "the halt happened once" (W-N4-08).
        health
            .tap_suppressed_halted()
            .fetch_add(3, Ordering::Relaxed);
        assert_eq!(health.snapshot().autopropose_tap_suppressed, 3);
    }
}
