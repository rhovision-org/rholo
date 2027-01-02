//! Casper merge index data structures (Law 17: merge determinism).
//!
//! Ports the pure data types, conflict/dependency relations, and the effectful constructors
//! (`DeployChainIndex.apply`, `BlockIndex.apply`, `MergeScope.merge`) from `casper/.../merging/`.

use rchain_shared::lock::Unpoison;
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex, OnceLock};

use rchain_block_storage::block_store::BlockStore;
use rchain_block_storage::dag::dag_storage::BlockDagStorage;
use rchain_block_storage::dag::finalizer::Message;
use rchain_block_storage::dag::finalizer::NoAdvance;
use rchain_block_storage::dag::message_map;
use rchain_crypto::hash::blake2b256_hash::Blake2b256Hash;
use rchain_crypto::public_key::PublicKey;
use rchain_models::block_hash::BlockHash;
use rchain_models::block_metadata::BlockMetadata;
use rchain_models::casper::protocol::casper_message::{
    BlockMessage, Event, ProcessedDeploy, ProcessedSystemDeploy, SystemDeployData,
};
use rchain_models::runtime::{BindPattern, ListParWithRandom, TaggedContinuation};
use rchain_models::sorted::SortedProc;
use rchain_models::validator::Validator;
use rchain_rholang::merging::SidecarRecord;
use rchain_rholang::merging::{calculate_number_channel_merge, read_mergeable_values};
use rchain_rholang::native_state::{
    fee_split, pos_vault_key, pos_vault_put_action, vault_key, vault_put_action, NativeSystemState,
};
use rchain_rholang::storage::RhoHistoryRepository;
use rchain_rholang::system_processes::BlockData;
use rchain_rholang::util::rev_address::RevAddress;
use rchain_rspace::history::history_repository::HistoryRepository;
use rchain_rspace::hot_store_trie_action::HotStoreTrieAction;
use rchain_rspace::merger::event_log_index::{EventLogIndex, NumberChannelsDiff};
use rchain_rspace::merger::event_log_merging_logic::{are_conflicting, depends, produces_created};
use rchain_rspace::merger::state_change::StateChange;
use rchain_rspace::merger::state_change_merger::compute_trie_actions;
use rchain_rspace::native_store::{BlockNativeEffects, InMemNativeStore, NativeStoreAction};
use rchain_rspace::trace::event::{Event as REvent, Produce};
use rchain_sdk::dag::merging::{
    compute_dependency_map, compute_greedy_non_intersecting_branches,
    compute_relation_map_for_merge_set, resolve_conflict_set_with_census, SearchBudget,
    SearchCensus,
};
use rchain_shared::refined::{BlockHeight, NonNegI64};
use rchain_shared::serialize::Serialize;

use crate::block_random_seed::BlockRandomSeed;
use crate::event_converter::to_rspace_event;
use crate::interpreter_util::is_genesis_pre_state;
use crate::runtime_manager::RuntimeManager;

/// **The merge search's real input, which nothing observed (#117).**
///
/// `compute_rejection_options` (`sdk/src/dag/merging.rs`) expands one state per nonempty subset of the
/// conflict set that induces an acyclic subgraph of the conflict relation, and its cost is exponential
/// in how many chains can be accepted together. That much is now a pinned, deterministic fact. What was
/// *not* pinned — and what the defect was argued about with instead — is the shape the running node
/// actually hands it: how wide a merge scope gets and how dense its conflicts are. These accumulate
/// that, so the answer is read off a running node rather than assumed.
///
/// Atomics rather than a return value because `MergeScope::merge` is async and has no log handle; its
/// callers do, and they read this. Every value is a monotone maximum or a count, so a lost race can
/// only under-report, never invent.
///
/// **An instrument for #117: remove it with the fix.**
pub mod search_census {
    use super::SearchCensus;
    use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

    /// Merges that ran a conflict search.
    pub static MERGES: AtomicU64 = AtomicU64::new(0);
    /// Widest conflict set seen (chains in one merge scope's conflict search).
    pub static MAX_KEYS: AtomicUsize = AtomicUsize::new(0);
    /// Densest conflict map seen (`(key, conflict)` pairs).
    pub static MAX_CONFLICTS: AtomicUsize = AtomicUsize::new(0);
    /// Most asymmetric pairs seen in one conflict map — `0` everywhere means the exact
    /// output-sensitive rewrite is the symmetric (maximal-independent-set) case.
    pub static MAX_ASYMMETRIC: AtomicUsize = AtomicUsize::new(0);
    /// Most states the search ever expanded on one merge.
    pub static MAX_EXPANDED: AtomicUsize = AtomicUsize::new(0);

    /// **The distributions, which the maxima above cannot give.** A maximum answers "how bad was the
    /// worst merge"; a bound on this class needs "how *often* is a scope wide, and how often is a merge
    /// expensive", because that is what a threshold is chosen from and what a price is set against
    /// (C182, #127's change record, Stage 1).
    ///
    /// **Two of them, because the first run showed width is not the cost.** The quiet devnet reached 43
    /// chains and 899,236 states while the census run's storm reached 1,663,395 at 35 chains — so the
    /// conflict *density* moves the cost more than the width does, and a threshold keyed on width alone
    /// would be keyed on the wrong quantity. `states_expanded` is the cost itself, and its distribution
    /// is what a threshold should be read off.
    pub const WIDTH_EDGES: [usize; 4] = [16, 32, 64, 128];
    /// The cost's edges, logarithmic: below 10³ nothing is worth gating, and 10⁶ is the order that
    /// reached gigabytes in the heap profile.
    ///
    /// **These edges are calibrated against the *old* step unit and the histogram is not comparable
    /// across C178.** Every count ever published under these buckets — the 899,236 and 1,663,395 and
    /// 2,026,511 figures C182 cites — was a count of **accepted-set** states expanded. The directed path
    /// now counts **distinct rejected sets** instead (`SearchCensus::expanded`,
    /// `sdk/src/dag/merging.rs`), which is a strictly smaller number for the same merge and a different
    /// quantity in the same units: on a dependency chain of `n` chains the old unit gave `2^n - 1` and
    /// the new one gives `n`. So a sample that moves bucket after the quotient moved for two reasons at
    /// once, and reading a bucket drop as "the merge got cheaper" is wrong until the distribution is
    /// re-measured on its own arm. That re-measurement is owed and is what C182 closes on.
    pub const EXPANDED_EDGES: [usize; 4] = [1_000, 10_000, 100_000, 1_000_000];

    /// Cumulative counts per bucket: `COUNTS[i]` is the number of samples `<= EDGES[i]`, and the last
    /// entry counts everything past the last edge (the shape Prometheus histograms use).
    pub type Buckets<const N: usize> = [AtomicUsize; N];
    pub static WIDTH_COUNTS: Buckets<5> = [const { AtomicUsize::new(0) }; 5];
    pub static EXPANDED_COUNTS: Buckets<5> = [const { AtomicUsize::new(0) }; 5];
    /// What has already been handed to the registry, per bucket, for each distribution.
    static WIDTH_PUBLISHED: Buckets<5> = [const { AtomicUsize::new(0) }; 5];
    static EXPANDED_PUBLISHED: Buckets<5> = [const { AtomicUsize::new(0) }; 5];

    /// The exact sums: `TOTAL_WIDTH / MERGES` and `TOTAL_EXPANDED / MERGES` are the **means**, where a
    /// histogram valued at bucket edges can only offer a mean *of edges* (C182's second defect).
    pub static TOTAL_WIDTH: AtomicU64 = AtomicU64::new(0);
    pub static TOTAL_EXPANDED: AtomicU64 = AtomicU64::new(0);

    /// Which bucket a value falls in: the first edge it is `<=`, or the open end past the last. Pure, so
    /// the boundaries can be tested without touching the process-wide counters — a test asserting bucket
    /// counts would race every other test in the binary that runs a merge, which is the fixture-isolation
    /// rule this repository already records.
    pub fn bucket_index(edges: &[usize], value: usize) -> usize {
        edges
            .iter()
            .position(|edge| value <= *edge)
            .unwrap_or(edges.len())
    }

    /// What is new since the last call, per bucket, as `(edge, samples)`; the last entry is the
    /// open-ended bucket. `record` accumulates, so a running total would double-count, and the publish
    /// rides the DAG's write path under the guard that path holds — nothing races this read-and-set.
    pub fn take_deltas(
        edges: &[usize],
        counts: &Buckets<5>,
        published: &Buckets<5>,
    ) -> [(usize, usize); 5] {
        let mut out = [(0usize, 0usize); 5];
        for i in 0..5 {
            let total = counts[i].load(Ordering::Relaxed);
            let seen = published[i].swap(total, Ordering::Relaxed);
            out[i] = (
                edges.get(i).copied().unwrap_or(usize::MAX),
                total.saturating_sub(seen),
            );
        }
        out
    }

    /// The width distribution's deltas. See `take_deltas`.
    pub fn take_width_deltas() -> [(usize, usize); 5] {
        take_deltas(&WIDTH_EDGES, &WIDTH_COUNTS, &WIDTH_PUBLISHED)
    }

    /// The cost distribution's deltas. See `take_deltas`.
    pub fn take_expanded_deltas() -> [(usize, usize); 5] {
        take_deltas(&EXPANDED_EDGES, &EXPANDED_COUNTS, &EXPANDED_PUBLISHED)
    }

    pub fn record(census: &SearchCensus) {
        MERGES.fetch_add(1, Ordering::Relaxed);
        TOTAL_WIDTH.fetch_add(census.keys as u64, Ordering::Relaxed);
        TOTAL_EXPANDED.fetch_add(census.expanded as u64, Ordering::Relaxed);
        MAX_KEYS.fetch_max(census.keys, Ordering::Relaxed);
        MAX_CONFLICTS.fetch_max(census.conflicts, Ordering::Relaxed);
        MAX_ASYMMETRIC.fetch_max(census.asymmetric, Ordering::Relaxed);
        MAX_EXPANDED.fetch_max(census.expanded, Ordering::Relaxed);
        let width = bucket_index(&WIDTH_EDGES, census.keys);
        WIDTH_COUNTS[width].fetch_add(1, Ordering::Relaxed);
        let cost = bucket_index(&EXPANDED_EDGES, census.expanded);
        EXPANDED_COUNTS[cost].fetch_add(1, Ordering::Relaxed);
    }

    /// One line, for a caller that has a `Log`.
    pub fn summary() -> String {
        format!(
            "merge search: {} merges · widest scope {} chains / {} conflict pairs / {} asymmetric · \
             most states expanded on one merge {} · width buckets {:?} · cost buckets {:?}",
            MERGES.load(Ordering::Relaxed),
            MAX_KEYS.load(Ordering::Relaxed),
            MAX_CONFLICTS.load(Ordering::Relaxed),
            MAX_ASYMMETRIC.load(Ordering::Relaxed),
            MAX_EXPANDED.load(Ordering::Relaxed),
            WIDTH_COUNTS.each_ref().map(|c| c.load(Ordering::Relaxed)),
            EXPANDED_COUNTS.each_ref().map(|c| c.load(Ordering::Relaxed)),
        )
    }
}

/// A deploy id paired with its execution cost (port of `DeployIdWithCost`).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DeployIdWithCost {
    pub id: Vec<u8>,
    pub cost: i64,
}

/// **One deploy's cost-accounting effect on the vaults, as deltas** (AUDIT C207).
///
/// Cost accounting writes `pos:vault` from **every** user deploy, so a block's native sidecar used to
/// carry that write and therefore overlapped every concurrent sibling on one slot — and the merge
/// resolves an overlap by rejecting a whole block, which silently took the deploy's *own* writes (a
/// delegation, a bond, a trust) with it. These three numbers are what the merge re-applies instead,
/// per accepted deploy, so the shared slot stops being carried by anyone.
///
/// All three are pure functions of the deploy and its recorded cost, computed where the chain index
/// is built (`BlockIndex::apply`), which is what makes carrying them cheaper than carrying values.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CostMoves {
    /// The deployer's REV address — charged, and refunded.
    pub deployer: String,
    /// Debited from the deployer's vault and credited to the staking vault.
    pub charge: i64,
    /// Credited back to the deployer — the phlo it did not burn.
    pub refund: i64,
    /// The phlo it burned. The producer's share is a fraction of this, taken at merge time from the
    /// chain's `executor_share`.
    pub burned: i64,
    /// The deploy's position in its block. A vault value another deploy of the block wrote holds this
    /// deploy's moves only if that deploy ran later (issue #825).
    pub ordinal: u32,
}

/// The index of a single deploy (port of `DeployIndex`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeployIndex {
    pub deploy_id: Vec<u8>,
    pub cost: i64,
    pub event_log_index: EventLogIndex,
}

impl Ord for DeployIndex {
    fn cmp(&self, other: &Self) -> Ordering {
        self.deploy_id.cmp(&other.deploy_id)
    }
}

impl PartialOrd for DeployIndex {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl DeployIndex {
    pub const SYS_SLASH_DEPLOY_COST: i64 = 0;
    pub const SYS_CLOSE_BLOCK_DEPLOY_COST: i64 = 0;
    pub const SYS_EMPTY_DEPLOY_COST: i64 = 0;

    pub fn sys_slash_deploy_id() -> Vec<u8> {
        vec![1]
    }
    pub fn sys_close_block_deploy_id() -> Vec<u8> {
        vec![2]
    }
    pub fn sys_empty_deploy_id() -> Vec<u8> {
        vec![3]
    }
}

/// **The fate of one deploy chain in a merge** (M5-03, the per-chain ledger).
///
/// The report's counters say *how many* chains were kept or rejected; this says *which* chain, its
/// deploy ids, and — for a rejection — the structural reason. [`ChainVerdict`] mirrors the Lean
/// `Rchain.Casper.MergeAccounting.Verdict` and its `classify` priority: a final-scope decision wins,
/// then the conflict resolution's rejection set, else kept. Every chain the merge considered appears
/// exactly once.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChainFate {
    /// The block that hosted the chain.
    pub host_block: Blake2b256Hash,
    /// The deploy ids the chain carries, in deploy order.
    pub deploy_ids: Vec<Vec<u8>>,
    pub verdict: ChainVerdict,
    /// The structural reason for a rejection; `None` exactly when the verdict is `Kept`.
    pub reason: Option<ChainRejectionReason>,
}

/// What happened to a chain. The variants mirror `Rchain.Casper.MergeAccounting.Verdict`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChainVerdict {
    Kept,
    Rejected,
    FinalRejected,
}

impl ChainVerdict {
    /// The priority used when two scopes name the same chain. Higher wins.
    pub fn strength(self) -> u8 {
        match self {
            Self::Kept => 0,
            Self::Rejected => 1,
            Self::FinalRejected => 2,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Kept => "kept",
            Self::Rejected => "rejected",
            Self::FinalRejected => "finalRejected",
        }
    }
}

/// Why a chain was rejected — the named form of the reason [`rejection_has_a_reason`] already
/// requires. `Unexplained` must never appear in a report; the M5 witness fails on it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChainRejectionReason {
    /// A chain of a non-descendant (fork) block, or a dependent of one.
    Fork,
    /// The chain reads a datum, or writes a native slot, that the merge base
    /// has already changed since the chain's pre-state.
    ConflictsWithBase,
    /// The chain conflicts with a chain the merge kept (or with an accepted finalised chain).
    ConflictsWithKeptChain,
    /// The chain depends on a chain that was rejected or finally rejected.
    DependsOnRejectedChain,
    /// A finalisation decision named the chain's deploy in the rejection map.
    FinalScopeDecision,
    /// No structural reason was found. I1 forbids this; it exists so the report can say so.
    Unexplained,
}

impl ChainRejectionReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Fork => "fork",
            Self::ConflictsWithBase => "conflictsWithBase",
            Self::ConflictsWithKeptChain => "conflictsWithKeptChain",
            Self::DependsOnRejectedChain => "dependsOnRejectedChain",
            Self::FinalScopeDecision => "finalScopeDecision",
            Self::Unexplained => "unexplained",
        }
    }
}

/// **What a merge did, in the terms an operator needs** (#280).
///
/// `MergeScope::merge` has no log handle — the `search_census` module says why — so it *returns* what
/// it did and the caller that holds a logger reports it. The precedent is
/// [`ParentsMergedState::finality_stall`], which exists for exactly this reason.
///
/// **Why the incident needed it.** A merge on the live net rejected a boundary chain and, with it, a
/// user deploy that had ridden in on that block. The rejected deploy's id went into the block's
/// `rejectedDeploys`, the deploy's own status stayed `ProcessedWithSuccess`, and **no counter and no
/// line anywhere moved** — `reject_whole_blocks` had no log handle, and `search_census::record` ran
/// before it, so even the merge-work gauges never saw it. This is that missing ledger.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MergeReport {
    /// Chains in the **conflict** scope, and how they resolved. **This qualifier is load-bearing**
    /// (C260): the final scope's own rejections are the `final_scope_rejected_chains` field below, and
    /// until it existed nothing distinguished a rejection of one from a rejection of the other.
    pub conflict_chains: usize,
    pub kept_chains: usize,
    pub rejected_chains: usize,
    /// **Chains rejected because their block is a fork** — a conflict-scope block that has not seen
    /// the whole final fringe. They are a subset of `rejected_chains` and the dependency closure is
    /// counted with them. This field is the reason I1 does not call them unexplained: the rule is
    /// structural, not a conflict with a kept chain (`Rchain.MergeScope.KeptRule`).
    pub fork_rejected_chains: usize,
    /// **Conflict-scope chains rejected because the merge base moved past
    /// their pre-state.** They are a subset of `rejected_chains`, counted
    /// separately so a stale read is not mistaken for an ordinary sibling
    /// conflict or a fork.
    pub base_rejected_chains: usize,
    /// **The final scope's rejections — the ledger's missing row** (C260). A chain of a *finalised*
    /// block whose derived rejection set names its first deploy. This records a historical
    /// rejection decision, which is expected when finalizing deliberately conflicting branches.
    /// It is not by itself evidence of final-state disagreement or an unexplained rejection.
    ///
    /// **It was visible nowhere.** Not in `rejected_chains` (conflict scope), not in the merge's
    /// `rejected_deploys` (`rejected_ids` is built from the conflict scope), not in `describe()`, and
    /// not in `nonQuietMergeReports` — `is_quiet()` could not see it, so the counter that exists to
    /// make a non-quiet merge visible never moved. I1 could not catch it either: its own filter
    /// exempts final-scope chains by construction (`conflict_set.contains`).
    ///
    /// **What it does not mean.** The finalised chain is not dropped and no write is lost: a
    /// final-scope rejection cascades only to its *conflict-scope dependents* (`incompatible_with_final`
    /// in `sdk/src/dag/merging.rs`), and the finalised chain's own effects are already in the base
    /// state. This is the ledger's missing row, not a lost write.
    pub final_scope_rejected_chains: usize,
    /// **The deploy ids of those final-scope rejected chains** (M5-04). The count said a chain was
    /// rejected; this says *which deploys rode on it*, so an operator can connect a
    /// `ProcessedWithSuccess` deploy to the merge that dropped it. Deduplicated, because a deploy can
    /// appear in more than one chain's cost set.
    pub final_scope_rejected_deploys: Vec<Vec<u8>>,
    /// **Rejected chains whose deploy id is also carried by a kept chain.** The merge kept another
    /// copy; the rejection is a dedup, not a lost write. Counted so a reader can tell it from a loss.
    pub duplicate_rejections: usize,
    /// **Rejected chains that carry no state effect** (an autopropose dummy `Nil`). No write can be
    /// lost. Counted for the same reason.
    pub effect_free_rejections: usize,
    /// **Rejected chains whose first deploy is a system id** (`blockHash ++ prefix`, C344). A close
    /// chain is not a user loss; counted so the two ledgers cannot be conflated.
    pub system_rejections: usize,
    /// The native slots the **rejected** chains would have written, with the host that wrote each:
    /// the effects of a rejection, named. They had no name before this.
    pub dropped_native_slots: Vec<(Blake2b256Hash, (u8, Blake2b256Hash))>,
    /// Rejected chains that carried cost-accounting moves — **the #280 class**, where a deploy's own
    /// economics die with a contention it had no part in. A count, because the ids are in the merge's
    /// `rejected_deploys` beside it.
    pub rejected_cost_accounted_chains: usize,
    /// **I1 — every rejected chain conflicts with a kept chain, or depends on a rejected one.** A
    /// rejection with neither is a chain dropped for no reason of its own, which is precisely what
    /// the block-level rule did; this is the checkable form of that complaint, and it must be empty.
    pub rejections_without_a_conflict: Vec<Vec<u8>>,
    /// **I2 — every slot a kept chain wrote has its action in the merged batch.** A violation is a
    /// kept chain's write silently disappearing: the other half of the same injury. Must be empty.
    pub unapplied_kept_writes: Vec<(u8, Blake2b256Hash)>,
    /// **I2's tuple-space half (M5-06).** Every kept chain's datum channel appears in the combined
    /// `StateChange`, and every entry it added or removed survives the combine unless another kept
    /// chain cancels it. `unapplied_kept_writes` covers native slots; this covers the data and
    /// continuations, which is where the #420 incident's lost write actually lived. Must be empty.
    pub unapplied_kept_datums: Vec<Blake2b256Hash>,
    /// …the same for continuation channels. A key is a `Vec<Blake2b256Hash>`, so the list names
    /// channels rather than a single hash. Must be empty.
    pub unapplied_kept_konts: Vec<Vec<Blake2b256Hash>>,
    /// Who won each slot in the merged state. The map the incident had no way to read.
    pub native_writer_of_slot: BTreeMap<(u8, Blake2b256Hash), Blake2b256Hash>,
    /// **The per-chain ledger (M5-03).** One entry for every chain in the conflict and final
    /// scopes, classified exactly once: a final-scope decision, then the conflict rejection set,
    /// else kept. Rejected chains name their deploy ids and a structural reason.
    pub per_chain_fates: Vec<ChainFate>,
}

/// **I2's tuple-space coverage (M5-06)** — the channels of kept chains that the combined
/// `StateChange` does not carry. Empty is the pass. It is computed where the combined change already
/// exists (inside `compute_merged_state`) rather than by a second fold on the merge path, and it is
/// requested through an out-parameter so a caller that does not build a report pays nothing.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct KeptEffectCoverage {
    pub unapplied_kept_datums: Vec<Blake2b256Hash>,
    pub unapplied_kept_konts: Vec<Vec<Blake2b256Hash>>,
}

impl KeptEffectCoverage {
    pub fn is_empty(&self) -> bool {
        self.unapplied_kept_datums.is_empty() && self.unapplied_kept_konts.is_empty()
    }
}

/// Every datum/kont channel a kept chain touched must be in the combined change, with every entry
/// the chain added or removed. `StateChange::combine` concatenates channel changes (it does not
/// cancel an add against a later remove), so the strict containment is the correct invariant: if an
/// occurrence is missing from the combined change, the fold dropped it. Aggregate the kept chains
/// before checking: two chains can contribute identical bytes on the same channel. Count borrowed
/// entries once per channel, rather than repeatedly searching a growing vector.
fn kept_effect_coverage<'a>(
    changes: impl Iterator<Item = &'a StateChange>,
    combined: &StateChange,
) -> KeptEffectCoverage {
    let mut coverage = KeptEffectCoverage::default();
    let mut expected_datums = BTreeMap::new();
    let mut expected_konts = BTreeMap::new();

    for change in changes {
        for (channel, diff) in &change.datums_changes {
            let expected = expected_datums
                .entry(*channel)
                .or_insert_with(|| (Vec::new(), Vec::new()));
            expected.0.extend(diff.added.iter().map(Vec::as_slice));
            expected.1.extend(diff.removed.iter().map(Vec::as_slice));
        }
        for (channel, diff) in &change.kont_changes {
            let expected = expected_konts
                .entry(channel.clone())
                .or_insert_with(|| (Vec::new(), Vec::new()));
            expected.0.extend(diff.added.iter().map(Vec::as_slice));
            expected.1.extend(diff.removed.iter().map(Vec::as_slice));
        }
    }
    for (channel, (added, removed)) in expected_datums {
        if !combined.datums_changes.get(&channel).is_some_and(|diff| {
            covers_occurrences(&added, &diff.added) && covers_occurrences(&removed, &diff.removed)
        }) {
            coverage.unapplied_kept_datums.push(channel);
        }
    }
    for (channel, (added, removed)) in expected_konts {
        if !combined.kont_changes.get(&channel).is_some_and(|diff| {
            covers_occurrences(&added, &diff.added) && covers_occurrences(&removed, &diff.removed)
        }) {
            coverage.unapplied_kept_konts.push(channel);
        }
    }
    coverage
}

fn covers_occurrences(expected: &[&[u8]], actual: &[Vec<u8>]) -> bool {
    let mut counts = BTreeMap::<&[u8], usize>::new();
    for entry in actual {
        *counts.entry(entry.as_slice()).or_default() += 1;
    }
    for entry in expected {
        match counts.get_mut(entry) {
            Some(count) if *count > 0 => *count -= 1,
            _ => return false,
        }
    }
    true
}

impl MergeReport {
    /// Whether there is anything here an operator should see.
    ///
    /// Final-scope rejection decisions remain visible (C260), including expected decisions
    /// from a conflicting-branch campaign. The I1/I2 fields distinguish unexplained
    /// rejections and lost writes from this historical rejection ledger.
    pub fn is_quiet(&self) -> bool {
        self.rejected_chains == 0
            && self.final_scope_rejected_chains == 0
            && self.rejections_without_a_conflict.is_empty()
            && self.unapplied_kept_writes.is_empty()
            && self.unapplied_kept_datums.is_empty()
            && self.unapplied_kept_konts.is_empty()
    }

    /// One line for the caller's log. The lists are capped: this is a per-merge `warn`, and a
    /// peer-sized list of ids on one line is a line nobody reads.
    pub fn describe(&self) -> String {
        let mut line = format!(
            "merge: {} chains in scope ({} kept, {} rejected; {} rejected a cost-accounted chain)",
            self.conflict_chains,
            self.kept_chains,
            self.rejected_chains,
            self.rejected_cost_accounted_chains
        );
        // Named where a reader of the line meets it, and named as what it is: not a lost write — the
        // finalized state's decisions are retained in the base. This ledger remains visible
        // without claiming that a recorded rejection alone proves divergent finality (C260).
        if self.final_scope_rejected_chains > 0 {
            line.push_str(&format!(
                "; **{} chain(s) of the final scope rejected**: recorded final-scope rejection \
                 decisions retained in the merge base (C260)",
                self.final_scope_rejected_chains
            ));
        }
        if self.fork_rejected_chains > 0 {
            line.push_str(&format!(
                "; {} chain(s) rejected as forks: their block did not see the whole final fringe \
                 (`Rchain.MergeScope.KeptRule`)",
                self.fork_rejected_chains
            ));
        }
        if self.base_rejected_chains > 0 {
            line.push_str(&format!(
                "; {} chain(s) rejected against the merge base: their pre-state predates a \
                 consumed datum or native write the base now holds",
                self.base_rejected_chains
            ));
        }
        // The deploy ids, not only the chain count (M5-04): the incident's question was *which*
        // deploy's write disappeared, and a count cannot answer it.
        if !self.final_scope_rejected_deploys.is_empty() {
            line.push_str(&format!(
                "; {} deploy(s) rode on a final-scope rejected chain ({})",
                self.final_scope_rejected_deploys.len(),
                describe_ids(
                    &self
                        .final_scope_rejected_deploys
                        .iter()
                        .map(|id| rchain_shared::base16::encode(id))
                        .collect::<Vec<_>>()
                )
            ));
        }
        if !self.dropped_native_slots.is_empty() {
            line.push_str(&format!(
                "; {} native slot(s) went unwritten ({})",
                self.dropped_native_slots.len(),
                describe_slots(self.dropped_native_slots.iter().map(|(h, s)| (*h, *s)))
            ));
        }
        if !self.rejections_without_a_conflict.is_empty() {
            line.push_str(&format!(
                "; **I1 VIOLATED**: {} chain(s) rejected without a conflict or a rejected dependency \
                 ({})",
                self.rejections_without_a_conflict.len(),
                describe_ids(
                    &self
                        .rejections_without_a_conflict
                        .iter()
                        .map(|id| rchain_shared::base16::encode(id))
                        .collect::<Vec<_>>()
                )
            ));
        }
        if !self.unapplied_kept_writes.is_empty() {
            line.push_str(&format!(
                "; **I2 VIOLATED**: {} kept chain write(s) absent from the merged batch ({})",
                self.unapplied_kept_writes.len(),
                describe_plain_slots(&self.unapplied_kept_writes)
            ));
        }
        // I2's tuple-space half (M5-06): a kept chain's datum/kont channel missing from the combined
        // change is the #420 class at the layer where the incident's lost write lived.
        if !self.unapplied_kept_datums.is_empty() || !self.unapplied_kept_konts.is_empty() {
            line.push_str(&format!(
                "; **I2 VIOLATED (tuple space)**: {} datum and {} continuation channel(s) of kept \
                 chains absent from the combined change",
                self.unapplied_kept_datums.len(),
                self.unapplied_kept_konts.len()
            ));
        }
        line
    }
}

/// **What a merge produced**: the state, the deploys it rejected, and what it did.
///
/// A struct rather than the `(state, rejected)` tuple it used to be, because the third element is the
/// point: the report is how a merge that drops something becomes visible, and a tuple has nowhere to
/// put it (#280).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MergeOutcome {
    pub state: Blake2b256Hash,
    pub rejected_deploys: BTreeSet<Vec<u8>>,
    /// **The hosts of the chains this merge rejected.** `rejected_deploys` names the deploy ids; this
    /// names the blocks they were hosted in.
    pub rejected_hosts: BTreeSet<BlockHash>,
    /// **The hosts of rejected chains that carry a user deploy.** A CloseBlock system chain
    /// (`blockHash ++ 02`) is not a user deploy (C344); its rejection is not a finalised-write loss.
    /// [`finalised_floor`] reads this set, so a fringe merge is refused only when a user deploy is
    /// dropped.
    pub rejected_user_hosts: BTreeSet<BlockHash>,
    pub report: MergeReport,
}

/// **The hosts that were already final before this merge** (issue #803 decision).
///
/// The field is private and the only production constructor is [`MergeScope::already_final_hosts`],
/// so a call site cannot pass the layer the merge is finalising (`conflict_scope`) to the floor by
/// mistake. A finalising merge may reject a conflicting user deploy in the layer it is deciding and
/// record it in the rejection ledger; only a deploy hosted in a block that was already final before
/// this merge is protected from rejection.
///
/// ```compile_fail
/// // The host set is private; the only constructor is `MergeScope::already_final_hosts`.
/// let _ = rchain_casper::merging::AlreadyFinalHosts { hosts: Default::default() };
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct AlreadyFinalHosts {
    hosts: BTreeSet<BlockHash>,
}

impl AlreadyFinalHosts {
    fn from_scope(scope: &MergeScope) -> Self {
        Self {
            hosts: scope.final_scope.clone(),
        }
    }

    /// The protected host set, for diagnostics and trace serialization.
    pub fn hosts(&self) -> &BTreeSet<BlockHash> {
        &self.hosts
    }

    pub fn contains(&self, host: &BlockHash) -> bool {
        self.hosts.contains(host)
    }

    pub fn is_empty(&self) -> bool {
        self.hosts.is_empty()
    }

    pub fn len(&self) -> usize {
        self.hosts.len()
    }
}

impl MergeScope {
    /// The already-final host set the floor protects: the `final_scope`, never the `conflict_scope`
    /// this merge is deciding.
    pub fn already_final_hosts(&self) -> AlreadyFinalHosts {
        AlreadyFinalHosts::from_scope(self)
    }
}

/// **The finalised floor.** A merge must not report a rejection for a chain hosted in a block that
/// was already final before this merge. The sets are host hashes; the error names the overlap so a
/// bug that would drop a previously finalised deploy is refused. The layer being finalised is
/// deliberately not protected here: conflict resolution may drop one of its conflicting user
/// deploys and records it in `rejected_deploys` (issue #803, `decision-record-803.md`).
pub fn finalised_floor(
    finalised_hosts: &AlreadyFinalHosts,
    rejected_hosts: &BTreeSet<BlockHash>,
) -> Result<(), String> {
    if rchain_shared::typed::merge::rejected_disjoint_from_protected(
        &finalised_hosts.hosts,
        rejected_hosts,
    ) {
        return Ok(());
    }
    let clash: Vec<String> = finalised_hosts
        .hosts
        .intersection(rejected_hosts)
        .map(|h| h.to_hex())
        .collect();
    Err(format!(
        "merge rejected {} chain(s) hosted in blocks already final before this merge ({}); a \
         previously finalised deploy cannot be rejected by a later merge",
        clash.len(),
        describe_ids(&clash)
    ))
}

/// **Does this chain carry a state effect?** A deploy that produces, consumes, or writes a native
/// slot can lose a write when it is rejected; an empty/`Nil` deploy cannot. The autopropose dummy is
/// a signed `Nil` (`node/src/runtime/node_runtime.rs:2596-2598`) and must not be read as a loss.
fn chain_has_effects(chain: &DeployChainIndex) -> bool {
    let log = &chain.event_log_index;
    let changes = &chain.state_changes;
    !chain.native_effects.is_empty()
        || !changes.datums_changes.is_empty()
        || !changes.kont_changes.is_empty()
        || !changes.consume_channels_to_join_serialized_map.is_empty()
        || !log.produces_linear.is_empty()
        || !log.produces_persistent.is_empty()
        || !log.produces_consumed.is_empty()
        || !log.produces_peeked.is_empty()
        || !log.produces_copied_by_peek.is_empty()
        || !log.produces_touching_base_joins.is_empty()
        || !log.consumes_linear_and_peeks.is_empty()
        || !log.consumes_persistent.is_empty()
        || !log.consumes_produced.is_empty()
        || !log.produces_mergeable.is_empty()
        || !log.consumes_mergeable.is_empty()
}

/// Every deploy id the kept chains carry. A rejected chain whose first id is in this set is a
/// **duplicate**, not a lost deploy: the merge kept another copy of the same deploy.
fn kept_deploy_ids(kept: &BTreeSet<Arc<DeployChainIndex>>) -> BTreeSet<Vec<u8>> {
    kept.iter()
        .flat_map(|chain| {
            chain
                .deploys_with_cost
                .iter()
                .map(|deploy| deploy.id.clone())
        })
        .collect()
}

/// **A rejection is a loss only when it is a user deploy, not a duplicate, and it has effects.** The
/// finalised floor reads this classification; a duplicate or effect-free rejection is normal conflict
/// resolution (the shared-id rule), not a dropped finalised write.
fn rejection_is_loss(chain: &DeployChainIndex, kept_ids: &BTreeSet<Vec<u8>>) -> bool {
    chain
        .deploys_with_cost
        .iter()
        .next()
        .is_some_and(|deploy| !is_system_deploy_id(&deploy.id) && !kept_ids.contains(&deploy.id))
        && chain_has_effects(chain)
}

fn rejected_user_loss_hosts(
    rejected: &BTreeSet<Arc<DeployChainIndex>>,
    kept: &BTreeSet<Arc<DeployChainIndex>>,
) -> BTreeSet<BlockHash> {
    let kept_ids = kept_deploy_ids(kept);
    rejected
        .iter()
        .filter(|chain| rejection_is_loss(chain, &kept_ids))
        .map(|chain| BlockHash::new(*chain.host_block.as_bytes()))
        .collect()
}

/// A list of `(prefix, key)` slots, first four then a count.
fn rejection_has_a_reason<D: Ord>(
    chain: &D,
    kept: &BTreeSet<D>,
    rejected: &BTreeSet<D>,
    conflicts_map: &BTreeMap<D, BTreeSet<D>>,
    dependency_map: &BTreeMap<D, BTreeSet<D>>,
    accepted_finally: &BTreeSet<D>,
    rejected_finally: &BTreeSet<D>,
) -> bool {
    let conflicts = |a: &D, b: &D| {
        conflicts_map.get(a).is_some_and(|s| s.contains(b))
            || conflicts_map.get(b).is_some_and(|s| s.contains(a))
    };

    // Direct conflict with a chain that survives is a reason to reject this chain.
    if kept.union(accepted_finally).any(|k| conflicts(chain, k)) {
        return true;
    }

    // `dependency_map` is keyed by the dependency and points to its dependents.  The resolver's
    // `with_dependencies` walks exactly this edge when a rejection cascades, so a rejected chain is
    // justified when some other rejected chain has this chain among its dependents.
    rejected.union(rejected_finally).any(|r| {
        r != chain
            && dependency_map
                .get(r)
                .is_some_and(|dependents| dependents.contains(chain))
    })
}

/// **The named form of [`rejection_has_a_reason`]** (M5-03). The order is the precedence a reader
/// needs: a fork is a structural decision before it is a conflict; a conflict with a kept chain is
/// the direct reason; a dependency on a rejected chain is the cascade.
#[allow(clippy::too_many_arguments)]
fn chain_rejection_reason(
    chain: &Arc<DeployChainIndex>,
    kept: &BTreeSet<Arc<DeployChainIndex>>,
    rejected: &BTreeSet<Arc<DeployChainIndex>>,
    rejected_finally: &BTreeSet<Arc<DeployChainIndex>>,
    accepted_finally: &BTreeSet<Arc<DeployChainIndex>>,
    fork_chains: &BTreeSet<Arc<DeployChainIndex>>,
    base_conflict_chains: &BTreeSet<Arc<DeployChainIndex>>,
    conflicts_map: &BTreeMap<Arc<DeployChainIndex>, BTreeSet<Arc<DeployChainIndex>>>,
    dependency_map: &BTreeMap<Arc<DeployChainIndex>, BTreeSet<Arc<DeployChainIndex>>>,
) -> ChainRejectionReason {
    if fork_chains.contains(chain) {
        return ChainRejectionReason::Fork;
    }
    if base_conflict_chains.contains(chain) {
        return ChainRejectionReason::ConflictsWithBase;
    }
    let conflicts = |a: &Arc<DeployChainIndex>, b: &Arc<DeployChainIndex>| {
        conflicts_map.get(a).is_some_and(|set| set.contains(b))
            || conflicts_map.get(b).is_some_and(|set| set.contains(a))
    };
    if kept
        .union(accepted_finally)
        .any(|other| other != chain && conflicts(chain, other))
    {
        return ChainRejectionReason::ConflictsWithKeptChain;
    }
    if rejected.union(rejected_finally).any(|other| {
        other != chain
            && dependency_map
                .get(other)
                .is_some_and(|dependents| dependents.contains(chain))
    }) {
        return ChainRejectionReason::DependsOnRejectedChain;
    }
    ChainRejectionReason::Unexplained
}

/// The per-chain ledger (M5-03), over the chains the merge considered: the conflict scope and the
/// final scope, each chain classified once. A final-scope decision has priority, then the conflict
/// resolution's rejection set, else kept — the Lean `classify` order.
#[allow(clippy::too_many_arguments)]
fn per_chain_fates(
    conflict_set: &BTreeSet<Arc<DeployChainIndex>>,
    final_set: &BTreeSet<Arc<DeployChainIndex>>,
    kept: &BTreeSet<Arc<DeployChainIndex>>,
    rejected: &BTreeSet<Arc<DeployChainIndex>>,
    rejected_finally: &BTreeSet<Arc<DeployChainIndex>>,
    accepted_finally: &BTreeSet<Arc<DeployChainIndex>>,
    fork_chains: &BTreeSet<Arc<DeployChainIndex>>,
    base_conflict_chains: &BTreeSet<Arc<DeployChainIndex>>,
    conflicts_map: &BTreeMap<Arc<DeployChainIndex>, BTreeSet<Arc<DeployChainIndex>>>,
    dependency_map: &BTreeMap<Arc<DeployChainIndex>, BTreeSet<Arc<DeployChainIndex>>>,
) -> Vec<ChainFate> {
    let mut considered: BTreeSet<Arc<DeployChainIndex>> = conflict_set.clone();
    considered.extend(final_set.iter().cloned());
    considered
        .into_iter()
        .map(|chain| {
            let (verdict, reason) = if rejected_finally.contains(&chain) {
                (
                    ChainVerdict::FinalRejected,
                    Some(ChainRejectionReason::FinalScopeDecision),
                )
            } else if rejected.contains(&chain) {
                (
                    ChainVerdict::Rejected,
                    Some(chain_rejection_reason(
                        &chain,
                        kept,
                        rejected,
                        rejected_finally,
                        accepted_finally,
                        fork_chains,
                        base_conflict_chains,
                        conflicts_map,
                        dependency_map,
                    )),
                )
            } else {
                (ChainVerdict::Kept, None)
            };
            ChainFate {
                host_block: chain.host_block,
                deploy_ids: chain
                    .deploys_with_cost
                    .iter()
                    .map(|deploy| deploy.id.clone())
                    .collect(),
                verdict,
                reason,
            }
        })
        .collect()
}

fn describe_plain_slots(slots: &[(u8, Blake2b256Hash)]) -> String {
    let rendered: Vec<String> = slots
        .iter()
        .map(|(prefix, key)| format!("{prefix:02x}/{}", key.to_hex()))
        .collect();
    describe_ids(&rendered)
}

/// The first four slots of a list, then a count — the id lists on this path are peer-sized.
fn describe_slots(items: impl Iterator<Item = (Blake2b256Hash, (u8, Blake2b256Hash))>) -> String {
    let all: Vec<String> = items
        .map(|(host, (prefix, key))| format!("{}:{:02x}/{}", host.to_hex(), prefix, key.to_hex()))
        .collect();
    describe_ids(&all)
}

/// The first four entries of a list of rendered ids, then a count of the rest.
fn describe_ids(items: &[String]) -> String {
    if items.len() <= 4 {
        items.join(", ")
    } else {
        format!("{}, +{} more", items[..4].join(", "), items.len() - 4)
    }
}

/// The merged state seen by a block's parents (port of `ParentsMergedState`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParentsMergedState {
    /// Why the fringe derivation did not advance, when it did not — the gate's own reason
    /// (`NoAdvance`), carried here so the caller that holds a logger can report it. `None` means the
    /// fringe advanced or the walk had nothing to publish from the start.
    pub finality_stall: Option<NoAdvance<Validator>>,
    /// **What the merge that produced this pre-state did** (#280), carried for the same reason
    /// `finality_stall` is: `MergeScope::merge` has no log handle, and the caller does.
    pub merge_report: MergeReport,
    pub justifications: Vec<BlockMetadata>,
    pub max_block_num: i64,
    pub max_seq_nums: BTreeMap<Validator, i64>,
    pub fringe: BTreeSet<BlockHash>,
    pub fringe_state: Blake2b256Hash,
    /// **The fringe this computation started from, and the cache key it looked up** (#139).
    ///
    /// `fringe_state` above is where the merge *ended*; these two are where it began, and they are
    /// what makes a state disagreement legible: the replay's `close_block` anchors the next epoch's
    /// seed to the fringe state, so two nodes that began from different fringes replay the same block
    /// to different post-states. `prev_fringe` empty with `prev_fringe_lookup == hash(∅)` is the
    /// signature of a node whose restored blocks carry no fringe at all
    /// (`node_syncing.rs`'s `populate_dag`), and that is a fact about this node rather than about the
    /// block — which is why it is reported and not inferred.
    pub prev_fringe: BTreeSet<BlockHash>,
    pub prev_fringe_lookup: Blake2b256Hash,
    pub fringe_bonds_map: BTreeMap<Validator, NonNegI64>,
    /// **The participation the epoch reward's absence rule reads** (B4, #150): each validator's latest
    /// message height *in the fringe this merge computed*, from `liveness::latest_heights` over the
    /// fringe's own messages.
    ///
    /// Derived here, where that `Message` set is still alive, and deliberately from the **same**
    /// `prev_fringe` the `fringe_state` above is looked up under — re-deriving it from the DAG
    /// representation instead is the one way play and replay could disagree about *which* fringe was
    /// meant, which is what the `prev_fringe`/`prev_fringe_lookup` pair below exists to make legible.
    pub participation: BTreeMap<Validator, BlockHeight>,
    pub fringe_rejected_deploys: BTreeSet<Vec<u8>>,
    pub pre_state_hash: Blake2b256Hash,
    pub rejected_deploys: BTreeSet<Vec<u8>>,
}

/// The index of deploys depending on each other within a single block (port of `DeployChainIndex`).
#[derive(Clone, Debug)]
pub struct DeployChainIndex {
    pub host_block: Blake2b256Hash,
    pub deploys_with_cost: BTreeSet<DeployIdWithCost>,
    pub pre_state_hash: Blake2b256Hash,
    pub post_state_hash: Blake2b256Hash,
    pub event_log_index: EventLogIndex,
    pub state_changes: StateChange,
    /// **The cost-accounting moves this chain's deploys made** (AUDIT C207), by deploy id — what the
    /// merge re-applies per accepted chain. Deliberately **outside the chain's identity**: the one key
    /// below is `(host_block, post_state_hash, deploys_with_cost)`, so this field cannot move a chain's
    /// equality, its hash, or the rejection-option computation.
    pub cost_moves: BTreeMap<Vec<u8>, CostMoves>,
    /// The address the producer's share of this chain's deploys is paid to — the **host block's own
    /// signed sender**, which is what `pay_executor` reads on both play and replay. Outside the
    /// chain's identity, for the same reason as `cost_moves`.
    pub executor: String,
    /// **The native writes of this chain's own deploys, and of no other chain's** (#280).
    ///
    /// This is the field the fix is made of. A block's native effects used to live on the block
    /// alone, which left the merge no relation to key a conflict on but the *host* — so a chain that
    /// wrote nothing contended was still a conflict partner, and `reject_whole_blocks` dropped it
    /// with its host. Here the relation reads the chain's own slots, and a chain with none cannot
    /// conflict. Outside the chain's identity, for the same reason as `cost_moves`: the one key is
    /// `(host_block, post_state_hash, deploys_with_cost)`, so this field cannot move law 17a's
    /// rejection-option key.
    pub native_effects: Vec<NativeStoreAction>,
    /// **Where this chain sits in its block's deploy order** — the smallest ordinal among the deploys
    /// it carries, where the ordinal is the position in `state.deploys` followed by
    /// `state.system_deploys`.
    ///
    /// Load-bearing in exactly one place, and it is new with the chain-level relation: two chains of
    /// one block that wrote a common slot are not concurrent, so the native relation does not order
    /// them — but the merge applies absolute values, and the later chain's value was computed on top
    /// of the earlier one's. Without this, resolution could keep the later and drop the earlier and
    /// apply a value built on a write the state does not hold.
    pub first_deploy_ordinal: u32,
    /// **Which deploy's write `native_effects` ends on, per slot** (issue #825): the largest ordinal
    /// of this chain's deploys that wrote it. A chain's deploys need not be consecutive in the block,
    /// so the chain's first ordinal does not say which of two values is newer. Outside the chain's
    /// identity, for the same reason as `cost_moves`.
    pub native_ordinals: BTreeMap<(u8, Blake2b256Hash), u32>,
}

// **Ordering, equality and hashing are one key**, and this is a correction rather than a port.
//
// The Scala kept the two apart — `Ordering.by((hostBlock, postStateHash))` beside an `equals` over
// `deploysWithCost` — and that is legal there, because a Scala `TreeMap` reads only the `Ordering`.
// Rust is not: `Ord` **must** agree with `Eq` (`a == b` iff `a.cmp(b) == Equal`), because `BTreeMap`,
// `BTreeSet` and `sort` all read the order as the identity. Kept apart they did exactly what the
// std docs say they must not: two chains of one block — same host, same post-state, different deploys
// — compared `Ordering::Equal` while `==` said they differed, so a `BTreeSet` of chains silently held
// **one** of them and a `BTreeMap` keyed on one answered `get` for the other.
//
// On the chain-level native relation (#280) that is not a lost lookup but a **hang**: the dependency
// map held one such key whose value was the other chain, so `get` returned that value for *either*
// chain, and `traverse_tree` — which has no visited set — walked the one-element cycle for ever.
// `merging::native_merge_tests::a_blocks_own_chains_are_ordered_and_dependent` is the reproduction,
// and it hung CI on #281 rather than failing it.
//
// The Scala ordering's primary pair is kept, so the relative order of chains from *different* blocks
// is unchanged; the equality key is the tie-breaker, which is what makes the order total.
impl PartialEq for DeployChainIndex {
    fn eq(&self, other: &Self) -> bool {
        self.order_key() == other.order_key()
    }
}

impl Eq for DeployChainIndex {}

impl Hash for DeployChainIndex {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.order_key().hash(state);
    }
}

impl PartialOrd for DeployChainIndex {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for DeployChainIndex {
    fn cmp(&self, other: &Self) -> Ordering {
        self.order_key().cmp(&other.order_key())
    }
}

impl DeployChainIndex {
    /// The one key that ordering, equality and hashing share — see the `Ord` impl above for why Rust
    /// cannot let those three be three different things, and for the hang that proved it.
    ///
    /// Borrowed, not cloned: `cmp` is called from the merge search's inner loop.
    fn order_key(&self) -> (Blake2b256Hash, Blake2b256Hash, &BTreeSet<DeployIdWithCost>) {
        (
            self.host_block,
            self.post_state_hash,
            &self.deploys_with_cost,
        )
    }

    /// The native slots this chain wrote — the domain of the native relation (#280).
    ///
    /// Computed rather than stored: the chain's `native_effects` are the authority, and a second
    /// field holding the same thing in another shape is a second thing to keep in step.
    pub fn native_slots(&self) -> BTreeSet<(u8, Blake2b256Hash)> {
        self.native_effects
            .iter()
            .map(NativeStoreAction::slot)
            .collect()
    }

    /// The ordinal of the deploy whose value this chain carries for `slot`.
    fn native_ordinal(&self, slot: &(u8, Blake2b256Hash)) -> u32 {
        self.native_ordinals
            .get(slot)
            .copied()
            .unwrap_or(self.first_deploy_ordinal)
    }

    /// The total cost of the deploy chain (port of `deployChainCost`).
    pub fn deploy_chain_cost(r: &DeployChainIndex) -> i64 {
        r.deploys_with_cost.iter().map(|d| d.cost).sum()
    }

    /// Whether `a` depends on `b` (port of `depends`).
    pub fn depends(a: &DeployChainIndex, b: &DeployChainIndex) -> bool {
        depends(&a.event_log_index, &b.event_log_index)
    }

    /// Whether two sets of deploy chains conflict (port of `branchesAreConflicting`).
    ///
    /// Fallible because combining a set's indices can overflow the numeric-channel accumulation
    /// (AUDIT C41): the alternative was to answer `true` — "conflicting" — on an un-computable sum,
    /// which would be a silent semantic choice where the merge's own arithmetic returns an error.
    pub fn branches_are_conflicting(
        a: &BTreeSet<Arc<DeployChainIndex>>,
        b: &BTreeSet<Arc<DeployChainIndex>>,
    ) -> Result<bool, String> {
        let a_ids: BTreeSet<&Vec<u8>> = a
            .iter()
            .flat_map(|d| d.deploys_with_cost.iter().map(|x| &x.id))
            .collect();
        let b_ids: BTreeSet<&Vec<u8>> = b
            .iter()
            .flat_map(|d| d.deploys_with_cost.iter().map(|x| &x.id))
            .collect();
        let mut a_event = EventLogIndex::empty();
        for d in a {
            a_event = EventLogIndex::combine(&a_event, &d.event_log_index)?;
        }
        let mut b_event = EventLogIndex::empty();
        for d in b {
            b_event = EventLogIndex::combine(&b_event, &d.event_log_index)?;
        }
        Ok(!a_ids.is_disjoint(&b_ids) || are_conflicting(&a_event, &b_event))
    }

    /// Whether two deploy chains share a deploy id — duplicate-deploy arbitration, independent of
    /// event-log interference and of ancestry.
    fn shares_deploy_id(a: &DeployChainIndex, b: &DeployChainIndex) -> bool {
        let a_ids: BTreeSet<&Vec<u8>> = a.deploys_with_cost.iter().map(|x| &x.id).collect();
        let b_ids: BTreeSet<&Vec<u8>> = b.deploys_with_cost.iter().map(|x| &x.id).collect();
        !a_ids.is_disjoint(&b_ids)
    }

    /// Whether two deploy chains conflict (port of `deploysAreConflicting`).
    pub fn deploys_are_conflicting(a: &DeployChainIndex, b: &DeployChainIndex) -> bool {
        Self::shares_deploy_id(a, b) || are_conflicting(&a.event_log_index, &b.event_log_index)
    }

    /// Build a deploy chain from its member deploys + pre/post state (port of
    /// `DeployChainIndex.apply`).
    pub async fn apply<C, P, A, K>(
        host_block: Blake2b256Hash,
        deploys: &BTreeSet<DeployIndex>,
        cost_moves: BTreeMap<Vec<u8>, CostMoves>,
        executor: String,
        pre_state_hash: Blake2b256Hash,
        post_state_hash: Blake2b256Hash,
        history_repository: &HistoryRepository<C, P, A, K>,
        native_effects: Vec<NativeStoreAction>,
        first_deploy_ordinal: u32,
        native_ordinals: BTreeMap<(u8, Blake2b256Hash), u32>,
    ) -> Result<DeployChainIndex, String>
    where
        C: Serialize<C> + Send + Sync + 'static,
        P: Serialize<P> + Send + Sync + 'static,
        A: Serialize<A> + Send + Sync + 'static,
        K: Serialize<K> + Send + Sync + 'static,
    {
        let deploys_with_cost: BTreeSet<DeployIdWithCost> = deploys
            .iter()
            .map(|d| DeployIdWithCost {
                id: d.deploy_id.clone(),
                cost: d.cost,
            })
            .collect();
        let mut event_log_index = EventLogIndex::empty();
        for d in deploys {
            event_log_index = EventLogIndex::combine(&event_log_index, &d.event_log_index)?;
        }

        let pre_reader = history_repository.get_history_reader(pre_state_hash).await;
        let pre_binary = pre_reader.reader_binary();
        let post_reader = history_repository.get_history_reader(post_state_hash).await;
        let post_binary = post_reader.reader_binary();

        let state_changes =
            StateChange::apply(pre_binary.as_ref(), post_binary.as_ref(), &event_log_index).await?;

        Ok(DeployChainIndex {
            host_block,
            deploys_with_cost,
            pre_state_hash,
            post_state_hash,
            event_log_index,
            state_changes,
            cost_moves,
            executor,
            native_effects,
            first_deploy_ordinal,
            native_ordinals,
        })
    }
}

/// **A write that leaves a slot as it found it is not a write** (law 17e).
///
/// `NativeStore::put` records a `Put` even when the bytes equal what the pre-state already holds.
/// The trie ends at the same value, so the block's post-state is unchanged — but `NativeRelations`
/// keys conflicts on the **slots a chain wrote**, and the distinction is not harmless there. The
/// armed liveness prelude rewrites `pos:slash-votes`, `pos:vote-windows` and `pos:liveness` at every
/// advancing boundary; a boundary that rewrote an unchanged leaf therefore became a conflict partner
/// of every concurrent user chain that did write it. When that boundary is finalised and the user
/// chain is not, `incompatible_with_final` (`sdk/src/dag/merging.rs:54-72`) forces the user chain out
/// and its deploy's effect dies with a boundary that changed nothing (C344's exact-threshold arm:
/// `casper/src/merging.rs::a_finalized_boundary_noop_does_not_reject_a_concurrent_ballot`).
///
/// The filter belongs **where a chain index is built**, not in the store: `BlockIndex::apply` trusts a
/// stored sidecar when it has one, and a store-level filter would make an old sidecar and a
/// regenerated one disagree about the same block's slots after a rolling upgrade. Filtering here
/// normalises both to the effective set, so indexing is idempotent.
///
/// Ordinals are walked in deploy order against a local view seeded from the block pre-state, so a
/// later deploy that restores a value an earlier deploy changed is kept. Values are compared as
/// `Option<Vec<u8>>`: a `Put` is `Some`, a `Delete` is `None`.
///
/// `moved_by_cost` names the vaults this block's cost accounting moved. The local view does not hold
/// those moves, so for these slots "equal to the pre-state" does not mean "unchanged": a deploy that
/// pays a vault back exactly what an earlier deploy was charged has written it, and dropping that
/// write loses the payment (issue #825). Their writes are always kept.
pub async fn effective_native_effects<C, P, A, K>(
    history_repository: &HistoryRepository<C, P, A, K>,
    pre_state_hash: Blake2b256Hash,
    effects: BlockNativeEffects,
    moved_by_cost: &BTreeSet<(u8, Blake2b256Hash)>,
) -> Result<BlockNativeEffects, String>
where
    C: Serialize<C> + Send + Sync + 'static,
    P: Serialize<P> + Send + Sync + 'static,
    A: Serialize<A> + Send + Sync + 'static,
    K: Serialize<K> + Send + Sync + 'static,
{
    let reader = history_repository.get_native_reader(pre_state_hash).await;
    // The value each slot holds in the block pre-state or after an earlier ordinal's write. A
    // missing entry means "not consulted yet", not "absent": an absolute `Delete` of a slot the
    // pre-state already lacks is a no-op too, and the pre-state is what says so.
    let mut current: BTreeMap<(u8, Blake2b256Hash), Option<Vec<u8>>> = BTreeMap::new();
    let mut effective: BTreeMap<u32, Vec<NativeStoreAction>> = BTreeMap::new();
    for (ordinal, actions) in effects.into_map() {
        let mut kept = Vec::new();
        for action in actions {
            let slot = action.slot();
            let after = match &action {
                NativeStoreAction::Put { value, .. } => Some(value.clone()),
                NativeStoreAction::Delete { .. } => None,
            };
            let before = match current.get(&slot) {
                Some(value) => value.clone(),
                None => reader.get_native(slot.0, slot.1).await?,
            };
            current.insert(slot, after.clone());
            if before != after || moved_by_cost.contains(&slot) {
                kept.push(action);
            }
        }
        if !kept.is_empty() {
            effective.insert(ordinal, kept);
        }
    }
    Ok(BlockNativeEffects::from_map(effective))
}

/// The index of a block: its deploy chains (port of `BlockIndex`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlockIndex {
    pub block_hash: BlockHash,
    /// The block's deploy chains, `Arc`-shared.
    ///
    /// A `DeployChainIndex` carries an `EventLogIndex` (sets of produces and consumes) and a
    /// `StateChange`, so it is a large value — and the merge path does not merely read chains, it
    /// copies them into *sets keyed by chain*: the conflict and final scope sets, the
    /// accepted/rejected-against-the-finally sets, the mergeable-diff map, and every set and map the
    /// SDK's `resolve_conflict_set`, `compute_rejection_options` and relation maps build on top of
    /// those. Sharing makes each of those copies a refcount bump. Measured under a devnet fork storm
    /// (#117), that copy traffic was the dominant allocation site: a heap profile put
    /// `resolve_conflict_set`'s `BTreeMap::clone` at 99,982 allocations against a 35 MiB peak.
    ///
    /// Safe because a chain index is immutable once built, and every comparison the port relies on is
    /// preserved: `Ord` delegates to the inner `(host_block, post_state_hash)`, and `Eq`/`Hash` to
    /// the inner `deploys_with_cost`, exactly as they do for the owned value.
    pub deploy_chains: Vec<Arc<DeployChainIndex>>,
}

impl BlockIndex {
    /// Build an `EventLogIndex` from a deploy's events against the pre-state (port of
    /// `BlockIndex.createEventLogIndex`).
    pub async fn create_event_log_index<C, P, A, K>(
        events: &[Event],
        history_repository: &HistoryRepository<C, P, A, K>,
        pre_state_hash: Blake2b256Hash,
        mergeable_chs: NumberChannelsDiff,
    ) -> Result<EventLogIndex, String>
    where
        C: Serialize<C> + Send + Sync + 'static,
        P: Serialize<P> + Send + Sync + 'static,
        A: Serialize<A> + Send + Sync + 'static,
        K: Serialize<K> + Send + Sync + 'static,
    {
        let pre_reader = history_repository.get_history_reader(pre_state_hash).await;
        let rspace_events: Vec<REvent> = events.iter().map(to_rspace_event).collect();

        // Collect the distinct produces referenced by the trace to resolve the two pre-state
        // predicates (`produceExistsInPreState` and `produceTouchesPreStateJoin`).
        let mut produces: BTreeSet<Produce> = BTreeSet::new();
        for e in &rspace_events {
            match e {
                REvent::Produce(p) => {
                    produces.insert(p.clone());
                }
                REvent::Comm(c) => {
                    for p in &c.produces {
                        produces.insert(p.clone());
                    }
                }
                REvent::Consume(_) => {}
            }
        }

        let mut exists_in_pre_state: BTreeSet<Produce> = BTreeSet::new();
        let mut touches_pre_state_join: BTreeSet<Produce> = BTreeSet::new();
        for p in &produces {
            let data = pre_reader
                .get_data(p.channels_hash)
                .await
                .map_err(|e| e.to_string())?;
            if data.iter().any(|d| d.source == *p) {
                exists_in_pre_state.insert(p.clone());
            }
            let joins = pre_reader
                .get_joins(p.channels_hash)
                .await
                .map_err(|e| e.to_string())?;
            if joins.iter().any(|j| j.len() > 1) {
                touches_pre_state_join.insert(p.clone());
            }
        }

        Ok(EventLogIndex::apply(
            &rspace_events,
            |p| exists_in_pre_state.contains(p),
            |p| touches_pre_state_join.contains(p),
            mergeable_chs,
        ))
    }

    /// Build a `BlockIndex` from the processed deploys + mergeable-channel data (port of
    /// `BlockIndex.apply`).
    #[allow(clippy::too_many_arguments)]
    pub async fn apply<C, P, A, K>(
        block_hash: BlockHash,
        usr_processed_deploys: &[ProcessedDeploy],
        sys_processed_deploys: &[ProcessedSystemDeploy],
        pre_state_hash: Blake2b256Hash,
        post_state_hash: Blake2b256Hash,
        history_repository: &HistoryRepository<C, P, A, K>,
        mergeable_chan_data: &[NumberChannelsDiff],
        effects: BlockNativeEffects,
        executor: String,
    ) -> Result<BlockIndex, String>
    where
        C: Serialize<C> + Send + Sync + 'static,
        P: Serialize<P> + Send + Sync + 'static,
        A: Serialize<A> + Send + Sync + 'static,
        K: Serialize<K> + Send + Sync + 'static,
    {
        let usr_count = usr_processed_deploys.len();
        let deploy_count = usr_count + sys_processed_deploys.len();
        let mrg_count = mergeable_chan_data.len();
        if deploy_count != mrg_count {
            return Err(format!(
                "Cache of mergeable channels ({mrg_count}) doesn't match deploys count ({deploy_count})."
            ));
        }

        let (usr_mergeable, sys_mergeable) = mergeable_chan_data.split_at(usr_count);

        let mut deploy_indices: BTreeSet<DeployIndex> = BTreeSet::new();
        // **Where each indexed deploy sits in the block's list** (#280): its position in
        // `state.deploys` followed by `state.system_deploys`. The native sidecar is keyed by it, so
        // this is what lets a slot's write be placed on the chain that carries its deploy.
        let mut ordinal_of: BTreeMap<Vec<u8>, u32> = BTreeMap::new();

        // User deploy indices (failed deploys are skipped).
        for (i, (d, merge_chs)) in usr_processed_deploys
            .iter()
            .zip(usr_mergeable.iter())
            .enumerate()
        {
            if d.is_failed {
                continue;
            }
            let ordinal = u32::try_from(i)
                .map_err(|_| "more deploys than a u32 ordinal can name".to_string())?;
            ordinal_of.insert(d.deploy.sig.clone(), ordinal);
            let event_log_index = Self::create_event_log_index(
                &d.deploy_log,
                history_repository,
                pre_state_hash,
                merge_chs.clone(),
            )
            .await?;
            deploy_indices.insert(DeployIndex {
                deploy_id: d.deploy.sig.clone(),
                cost: i64::try_from(d.cost.cost).map_err(|e| e.to_string())?,
                event_log_index,
            });
        }

        // **The cost-accounting moves, per deploy** (AUDIT C207). Three pure functions of the deploy
        // and the cost the block recorded for it — which is exactly why a merge can re-apply them
        // instead of a block's native sidecar carrying the values, and why only these numbers travel
        // on the chain.
        //
        // **A failed deploy is not skipped, and must not be.** `is_failed` does not say "the charge
        // never happened": a deploy that ran out of phlo *was* charged, refunded nothing and burned
        // it all, and its moves have to be composed like any other's — dropping them would destroy
        // the REV it burned. The case where the charge really did not happen — `pre_charge` found the
        // vault short — is the one that needs no special case: that deploy is recorded with
        // `cost: 0`, so its refund is the whole charge and all three moves below are exactly zero.
        let mut cost_moves: BTreeMap<Vec<u8>, CostMoves> = BTreeMap::new();
        for (i, d) in usr_processed_deploys.iter().enumerate() {
            let ordinal = u32::try_from(i)
                .map_err(|_| "more deploys than a u32 ordinal can name".to_string())?;
            let Some(charge) = d.deploy.data.total_phlo_charge() else {
                continue;
            };
            // The vault the charge comes from and the refund goes to is the deployer's own address —
            // the same derivation `pre_charge` and `refund` use, so the merge and the block agree
            // about which leaf moves without either carrying the address.
            let Some(deployer) =
                RevAddress::from_public_key(&PublicKey::new(d.deploy.deployer.clone()))
                    .map(|a| a.to_base58())
            else {
                continue;
            };
            cost_moves.insert(
                d.deploy.sig.clone(),
                CostMoves {
                    deployer,
                    charge: i64::from(charge),
                    refund: i64::from(d.refund_amount()),
                    burned: i64::from(d.burned_amount()),
                    ordinal,
                },
            );
        }

        // System deploy indices (only `Succeeded` blocks contribute).
        for (i, (sd, merge_chs)) in sys_processed_deploys
            .iter()
            .zip(sys_mergeable.iter())
            .enumerate()
        {
            let sys_ordinal = u32::try_from(usr_count + i)
                .map_err(|_| "more deploys than a u32 ordinal can name".to_string())?;
            let (id, log) = match sd {
                ProcessedSystemDeploy::Succeeded {
                    event_list,
                    system_deploy: SystemDeployData::Slash { .. },
                } => (sys_deploy_id(&block_hash, 1), event_list),
                ProcessedSystemDeploy::Succeeded {
                    event_list,
                    system_deploy: SystemDeployData::CloseBlock,
                } => (sys_deploy_id(&block_hash, 2), event_list),
                ProcessedSystemDeploy::Succeeded {
                    event_list,
                    system_deploy: SystemDeployData::Empty,
                } => (sys_deploy_id(&block_hash, 3), event_list),
                // **Index 4 was `SystemDeployData::RecordSpoke`** (B4, #150), retired with the variant
                // it named. It is not reused: the index is a fold position, and a retired one staying
                // vacant is cheaper to read than a kind that silently inherited a number. A block from
                // before the retirement decodes its field 3 as `Empty` and takes the arm above, which
                // is why that block is refused at replay rather than merged under a stale id.
                ProcessedSystemDeploy::Failed { .. } => continue,
            };
            let event_log_index = Self::create_event_log_index(
                log,
                history_repository,
                pre_state_hash,
                merge_chs.clone(),
            )
            .await?;
            ordinal_of.insert(id.clone(), sys_ordinal);
            deploy_indices.insert(DeployIndex {
                deploy_id: id,
                cost: 0,
                event_log_index,
            });
        }

        // Deploys in a block execute sequentially, so there are only dependencies (no conflicts).
        let dependency_map = compute_dependency_map(&deploy_indices, &deploy_indices, |l, r| {
            depends(&l.event_log_index, &r.event_log_index)
        });
        let deploy_chains =
            compute_greedy_non_intersecting_branches(&deploy_indices, &dependency_map);

        // **A write that changes nothing is not a write** (law 17e). The sidecar records what the
        // store recorded, and the store records an unchanged `Put`; filtering here is what keeps a
        // boundary's equal rewrite out of its chain's slot set, and it is idempotent across stored
        // and regenerated sidecars. It runs before placement: the refusal below is about placing
        // **writes**, so an effect that writes nothing has nothing to place.
        let mut moved_by_cost: BTreeSet<(u8, Blake2b256Hash)> = BTreeSet::new();
        for moves in cost_moves.values().filter(|m| m.charge != 0) {
            moved_by_cost.extend([
                (
                    rchain_rspace::native_store::PREFIX_VAULT,
                    vault_key(&moves.deployer),
                ),
                (
                    rchain_rspace::native_store::PREFIX_VAULT,
                    vault_key(&executor),
                ),
                (rchain_rspace::native_store::PREFIX_POS, pos_vault_key()),
            ]);
        }
        let effects =
            effective_native_effects(history_repository, pre_state_hash, effects, &moved_by_cost)
                .await?;
        let host_block = Blake2b256Hash::from_bytes(*block_hash.as_bytes());
        let mut chains = Vec::new();
        let mut placed: BTreeSet<u32> = BTreeSet::new();
        for chain in &deploy_chains {
            // Each chain carries the moves of **its own** deploys, so a rejected chain's cost
            // accounting is dropped with it rather than applied by another chain's acceptance.
            let chain_moves: BTreeMap<Vec<u8>, CostMoves> = chain
                .iter()
                .filter_map(|d| {
                    cost_moves
                        .get(&d.deploy_id)
                        .map(|m| (d.deploy_id.clone(), m.clone()))
                })
                .collect();
            // **And its own native writes** (#280). Every deploy of this chain contributes the
            // actions recorded under its ordinal, **in ordinal order** (`chain` iterates by deploy id,
            // which is a signature and says nothing about when the deploy ran), so a chain's native
            // set is exactly what its deploys wrote and its last value for a slot is the newest.
            let ordinals: BTreeSet<u32> = chain
                .iter()
                .filter_map(|d| ordinal_of.get(&d.deploy_id).copied())
                .collect();
            let mut native_effects: Vec<NativeStoreAction> = Vec::new();
            let mut native_ordinals: BTreeMap<(u8, Blake2b256Hash), u32> = BTreeMap::new();
            for ordinal in &ordinals {
                placed.insert(*ordinal);
                for action in effects.of_deploy(*ordinal) {
                    native_ordinals.insert(action.slot(), *ordinal);
                    native_effects.push(action.clone());
                }
            }
            let first_deploy_ordinal = ordinals
                .first()
                .copied()
                .ok_or_else(|| "a deploy chain with no indexed deploy".to_string())?;
            chains.push(Arc::new(
                DeployChainIndex::apply(
                    host_block,
                    chain,
                    chain_moves,
                    executor.clone(),
                    pre_state_hash,
                    post_state_hash,
                    history_repository,
                    native_effects,
                    first_deploy_ordinal,
                    native_ordinals,
                )
                .await?,
            ));
        }

        // **A failed deploy's cost accounting still has to be composed** (C417). Failed deploys
        // are not indexed (`deploy_indices` skips `is_failed`, as the Scala's `filterNot(isFailed)`
        // does) and their body effects are reverted — but `pre_charge`, `refund` and `pay_executor`
        // ran, and the block's own post-state contains them. Without a chain the `cost_moves`
        // entries built above were attached to nothing and a merge dropped the charge, the burn
        // and the producer's fee: the deploy was free. Each failed deploy with non-zero moves
        // therefore gets a carrier chain of its own — an empty event log and empty state change,
        // so it has no conflict or dependency edge (`are_conflicting` over an empty index is false
        // and `depends` needs an overlap) and is kept or rejected with its host's chains (a fork
        // block's rejection reaches it through the fork set). This does not add it to
        // `deploy_indices`: it takes no part in the conflict relation.
        for (i, d) in usr_processed_deploys.iter().enumerate() {
            if !d.is_failed {
                continue;
            }
            let Some(moves) = cost_moves.get(&d.deploy.sig) else {
                continue;
            };
            if moves.charge == 0 && moves.refund == 0 && moves.burned == 0 {
                continue;
            }
            let ordinal = u32::try_from(i)
                .map_err(|_| "more deploys than a u32 ordinal can name".to_string())?;
            let cost = i64::try_from(d.cost.cost).map_err(|e| e.to_string())?;
            let chain_moves: BTreeMap<Vec<u8>, CostMoves> =
                BTreeMap::from([(d.deploy.sig.clone(), moves.clone())]);
            chains.push(Arc::new(
                DeployChainIndex::apply(
                    host_block,
                    &BTreeSet::from([DeployIndex {
                        deploy_id: d.deploy.sig.clone(),
                        cost,
                        event_log_index: EventLogIndex::empty(),
                    }]),
                    chain_moves,
                    executor.clone(),
                    pre_state_hash,
                    post_state_hash,
                    history_repository,
                    Vec::new(),
                    ordinal,
                    BTreeMap::new(),
                )
                .await?,
            ));
        }

        // **Every attributed effect is placed, or the index is refused** (#280). "Attributed to a
        // deploy that has no chain" is not a state this build can carry: the alternative — filing it
        // under the block — is the representation the defect lived in. The case is expected
        // unreachable (a failed deploy's effects are reverted before the drain, and a failed deploy
        // gets no index), and it is an `Err` rather than a silent omission precisely because
        // "expected unreachable" is a claim and not a proof.
        let unplaced: Vec<u32> = effects.ordinals().filter(|o| !placed.contains(o)).collect();
        if !unplaced.is_empty() {
            return Err(format!(
                "the sidecar of block {} attributes native effects to deploy ordinal(s) {unplaced:?}, \
                 which carry no chain — they cannot be placed, and filing them under the block is the \
                 representation #280 removed",
                block_hash.to_hex()
            ));
        }

        Ok(BlockIndex {
            block_hash,
            deploy_chains: chains,
        })
    }
}

/// Build the system-deploy id as `blockHash ++ prefix` (port of `blockHash.concat(SYS_*_DEPLOY_ID)`).
fn sys_deploy_id(block_hash: &BlockHash, prefix: u8) -> Vec<u8> {
    let mut id = block_hash.as_bytes().to_vec();
    id.push(prefix);
    id
}

/// **A system deploy is not a user deploy.** Its id is `blockHash ++ prefix` (33 bytes: 32-byte
/// block hash plus `1` Slash, `2` CloseBlock, `3` Empty); a user deploy id is a 32-byte
/// Blake2b-256. A finaliser's `rejected_deploys` can name a close chain, and the merge's rejection
/// test reads a chain's first deploy id — so propagating a system id would reject a
/// consensus-mandated close chain and drop its native writes (C344: the liveness anchor).
pub fn is_system_deploy_id(id: &[u8]) -> bool {
    id.len() == 33 && matches!(id[32], 1..=3)
}

/// The closure a cost-accounting refusal would drop, or `None` when it contains a system deploy.
///
/// `with_dependencies` returns the **dependents** of the offending chains, not just the hosts, so
/// testing the hosts alone would drop a consensus-mandated close chain that happens to descend from
/// the unfundable one (C344). The decision is separated from the merge loop so it can be tested with
/// a synthetic dependency graph.
fn refusal_closure(
    offending: &BTreeSet<Arc<DeployChainIndex>>,
    dependency_map: &BTreeMap<Arc<DeployChainIndex>, BTreeSet<Arc<DeployChainIndex>>>,
) -> Option<BTreeSet<Arc<DeployChainIndex>>> {
    let forced = rchain_sdk::dag::merging::with_dependencies(offending, dependency_map);
    if forced.iter().any(|chain| {
        chain
            .deploys_with_cost
            .iter()
            .any(|d| is_system_deploy_id(&d.id))
    }) {
        None
    } else {
        Some(forced)
    }
}

/// The in-memory block-index cache (port of `BlockIndex.cache`).
///
/// Entries are `Arc`-shared rather than owned. A `BlockIndex` holds a `Vec<DeployChainIndex>` and each
/// of those holds an `EventLogIndex` — sets of produces and consumes — so an entry is kilobytes to
/// megabytes, and this cache is read on *every* block validated and every block proposed: the merge
/// asks for each block of its conflict and final scopes, and a hit used to deep-copy the whole index.
/// Measured under a devnet fork storm (#117): ~750 requests over one stall with 711 of them hits, and
/// a heap profile put `DeployChainIndex::clone`/`Vec::clone` under this frame among the largest
/// allocating sites. Sharing is safe because an index is immutable once built.
/// Provisional entry-retention limit independent of finality. The 2026-09-29 restart logged 250
/// cached indices 30 seconds before a global OOM kill. That correlation does not establish the cache
/// as the cause, and the 43-chain merge scope in #117 does not measure the number of block indices.
/// Retaining at most 64 entries bounds this cache's references, not process RSS: individual indices
/// can be large and in-flight users hold their own `Arc`. Evicted indices are recomputed; the miss
/// cost and memory envelope still require measurement under the same controlled campaign.
const BLOCK_INDEX_CACHE_MAX_ENTRIES: usize = 64;

#[derive(Default)]
struct BlockIndexCache {
    entries: BTreeMap<BlockHash, Arc<BlockIndex>>,
    insertion_order: VecDeque<BlockHash>,
}

impl BlockIndexCache {
    fn get(&mut self, hash: &BlockHash) -> Option<Arc<BlockIndex>> {
        let index = self.entries.get(hash).map(Arc::clone)?;
        // Tiny (<=64) LRU queue: keep the blocks merges are actually reusing resident instead of
        // evicting a hot old entry merely because it was inserted before a cold one.
        self.insertion_order.retain(|queued| queued != hash);
        self.insertion_order.push_back(*hash);
        Some(index)
    }

    /// Insert one immutable index and evict the least-recently-used cached entries until the hard
    /// bound holds. Cache order is not consensus state, and unlike a finality-derived prune this
    /// bound keeps working while finality is stalled.
    fn insert(&mut self, hash: BlockHash, index: Arc<BlockIndex>) -> usize {
        self.entries.insert(hash, index);
        self.insertion_order.retain(|queued| queued != &hash);
        self.insertion_order.push_back(hash);

        let mut evicted = 0usize;
        while self.entries.len() > BLOCK_INDEX_CACHE_MAX_ENTRIES {
            let Some(oldest) = self.insertion_order.pop_front() else {
                break;
            };
            if self.entries.remove(&oldest).is_some() {
                evicted += 1;
            }
        }
        evicted
    }

    fn remove_many(&mut self, hashes: &[BlockHash]) -> usize {
        let before = self.entries.len();
        for hash in hashes {
            self.entries.remove(hash);
        }
        if self.entries.len() != before {
            let entries = &self.entries;
            self.insertion_order
                .retain(|hash| entries.contains_key(hash));
        }
        before - self.entries.len()
    }

    fn len(&self) -> usize {
        self.entries.len()
    }
}

static BLOCK_INDEX_CACHE: OnceLock<Mutex<BlockIndexCache>> = OnceLock::new();

async fn get_block_unsafe(
    block_store: &BlockStore,
    hash: &BlockHash,
) -> Result<BlockMessage, String> {
    let mut vals = block_store.get(&[*hash]).await?;
    vals.pop()
        .flatten()
        .ok_or_else(|| format!("missing block {}", hash.to_hex()))
}

impl BlockIndex {
    /// Load (or compute + cache) a block index (port of `BlockIndex.getBlockIndex`).
    ///
    /// `fringe_state_hash` is the state hash of the last finalised fringe as of `block_hash`, and only
    /// the sidecar-regeneration path below uses it: that path *replays* the block, and a replay of a
    /// block that closes an epoch needs the value its close deploy anchored the next seed to. It is a
    /// parameter rather than a DAG read because the callers differ in what they have — validation has
    /// the value it just computed from the merge, and the node's indexing loops have the DAG.
    pub async fn get_block_index(
        runtime: &RuntimeManager,
        dag: &dyn BlockDagStorage,
        block_store: &BlockStore,
        block_hash: BlockHash,
        fringe_state_hash: Blake2b256Hash,
    ) -> Result<Arc<BlockIndex>, String> {
        INDEX_CALLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let cache = BLOCK_INDEX_CACHE.get_or_init(|| Mutex::new(BlockIndexCache::default()));
        if let Some(idx) = cache.lock().unpoison().get(&block_hash) {
            // A hit is a refcount bump, not a copy: see the cache's own comment.
            return Ok(idx);
        }

        let block = get_block_unsafe(block_store, &block_hash).await?;
        let sender = block.sender.as_bytes().to_vec();
        let pre_state_hash = Blake2b256Hash::from_byte_array(block.pre_state_hash.as_bytes());
        let post_state_hash = Blake2b256Hash::from_byte_array(block.post_state_hash.as_bytes());
        let mergeable_result = runtime
            .load_mergeable_channels(
                post_state_hash.as_bytes(),
                &sender,
                i64::from(block.seq_num),
            )
            .await;
        let native_recorded = runtime
            .load_native_changes(
                post_state_hash.as_bytes(),
                &sender,
                i64::from(block.seq_num),
            )
            .await?;
        // Both sidecars are needed: mergeable channels to rebuild the tuple-space effects, native
        // changes to re-apply the effects the merge cannot see (issue #74). If either is missing -
        // an LFS-restored or deep-replayed block, or a block indexed before the native sidecar
        // existed - replay the block once to reproduce both, and persist them so the next lookup is
        // a read. A store error on the mergeable read is still a store error.
        let (mergeable_chs, native_record) = match mergeable_result {
            Ok(channels) => match native_recorded {
                Some(native) => (channels, native),
                None => {
                    regenerate_sidecars(
                        runtime,
                        dag,
                        block_store,
                        &block,
                        &sender,
                        pre_state_hash,
                        post_state_hash,
                        fringe_state_hash,
                    )
                    .await?
                }
            },
            Err(err) if err.starts_with("Mergeable store invalid state hash") => {
                regenerate_sidecars(
                    runtime,
                    dag,
                    block_store,
                    &block,
                    &sender,
                    pre_state_hash,
                    post_state_hash,
                    fringe_state_hash,
                )
                .await?
            }
            Err(err) => return Err(err),
        };
        // **A record written before attribution existed is a re-index, not a value** (#280). Its
        // effects belong to the block as a whole, so attaching them to the deploys that made them is
        // impossible — reading it as though they could be attached is the representation this fix
        // removes. A *nonempty* legacy record is therefore regenerated (the replay writes an attributed
        // one) and counted, so the migration is visible rather than silent; an *empty* one is accepted,
        // because there is no effect to mis-attribute.
        let (mergeable_chs, native_effects) = match native_record {
            SidecarRecord::Attributed(effects) => (mergeable_chs, effects),
            SidecarRecord::LegacyUnattributed(actions) if actions.is_empty() => {
                (mergeable_chs, BlockNativeEffects::empty())
            }
            SidecarRecord::LegacyUnattributed(actions) => {
                LEGACY_SIDECARS_REGENERATED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let (channels, record) = regenerate_sidecars(
                    runtime,
                    dag,
                    block_store,
                    &block,
                    &sender,
                    pre_state_hash,
                    post_state_hash,
                    fringe_state_hash,
                )
                .await?;
                match record {
                    SidecarRecord::Attributed(effects) => (channels, effects),
                    other => {
                        return Err(format!(
                            "the sidecar regenerated for block {} is still not attributed ({other:?}), \
                             and its {} action(s) cannot be placed",
                            block.block_hash.to_hex(),
                            actions.len()
                        ))
                    }
                }
            }
        };

        // The producer's share is paid to the **block's own signed sender** — `pay_executor` reads it
        // off the runtime's block data on both paths, so the index carries the same address rather
        // than letting a merge re-derive it from anything else.
        let executor =
            RevAddress::from_public_key(&PublicKey::new(block.sender.as_bytes().to_vec()))
                .map(|a| a.to_base58())
                .ok_or_else(|| {
                    format!(
                        "block {} has no derivable REV address for its sender",
                        block.block_hash.to_hex()
                    )
                })?;
        // **The attributed set goes to the index as it is** (#280): `BlockIndex::apply` places every
        // deploy's actions on the chain that carries it and refuses anything it cannot place, so the
        // block-level set the index used to hold is not a value that reaches the merge any more.
        let index = BlockIndex::apply(
            block.block_hash,
            &block.state.deploys,
            &block.state.system_deploys,
            pre_state_hash,
            post_state_hash,
            runtime.get_history_repo(),
            &mergeable_chs,
            native_effects,
            executor,
        )
        .await?;

        let shared = Arc::new(index);
        let (cache_len, capacity_evicted) = {
            let mut guard = cache.lock().unpoison();
            let capacity_evicted = guard.insert(block_hash, Arc::clone(&shared));
            (guard.len() as u64, capacity_evicted as u64)
        };
        if capacity_evicted > 0 {
            INDEX_CACHE_CAPACITY_EVICTED
                .fetch_add(capacity_evicted, std::sync::atomic::Ordering::Relaxed);
        }
        INDEX_CACHE_LEN.store(cache_len, std::sync::atomic::Ordering::Relaxed);
        Ok(shared)
    }

    /// Remove cached block indices for `hashes` (port of `BlockIndex.cache.remove` in `pruneDiff`).
    ///
    /// The cache is advisory: a pruned entry is simply recomputed on the next `get_block_index`, so
    /// pruning is always safe (it never affects correctness, only recomputation cost). This bounds
    /// the otherwise-unbounded in-memory cache as the fringe finalizes.
    pub fn prune_cache(hashes: &[BlockHash]) {
        let Some(cache) = BLOCK_INDEX_CACHE.get() else {
            return;
        };
        let mut guard = cache.lock().unpoison();
        let pruned = guard.remove_many(hashes);
        // The oracle logs this (`Pruned N merging indices, new size: M`) and the port did not, which is
        // part of why the cache's growth was invisible (#60).
        if pruned > 0 {
            INDEX_CACHE_PRUNED.fetch_add(pruned as u64, std::sync::atomic::Ordering::Relaxed);
        }
        INDEX_CACHE_LEN.store(guard.len() as u64, std::sync::atomic::Ordering::Relaxed);
    }
}

/// Reproduce and persist a block's mergeable-channel **and** native-changes sidecars by replaying the
/// block from its own pre-state.
///
/// Called when either sidecar is missing: an LFS-restored or deep-replayed block, or one indexed
/// before the native sidecar existed. The replay is the same one validation runs, so it reproduces
/// both effects exactly; `replay_compute_state_with` persists them, and the native changes are read
/// back here for the index. The genesis (an empty block) has no deploys to replay, so both sidecars
/// are recorded empty - its native state is installed by `compute_genesis` outside the block, and the
/// genesis is never a merge parent.
async fn regenerate_sidecars(
    runtime: &RuntimeManager,
    dag: &dyn BlockDagStorage,
    block_store: &BlockStore,
    block: &BlockMessage,
    sender: &[u8],
    pre_state_hash: Blake2b256Hash,
    post_state_hash: Blake2b256Hash,
    fringe_state_hash: Blake2b256Hash,
) -> Result<(Vec<NumberChannelsDiff>, SidecarRecord), String> {
    let seq_num = i64::from(block.seq_num);
    if block.justifications.is_empty()
        && block.state.deploys.is_empty()
        && block.state.system_deploys.is_empty()
    {
        // A failed *cache* write must not fail indexing: the caller only needs the (empty) channels,
        // and the worst case is recomputing this block's index next start.
        if runtime
            .save_mergeable_channels(post_state_hash, sender, seq_num, &[], pre_state_hash)
            .await
            .is_err()
            || runtime
                .save_native_changes(
                    post_state_hash,
                    sender,
                    seq_num,
                    &BlockNativeEffects::empty(),
                )
                .await
                .is_err()
        {
            INDEX_REPLAY_SAVE_FAILURES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        return Ok((
            Vec::new(),
            SidecarRecord::Attributed(BlockNativeEffects::empty()),
        ));
    }
    // The expensive path in #60: a full replay of the block from its own pre-state, taken whenever a
    // sidecar is absent (a block that arrived by LFS restore or was deep-replayed, rather than
    // proposed locally). Count and time it - a start-up that does this for every block used to
    // advertise nothing at all.
    INDEX_REPLAY_FALLBACKS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let replay_started = std::time::Instant::now();
    // **The participation the epoch's absence rule reads** (B4, #150), derived on this arm only —
    // deriving it on every index lookup would put a fringe walk on the restart's hot path for a value
    // only a fallback replay consumes. It is the *same* derivation the merge that validated this block
    // performed (`participation_for_block`), and it has to be: the post-state comparison below refuses
    // a replay that computes anything else.
    let (participation, layer_missing) =
        crate::multi_parent_casper::close_inputs_for_block(dag, block_store, runtime, block)
            .await?;
    let forked = runtime.fork_block_replay_runtime(pre_state_hash).await?;
    let rand = BlockRandomSeed::random_generator_from_block(block).map_err(|e| e.to_string())?;
    let with_cost_accounting = !block.justifications.is_empty();
    let (computed, channels) = runtime
        .replay_compute_state_with(
            &forked,
            &pre_state_hash,
            &block.state.deploys,
            &block.state.system_deploys,
            &rand,
            BlockData::from_block(block),
            &fringe_state_hash,
            &participation,
            &layer_missing,
            with_cost_accounting,
            // Genesis PoS descriptors; consumed only on the genesis replay path
            // (`is_genesis_pre_state`). See `interpreter_util.rs`.
            runtime.genesis_pos(),
            // The genesis vault balances, and only for the genesis. The claim that stood here —
            // "this is always non-genesis block replay" — is what AUDIT C46 falsified on a
            // 3-validator devnet: the genesis is what the finalized fringe points at when a validator
            // joins, and that validator is the one whose indexing takes this branch. Its replay
            // computes a different post-state without the balances (they are installed natively,
            // outside the block's deploys) and then refuses block #0 forever.
            if is_genesis_pre_state(&pre_state_hash) {
                runtime.genesis_vaults()
            } else {
                &[]
            },
        )
        .await
        .map_err(|e| {
            format!(
                "failed to regenerate mergeable channels for block {}: {e:?}",
                block.block_hash.to_hex()
            )
        })?;
    if computed != post_state_hash {
        return Err(format!(
            "regenerated mergeable channels for block {} but replay computed {} instead of {}",
            block.block_hash.to_hex(),
            computed.to_hex(),
            post_state_hash.to_hex()
        ));
    }
    // `replay_compute_state_with` already persisted both sidecars; read the native changes back for
    // the index the caller is building.
    // The sidecar's half — the block's own writes; cost accounting is re-derived by the merge (AUDIT
    // C207), so a regenerated sidecar must omit it exactly as a played one does, or the two would
    // disagree about what a block's effects are.
    // **The sidecar's half, now attributed** (#280): `from_drain` refuses a write with no deploy to
    // key it by, so a replay that produced one reports it rather than filing it under the block.
    let native_effects = BlockNativeEffects::from_drain(&forked.last_native_drain())?;
    INDEX_REPLAY_MILLIS.fetch_add(
        replay_started.elapsed().as_millis() as u64,
        std::sync::atomic::Ordering::Relaxed,
    );
    Ok((channels, SidecarRecord::Attributed(native_effects)))
}

/// **The cost-accounting moves of the accepted deploys, composed into absolute vault writes** (AUDIT
/// C207).
///
/// `pre_charge`, `refund` and `pay_executor` are pure balance movements — a debit from one vault, a
/// credit to another, summing to zero per deploy — so unlike a block's other native writes they
/// *compose*: two accepted deploys' charges add, where two blocks' absolute snapshots of one slot
/// could only be resolved by rejecting one of them. That is what lets the merge apply them after the
/// fact rather than a block's sidecar carrying `pos:vault` — which is what made every user-deploy
/// block overlap every concurrent sibling on that one slot, and, by the whole-block rejection rule,
/// silently discard the deploy's own native writes with it.
///
/// **Where a deploy wrote one of these slots itself** — a transfer or a `bond` debits the deployer's
/// own vault, a boundary credits `pos:vault` — the fold already holds that deploy's absolute value.
/// What is inside it is what had run by then, and the writer's position says what that is
/// (issue #825):
///
/// * the moves of every block the writer's block had seen, and of every earlier deploy of its own
///   block, are in it whole;
/// * of the writer's **own** moves only the charge is in it: `pre_charge` runs before the deploy, and
///   `refund` and `pay_executor` after it;
/// * the moves of later deploys of its block, and of blocks it had not seen, are not in it.
///
/// Only what is missing is added here. That is exactly the composition a sequential execution
/// reaches, and it is why the writer is needed and not only the winning value.
///
/// `changes` is the fold's absolute writes and is **edited in place**: a slot this composes onto is
/// replaced by the composed value, so the batch still holds one action per slot, which
/// `RadixHistory::process` requires.
async fn compose_cost_accounting(
    history_repository: &RhoHistoryRepository,
    base_state: Blake2b256Hash,
    accepted: &BTreeSet<Arc<DeployChainIndex>>,
    seen: impl Fn(&Blake2b256Hash, &Blake2b256Hash) -> bool,
    winners: &BTreeMap<(u8, Blake2b256Hash), NativeWriterAt>,
    changes: &mut BTreeMap<(u8, Blake2b256Hash), NativeStoreAction>,
    // **The chains whose spend the base cannot fund** (the 2026-11-23 halt). A refusal that names
    // them lets the merge reject those chains, the way it rejects any chain that cannot execute in
    // this view, instead of failing the whole merge and stopping the proposer. They are the chains
    // themselves and not their host blocks (#789): every block also hosts its own `CloseBlock`
    // chain, which spends from no user vault and must never be dropped (C344).
    refused_chains: &mut Vec<Arc<DeployChainIndex>>,
) -> Result<(), String> {
    let reader = history_repository.get_native_reader(base_state).await;
    let store: Arc<InMemNativeStore> = Arc::new(InMemNativeStore::new(reader));
    // The producer's share travels in consensus state (`PosParams`), so the merge reads it where
    // `pay_executor` reads it rather than carrying a copy on the chain.
    let native = NativeSystemState::new(Arc::clone(&store));
    let share = native.params().await?.executor_share;
    // **And the developer fee reserve (#655)**, read from the same base state for the same reason. A
    // chain whose genesis committed none has no leaf, and its composition is exactly what it was.
    let reserve = native.developer_reserve().await?;
    let developer_share = reserve
        .as_ref()
        .map(|r| r.share)
        .unwrap_or(NonNegI64::zero());

    // The moves are accumulated per slot first, because the *skip* decision is per (chain, slot):
    // two chains can contribute to one slot with only one of them seen by the fold's winner.
    let mut deltas: BTreeMap<(u8, Blake2b256Hash), (Option<String>, i64)> = BTreeMap::new();
    // **Which chains spent, per slot**, so a refusal can name the ones the base cannot fund.
    let mut spenders: BTreeMap<(u8, Blake2b256Hash), BTreeSet<Arc<DeployChainIndex>>> =
        BTreeMap::new();
    for chain in accepted {
        let host = chain.host_block;
        for moves in chain.cost_moves.values() {
            // `pay_executor`'s own arithmetic — the same function, so the two cannot compute different
            // amounts for one deploy (`fee_split` takes the products in `i128`).
            let burned = NonNegI64::try_from(moves.burned)
                .map_err(|e| format!("a deploy's burn is not an amount: {e}"))?;
            let (payment, reserved) = fee_split(burned, share, developer_share)?;
            let payment = i64::from(payment);
            let reserved = i64::from(reserved);
            // Each vault's move, as what `pre_charge` did before the deploy ran and what `refund` and
            // `pay_executor` did after it.
            let mut entries = vec![
                // The deployer pays the charge and is refunded what it did not burn.
                (
                    (
                        rchain_rspace::native_store::PREFIX_VAULT,
                        vault_key(&moves.deployer),
                    ),
                    Some(moves.deployer.clone()),
                    -moves.charge,
                    moves.refund,
                ),
                // The staking vault keeps what was burned, minus the producer's share of it and the
                // developer reserve's.
                (
                    (rchain_rspace::native_store::PREFIX_POS, pos_vault_key()),
                    None,
                    moves.charge,
                    -moves.refund - payment - reserved,
                ),
                // The block's own signed sender is paid for producing it.
                (
                    (
                        rchain_rspace::native_store::PREFIX_VAULT,
                        vault_key(&chain.executor),
                    ),
                    Some(chain.executor.clone()),
                    0,
                    payment,
                ),
            ];
            // The developer fee reserve's address is credited its share (#655). Like the producer's
            // vault it is an additive slot, so concurrent blocks compose on it rather than conflict.
            if let Some(reserve) = &reserve {
                entries.push((
                    (
                        rchain_rspace::native_store::PREFIX_VAULT,
                        vault_key(&reserve.address),
                    ),
                    Some(reserve.address.clone()),
                    0,
                    reserved,
                ));
            }
            for (slot, address, before, after) in entries {
                let delta = match winners.get(&slot) {
                    Some(writer) if writer.host == host => {
                        match writer.ordinal.cmp(&moves.ordinal) {
                            Ordering::Greater => 0,
                            Ordering::Equal => after,
                            Ordering::Less => before + after,
                        }
                    }
                    Some(writer) if seen(&writer.host, &host) => 0,
                    _ => before + after,
                };
                if delta == 0 {
                    continue;
                }
                if delta < 0 {
                    spenders.entry(slot).or_default().insert(Arc::clone(chain));
                }
                let entry = deltas.entry(slot).or_insert_with(|| (address, 0));
                entry.1 = entry
                    .1
                    .checked_add(delta)
                    .ok_or_else(|| format!("cost-accounting delta overflow on {slot:?}"))?;
            }
        }
    }

    for (slot, (address, delta)) in deltas {
        // What this slot's value is composed onto: the fold's absolute write when the batch already
        // holds one, otherwise the balance the base state holds.
        let current = match changes.get(&slot) {
            Some(NativeStoreAction::Put { value, .. }) => decode_balance(value)?,
            Some(NativeStoreAction::Delete { .. }) => 0,
            None => match &address {
                Some(a) => match store
                    .get(rchain_rspace::native_store::PREFIX_VAULT, &vault_key(a))
                    .await?
                {
                    Some(bytes) => decode_balance(&bytes)?,
                    None => 0,
                },
                None => match store
                    .get(rchain_rspace::native_store::PREFIX_POS, &pos_vault_key())
                    .await?
                {
                    Some(bytes) => decode_balance(&bytes)?,
                    None => 0,
                },
            },
        };
        // **`pre_charge`'s guard, applied to the state the merge is building.** A deploy's charge
        // was affordable where that deploy ran, but a *concurrent* deploy by the same payer is
        // invisible to it, and two of them can together exceed the vault. A balance cannot go
        // negative, so the merge refuses rather than inventing one: this is the fail-closed branch,
        // and it is reachable only when two accepted blocks each spent the same payer's REV without
        // seeing each other.
        let composed = current
            .checked_add(delta)
            .ok_or_else(|| format!("cost-accounting composition overflow on {slot:?}"))?;
        if composed < 0 {
            *refused_chains = spenders
                .get(&slot)
                .map(|chains| chains.iter().cloned().collect())
                .unwrap_or_default();
            return Err(format!(
                "cost accounting would take a vault to {composed}: the accepted deploys spend more \
                 than the merged state holds, and no sequential execution reaches this \
                 [slot prefix {} key {} address {:?} current {current} delta {delta} base_state {}]",
                slot.0,
                slot.1.to_hex(),
                address,
                base_state.to_hex(),
            ));
        }
        let value = NonNegI64::try_from(composed)
            .map_err(|e| format!("cost-accounting result is not a balance: {e}"))?;
        let action = match &address {
            Some(a) => vault_put_action(a, value),
            None => pos_vault_put_action(value),
        };
        changes.insert(slot, action);
    }
    Ok(())
}

/// A native balance leaf's payload as the `i64` it was written from (`write_balance`'s format).
fn decode_balance(bytes: &[u8]) -> Result<i64, String> {
    let arr: [u8; 8] = bytes.try_into().map_err(|_| {
        format!(
            "native balance leaf is {} bytes, expected the 8 of an i64",
            bytes.len()
        )
    })?;
    Ok(i64::from_le_bytes(arr))
}

/// **Which final-scope blocks were already rejected, by block — the merge's rejection lookup.**
///
/// The value for a final-scope block `h` is the union of the `rejected_deploys` of the blocks that
/// **finalised the fringe `h` belongs to**. That is what the retired `fringe-data` record held: the
/// record was keyed by `fringe_hash_of(fringe)` and its `rejected_deploys` was the join — a union —
/// of the `rejected_deploys` of the blocks that wrote it, i.e. the blocks `X` with `X.fringe` equal
/// to that key's fringe. A block absent from the map is "not rejected" (`merge`'s own reading of an
/// absent entry), and the map is keyed by `block_hash` alone, so the lookup is one `BTreeMap` probe.
///
/// **`rejections_for` used to build this map by walking the whole `fringe_states` map** — every
/// fringe in the DAG, cloning each `rejected_deploys` set into the answer, on every merge, for a
/// lookup that then touched at most the final scope's blocks (AUDIT C56's owed paragraph). It cannot
/// any more: the store retired (Law 66/68; C250's residue, C270) and the per-block derivation needs
/// the DAG's `child_map`, each block's `fringe`, and each block's `rejected_deploys` — none of which
/// `merge` holds. So the derivation is done by the **caller**, which has the DAG
/// (`multi_parent_casper.rs::final_scope_rejections`), and this function's job — indexing the answer
/// for the final scope, borrowed, with no clones — is subsumed by the caller's map builder. What
/// remains here is the *shape* of the map and the one probe `merge` makes:
///
/// ```text
/// // how the caller derives it, per final-scope block h:
/// //   F  = the fringe h belongs to      (h.member_of_fringe names it)
/// //   Xs = the blocks that finalised F   (children of F's members whose own fringe == F)
/// //   h  -> union over X in Xs of X.rejected_deploys
/// ```
///
/// This is simpler than the record: the record held a *derived value* keyed by the fringe, and the
/// ambiguity Law 66 describes was one key with many bases. Here every value is a per-block fact and
/// the key is the block, so a disagreement is two visible claims rather than one rewritten value —
/// and `merge` no longer needs to know which fringe a block was in.
pub type RejectionsMap = BTreeMap<BlockHash, BTreeSet<Vec<u8>>>;

/// **The per-block map for one fringe, folded from the finalisers' own declared rejects.**
///
/// `members` are the fringe's blocks (the merge's final scope); `finalisers` are the
/// `rejected_deploys` sets of the blocks whose own `fringe` is this fringe — the blocks that
/// *finalised* it. Every member carries the **union**, which is the record the retired store held
/// (its value was joined across writers by union) and the answer the merge reads.
///
/// **Why a union and not a choice.** The old store's value was decided by *arrival order* when two
/// finalisers disagreed (last write, then a `min` tie-break) — the ambiguity Law 66 names, and the
/// C215/C270 stall. A union is commutative, associative and idempotent, so every node holding these
/// blocks derives the same value regardless of the order it saw them in, and the direction is
/// fail-closed: a merge can only ever reject *more* of what some finaliser rejected. The finalisers'
/// own claims stay distinct on the blocks themselves (Law 68: a block is written once), so a
/// disagreement is still *visible* to the reader that wants it
/// (`multi_parent_casper.rs::get_pre_state_for_parents` logs it), rather than being folded away.
pub fn rejections_of_fringe(
    members: &BTreeSet<BlockHash>,
    finalisers: impl IntoIterator<Item = BTreeSet<Vec<u8>>>,
) -> RejectionsMap {
    let union: BTreeSet<Vec<u8>> = finalisers.into_iter().flatten().collect();
    members.iter().map(|m| (*m, union.clone())).collect()
}

/// The deploy whose absolute value a merge keeps for a native slot: its block, and its position in
/// that block (issue #825).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct NativeWriterAt {
    host: Blake2b256Hash,
    ordinal: u32,
}

/// **How native writes relate the deploy chains of a merge — on the chain, not on the block** (#280).
///
/// A native write is an **absolute value** computed from its block's own pre-state, not an effect
/// that composes: an epoch boundary's `close_block` writes the whole bond pool, a phlo charge writes
/// the staking vault's new balance. So two chains writing one slot can be merged only when one has
/// seen the other, and then the descendant's value is the merged one. Two *concurrent* writers of a
/// slot cannot both be kept — concatenating them hands radix history the same key twice — and keeping
/// either value silently discards the other's transition, which is why equal values are not a licence
/// to merge: the relation is on slots, not on values.
///
/// What changed, and why it had to. The relation used to read the **host block's** slot set — the
/// union of every chain that rode in on it — so at an epoch boundary, where every block runs
/// `close_block` and every block's union holds the epoch's slots, **every** pair of concurrent blocks
/// conflicted, including the pairs whose user chain wrote no contended slot at all. The rejection was
/// then closed over the whole block (`reject_whole_blocks`), so those chains died with their host: the
/// live capture is `spec/audit/evidence/n280-merge-loses-a-write-results.md`, where a user deploy's
/// write is present at heights 100, 101 and 102 and gone from 103 on every node at once.
///
/// Now the relation reads the chain's **own** slots, and a chain that wrote nothing contended is not
/// a conflict partner at all. `reject_whole_blocks` is deleted rather than narrowed: there is nothing
/// left for it to close over, because the operation it performed — reject every chain of a block
/// because of a write the block made — is no longer expressible.
///
/// - **conflict**: two chains of different blocks that wrote a common slot, neither having seen the
///   other. Resolution then rejects one side, as for a tuple-space conflict.
/// - **dependency**: a chain whose slot a block it has *seen* also wrote depends on that block's
///   chain, so rejecting the ancestor rejects the value built on it — **and a chain of one block
///   depends on its own block's earlier chains**, because a later chain's absolute value was computed
///   on top of theirs. That second arm is new with the chain-level relation: the whole-block rule
///   never applied two chains of one block separately, so it never needed it.
struct NativeRelations<'a> {
    ancestry: &'a BTreeMap<BlockHash, BTreeSet<BlockHash>>,
}

impl NativeRelations<'_> {
    fn sees(&self, a: &Blake2b256Hash, b: &Blake2b256Hash) -> bool {
        self.ancestry
            .get(&BlockHash::new(*a.as_bytes()))
            .is_some_and(|seen| seen.contains(&BlockHash::new(*b.as_bytes())))
    }

    /// Whether two chains wrote a common slot — the whole of the native overlap, and per chain.
    fn overlap(&self, a: &DeployChainIndex, b: &DeployChainIndex) -> bool {
        !a.native_slots().is_disjoint(&b.native_slots())
    }

    fn conflicting(&self, a: &DeployChainIndex, b: &DeployChainIndex) -> bool {
        let (ha, hb) = (&a.host_block, &b.host_block);
        ha != hb && self.overlap(a, b) && !self.sees(ha, hb) && !self.sees(hb, ha)
    }

    /// Whether `a` depends on `b` — see the type's comment for both arms.
    fn depends(&self, a: &DeployChainIndex, b: &DeployChainIndex) -> bool {
        if a.host_block == b.host_block {
            // One block's own chains: the deploy order decided it, and a later chain's value already
            // includes every earlier chain's write to a shared slot.
            return a.first_deploy_ordinal > b.first_deploy_ordinal && self.overlap(a, b);
        }
        self.overlap(a, b) && self.sees(&a.host_block, &b.host_block)
    }

    /// The accepted chains' native writes as one action per slot.
    ///
    /// Writes are applied in ancestry order — a descendant's value replaces its ancestor's — and a
    /// block's own in **deploy order**, for the reason the dependency arm gives. The deploy order is
    /// taken per write and not per chain, because one block's chains can interleave (issue #825). The
    /// `seen_count` key puts every ancestor before its descendants (a block has seen strictly more
    /// in-scope blocks than any ancestor of it); the hash and the ordinal only make the order total.
    ///
    /// Two accepted writers of a slot that are neither in that order nor seen would mean resolution
    /// kept a conflict, and that is refused rather than decided by iteration order. After the
    /// chain-level relation that refusal is unreachable on any state resolution can produce —
    /// `the_resolution_leaves_the_fold_nothing_to_refuse` in `spec/Rchain/Merging.lean` — so it is a
    /// fail-closed backstop rather than a judgement call.
    ///
    /// **The writer is returned with its action** (AUDIT C207), because the merge's cost-accounting
    /// pass needs to know *which* block's absolute value landed on a slot: a value computed after that
    /// block's own cost accounting already contains it, and the moves of every block that block had
    /// seen are in it too. The map's key is the slot, and the writer is the **last in that order**,
    /// i.e. the deepest one — the value that survives.
    #[allow(clippy::type_complexity)]
    fn fold(
        &self,
        accepted: &BTreeSet<Arc<DeployChainIndex>>,
    ) -> Result<BTreeMap<(u8, Blake2b256Hash), (NativeWriterAt, NativeStoreAction)>, String> {
        let seen_count = |h: &Blake2b256Hash| {
            self.ancestry
                .get(&BlockHash::new(*h.as_bytes()))
                .map_or(0, BTreeSet::len)
        };
        let mut writes: Vec<(NativeWriterAt, &NativeStoreAction)> = accepted
            .iter()
            .flat_map(|chain| {
                chain.native_effects.iter().map(|action| {
                    let writer = NativeWriterAt {
                        host: chain.host_block,
                        ordinal: chain.native_ordinal(&action.slot()),
                    };
                    (writer, action)
                })
            })
            .collect();
        // Stable, so a chain's own writes to one slot keep their order.
        writes.sort_by_key(|(w, _)| (seen_count(&w.host), w.host, w.ordinal));

        let mut by_slot: BTreeMap<(u8, Blake2b256Hash), (NativeWriterAt, NativeStoreAction)> =
            BTreeMap::new();
        for (writer, action) in writes {
            let slot = action.slot();
            if let Some((previous, _)) = by_slot.get(&slot) {
                // A writer of the *same* block is ordered by the sort above (deploy order); a
                // writer of another block must have been seen, or resolution kept a conflict.
                if previous.host != writer.host && !self.sees(&writer.host, &previous.host) {
                    return Err(format!(
                        "blocks {} and {} both write native slot {:02x}/{} and neither has seen \
                         the other; conflict resolution must reject one",
                        previous.host.to_hex(),
                        writer.host.to_hex(),
                        slot.0,
                        slot.1.to_hex()
                    ));
                }
            }
            by_slot.insert(slot, (writer, action.clone()));
        }
        Ok(by_slot)
    }
}

/// **Law 17f: event-log interference conflicts only between causally incomparable hosts.** The raw
/// `are_conflicting` predicate has no ancestry input, so a persistent receive that consumed an
/// earlier block's datum is still flagged as a potential COMM against the block that produced it.
/// In a merge, interference between ordered hosts is a dependency in the direction of the order,
/// not a conflict. Shared deploy ids remain conflicts regardless of order.
struct EventRelations<'a> {
    ancestry: &'a BTreeMap<BlockHash, BTreeSet<BlockHash>>,
}

impl EventRelations<'_> {
    fn sees(&self, a: &Blake2b256Hash, b: &Blake2b256Hash) -> bool {
        self.ancestry
            .get(&BlockHash::new(*a.as_bytes()))
            .is_some_and(|seen| seen.contains(&BlockHash::new(*b.as_bytes())))
    }

    fn interferes(a: &DeployChainIndex, b: &DeployChainIndex) -> bool {
        are_conflicting(&a.event_log_index, &b.event_log_index)
    }

    /// Whether `a` precedes `b`: `b`'s host has seen `a`'s host, or both are chains of one block
    /// and `a`'s deploy ordinal is earlier.
    fn precedes(&self, a: &DeployChainIndex, b: &DeployChainIndex) -> bool {
        if a.host_block == b.host_block {
            return a.first_deploy_ordinal < b.first_deploy_ordinal;
        }
        self.sees(&b.host_block, &a.host_block)
    }

    fn conflicting(&self, a: &DeployChainIndex, b: &DeployChainIndex) -> bool {
        DeployChainIndex::shares_deploy_id(a, b)
            || (Self::interferes(a, b) && !self.precedes(a, b) && !self.precedes(b, a))
    }

    /// Whether `target` depends on `source`: the event-log dependency, or ordered interference.
    fn depends(&self, target: &DeployChainIndex, source: &DeployChainIndex) -> bool {
        DeployChainIndex::depends(target, source)
            || (self.precedes(source, target) && Self::interferes(target, source))
    }
}

/// **Which merge this is.** The fork rule has a subject only in the conflict merge: a block that did
/// not see the final fringe is alterable work above it. In the fringe merge the "conflict" scope is
/// exactly the set this merge finalises, so applying the fork rule there rejects a finalised chain —
/// the RC-1 loss. The mode is a parameter of the scope constructor, not a computed property.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MergeMode {
    /// `from_dag(new_fringe, prev_fringe, …)`: every conflict-scope block is being finalised.
    Fringe,
    /// `from_dag(parents, new_fringe, …)`: conflict work above the final fringe.
    Conflict,
}

/// The scope of a merge: final (immutable) and conflict (alterable) blocks (port of `MergeScope`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MergeScope {
    pub final_scope: BTreeSet<BlockHash>,
    pub conflict_scope: BTreeSet<BlockHash>,
    /// **Conflict-scope blocks that have not seen the whole final fringe.** They are forks: the merge
    /// rejects every one of their chains (and the dependency closure) instead of widening the final
    /// scope to the whole finalised closure. The bounded rule is `Rchain.MergeScope.KeptRule`; the
    /// widening it replaces read historical pre-states a checkpoint joiner never hydrates.
    pub fork_blocks: BTreeSet<BlockHash>,
    /// For each block of either scope, the blocks of either scope it has *seen* (its in-scope
    /// ancestors, itself excluded). Not in the Scala: native writes are absolute values rather than
    /// event logs, so whether two blocks writing one native key are a conflict or a dependency is a
    /// question about the DAG, not about their effects (issue #83). A block absent from the map has
    /// seen nothing in scope, i.e. every pair is read as concurrent.
    pub ancestry: BTreeMap<BlockHash, BTreeSet<BlockHash>>,
}

/// **A conflict chain whose pre-state is older than the merge base must not
/// silently re-apply a read the merged state has already changed.**
///
/// The ordinary conflict relation compares the chains offered to one merge.
/// When one branch has already been finalised into `base_state`, its chain is
/// no longer in that set: the surviving chain was resolved in an earlier
/// merge. A chain from the common ancestor that consumes a tuple-space datum
/// the base has since consumed or replaced is still a conflicting operation,
/// but there is no chain in the relation to carry it. This check restores that
/// edge against the tuple-space state itself.
///
/// Data created by a chain still in the merge scope is not a base read, so a
/// chain that consumes it is left to the ordinary dependency/conflict relation.
pub(crate) async fn chains_conflicting_with_base(
    chains: &BTreeSet<Arc<DeployChainIndex>>,
    final_chains: &BTreeSet<Arc<DeployChainIndex>>,
    base_state: Blake2b256Hash,
    history_repository: &RhoHistoryRepository,
) -> Result<BTreeSet<Arc<DeployChainIndex>>, String> {
    if chains.is_empty() {
        return Ok(BTreeSet::new());
    }
    let base_reader = history_repository.get_history_reader(base_state).await;
    let mut scope_created: BTreeSet<Produce> = BTreeSet::new();
    for other in chains.iter().chain(final_chains.iter()) {
        scope_created.extend(produces_created(&other.event_log_index));
    }
    let mut conflicts = BTreeSet::new();
    for chain in chains {
        if chain.pre_state_hash == base_state {
            continue;
        }
        let current_created = produces_created(&chain.event_log_index);
        let mut candidates: BTreeSet<Produce> = chain.event_log_index.produces_consumed.clone();
        candidates.extend(chain.event_log_index.produces_peeked.iter().cloned());
        let mut external: Vec<Produce> = candidates
            .into_iter()
            .filter(|p| !current_created.contains(p) && !scope_created.contains(p))
            .collect();
        external.sort();
        let pre_reader = history_repository
            .get_history_reader(chain.pre_state_hash)
            .await;
        let mut stale = false;
        for produce in external {
            let in_pre = pre_reader
                .get_data(produce.channels_hash)
                .await
                .map_err(|e| e.to_string())?
                .iter()
                .any(|d| d.source == produce);
            if !in_pre {
                // Created and consumed inside the chain; not a base read.
                continue;
            }
            let in_base = base_reader
                .get_data(produce.channels_hash)
                .await
                .map_err(|e| e.to_string())?
                .iter()
                .any(|d| d.source == produce);
            if !in_base {
                stale = true;
                break;
            }
        }
        if stale {
            conflicts.insert(Arc::clone(chain));
        }
    }
    Ok(conflicts)
}

impl MergeScope {
    /// Create a merge scope from the DAG (port of `MergeScope.fromDag`).
    ///
    /// Kept as the conflict-mode spelling for every existing caller. The consensus path names its
    /// mode explicitly through [`MergeScope::from_dag_guarded`].
    pub fn from_dag(
        merge_fringe: &BTreeSet<BlockHash>,
        final_fringe: &BTreeSet<BlockHash>,
        child_map: &BTreeMap<BlockHash, BTreeSet<BlockHash>>,
        dag_data: &BTreeMap<BlockHash, Message<BlockHash, Validator>>,
    ) -> Result<(MergeScope, Option<BlockHash>), String> {
        MergeScope::from_dag_guarded(
            MergeMode::Conflict,
            merge_fringe,
            final_fringe,
            child_map,
            dag_data,
        )
    }

    /// **The guarded constructor.** In [`MergeMode::Fringe`] every block in
    /// `between(merge_fringe, final_fringe)` is in `seen(merge_fringe)` — the set this merge is
    /// finalising — so the fork rule has no subject and `fork_blocks` is empty. In
    /// [`MergeMode::Conflict`] the rule is unchanged.
    pub fn from_dag_guarded(
        mode: MergeMode,
        merge_fringe: &BTreeSet<BlockHash>,
        final_fringe: &BTreeSet<BlockHash>,
        child_map: &BTreeMap<BlockHash, BTreeSet<BlockHash>>,
        dag_data: &BTreeMap<BlockHash, Message<BlockHash, Validator>>,
    ) -> Result<(MergeScope, Option<BlockHash>), String> {
        // A block's merged state is a function of the ancestry of its declared
        // parents, not of later siblings that happened to arrive at this node.
        // prune_fringe considers children of the finalized frontier, including
        // those outside this merge's causal past if given the global child map.
        // A post-partition node may hold more of these children than the author,
        // changing the final scope and recomputed pre-state for fixed parents.
        //
        // Restrict only the children used for pruning; keep the full message map
        // for computing scope ancestry. Membership checks avoid cloning every
        // parent's accumulated seen set.
        let mut causal_children = BTreeMap::new();
        for member in final_fringe {
            if let Some(children) = child_map.get(member) {
                let in_past: BTreeSet<BlockHash> = children
                    .iter()
                    .filter(|child| {
                        merge_fringe.iter().any(|tip| {
                            tip == *child
                                || dag_data
                                    .get(tip)
                                    .is_some_and(|message| message.seen.contains(*child))
                        })
                    })
                    // **A child that finalised nothing is not a prune frontier.** A refused block is
                    // inserted with `BlockMetadata::from_block`'s default empty fringe; treating it
                    // as the lowest fringe makes `between(final_fringe, ∅)` the *whole* ancestry, so
                    // the merge indexes history (on a checkpoint joiner, history whose pre-states it
                    // never hydrated — the measured `unknown root`). The frontier is the lowest
                    // *non-empty* child fringe.
                    .filter(|child| {
                        dag_data
                            .get(*child)
                            .is_some_and(|message| !message.fringe.is_empty())
                    })
                    .copied()
                    .collect();
                causal_children.insert(*member, in_past);
            }
        }
        let derived_prune: BTreeSet<BlockHash> =
            message_map::prune_fringe(dag_data, final_fringe, &causal_children)
                .iter()
                .map(|m| m.id)
                .collect();
        // **No child fringe means nothing newer is finalised to prune at.** Passing the empty set
        // to `from_fringes` means "widen to the closure" (the C400 guard's request); a *derived*
        // empty set means the opposite — there is no finalised layer beyond the final fringe, so the
        // final scope is empty. `between(f, f)` is that empty scope; genesis remains the base only
        // through `from_fringes`' own rule.
        let prune_fringe = if derived_prune.is_empty() {
            final_fringe.clone()
        } else {
            derived_prune
        };
        MergeScope::from_fringes_guarded(mode, merge_fringe, final_fringe, &prune_fringe, dag_data)
    }

    /// Create a merge scope from explicit fringes (port of `MergeScope.fromFringes`).
    pub fn from_fringes(
        merge_fringe: &BTreeSet<BlockHash>,
        final_fringe: &BTreeSet<BlockHash>,
        prune_fringe: &BTreeSet<BlockHash>,
        dag_data: &BTreeMap<BlockHash, Message<BlockHash, Validator>>,
    ) -> Result<(MergeScope, Option<BlockHash>), String> {
        MergeScope::from_fringes_guarded(
            MergeMode::Conflict,
            merge_fringe,
            final_fringe,
            prune_fringe,
            dag_data,
        )
    }

    /// The guarded explicit-fringe constructor; see [`MergeScope::from_dag_guarded`].
    pub fn from_fringes_guarded(
        mode: MergeMode,
        merge_fringe: &BTreeSet<BlockHash>,
        final_fringe: &BTreeSet<BlockHash>,
        prune_fringe: &BTreeSet<BlockHash>,
        dag_data: &BTreeMap<BlockHash, Message<BlockHash, Validator>>,
    ) -> Result<(MergeScope, Option<BlockHash>), String> {
        // Every fringe is checked against the DAG before use, as before — but the scope itself is
        // computed over ids, so no message is copied. A `Message` carries its `seen` set (Θ(N) for
        // a chain of N blocks), and cloning the operands and the result per block was Θ(N²) in
        // copies (AUDIT C56).
        let require_in_dag = |fringe: &BTreeSet<BlockHash>, what: &str| -> Result<(), String> {
            match fringe.iter().find(|h| !dag_data.contains_key(h)) {
                Some(h) => Err(format!("{what} not in dag: {}", h.to_hex())),
                None => Ok(()),
            }
        };
        require_in_dag(merge_fringe, "merge fringe")?;
        require_in_dag(final_fringe, "final fringe")?;
        require_in_dag(prune_fringe, "prune fringe")?;

        let c_scope_ids = message_map::between(dag_data, merge_fringe, final_fringe);

        // **Law 113's base guard.** The base is genesis only when the *final fringe* is empty. Keying
        // this on `f_scope_ids` conflated "no finalised layer to prune" with "nothing is finalised",
        // and could rebuild over genesis with a non-empty final fringe — the strongest form of an
        // undone finalised write.
        let base_msg = if final_fringe.is_empty() {
            let genesis = message_map::find_with_empty_parents(dag_data)
                .ok_or_else(|| "Final scope is empty but no genesis found.".to_string())?;
            Some(genesis.id)
        } else {
            None
        };

        // **Law 113's native-write guard, bounded.** A conflict-scope block that has not seen the
        // whole final fringe is a fork: it may carry a stale absolute native write over a newer
        // finalised value (C400). The guard used to widen the final scope to the whole finalised
        // closure so the conflict relation could see the older writer. That read is unbounded, and a
        // checkpoint joiner cannot hydrate the closure's pre-states (measured 2026-11-17:
        // `unknown root` on a height-23 block). The rule is now structural: the fork's chains are
        // rejected in `merge` (and so are their dependents), and the final scope stays the trimmed
        // layer. See `Rchain.MergeScope.KeptRule`.
        let unguarded_fork_blocks: BTreeSet<BlockHash> = c_scope_ids
            .iter()
            .copied()
            .filter(|id| {
                dag_data
                    .get(id)
                    .is_some_and(|m| !final_fringe.is_subset(m.seen.as_ref()))
            })
            .collect();
        // **The fringe merge has no forks.** Its conflict scope is `seen(merge_fringe) \
        // seen(final_fringe)`, so every member is in the set this merge is finalising; a member
        // that did not see the *previous* final fringe is an older branch the new fringe now sees,
        // not alterable work. Naming it a fork force-rejects a finalised chain (RC-1). The conflict
        // merge keeps the rule: its members are not finalised by `final_fringe`.
        let fork_blocks: BTreeSet<BlockHash> = match mode {
            MergeMode::Fringe => BTreeSet::new(),
            MergeMode::Conflict => unguarded_fork_blocks,
        };
        let f_scope_ids = message_map::between(dag_data, final_fringe, prune_fringe);
        let conflict_scope: BTreeSet<BlockHash> = c_scope_ids
            .difference(&base_msg.into_iter().collect())
            .copied()
            .collect();

        // Restricted to the scope, so the map is as small as the merge rather than the chain.
        let in_scope: BTreeSet<BlockHash> = conflict_scope.union(&f_scope_ids).copied().collect();
        let ancestry: BTreeMap<BlockHash, BTreeSet<BlockHash>> = in_scope
            .iter()
            .filter_map(|id| {
                let seen: BTreeSet<BlockHash> = dag_data
                    .get(id)?
                    .seen
                    .iter()
                    .filter(|s| *s != id && in_scope.contains(s))
                    .copied()
                    .collect();
                (!seen.is_empty()).then_some((*id, seen))
            })
            .collect();

        Ok((
            MergeScope {
                final_scope: f_scope_ids,
                conflict_scope,
                fork_blocks,
                ancestry,
            },
            base_msg,
        ))
    }

    /// Merge the conflict scope into the base state, returning the new state hash + rejected
    /// deploy ids (port of `MergeScope.merge`).
    pub async fn merge<F, Fut>(
        merge_scope: &MergeScope,
        base_state: Blake2b256Hash,
        rejections: &RejectionsMap,
        history_repository: &RhoHistoryRepository,
        block_index: &F,
        rejection_cost: impl Fn(&DeployChainIndex) -> i64,
    ) -> Result<MergeOutcome, String>
    where
        F: Fn(BlockHash) -> Fut,
        Fut: std::future::Future<Output = Result<Arc<BlockIndex>, String>>,
    {
        let conflict_indices: Vec<Arc<BlockIndex>> = {
            let mut v = Vec::new();
            for h in &merge_scope.conflict_scope {
                v.push(block_index(*h).await?);
            }
            v
        };
        let final_indices: Vec<Arc<BlockIndex>> = {
            let mut v = Vec::new();
            for h in &merge_scope.final_scope {
                v.push(block_index(*h).await?);
            }
            v
        };
        // **A fork's chains are rejected, not merged.** The fork blocks are conflict-scope blocks
        // already indexed above, so classifying them here adds no read; the dependency closure is
        // applied to the search's answer below.
        let fork_chains: BTreeSet<Arc<DeployChainIndex>> = conflict_indices
            .iter()
            .filter(|b| merge_scope.fork_blocks.contains(&b.block_hash))
            .flat_map(|b| b.deploy_chains.iter().cloned())
            .collect();

        // **No block-level native index any more** (#280). The relation reads each chain's own slots
        // (`DeployChainIndex::native_effects`), so there is nothing here to key by host: a chain that
        // wrote nothing contended cannot be a conflict partner, and the per-block maps that used to
        // make it one — and to make its rejection total — are gone with the rule they served. The
        // final scope's chains still take part in the relation, through `final_set` below, which is
        // what keeps a conflict-scope writer of a finalised writer's slot incompatible.
        let conflict_set: BTreeSet<Arc<DeployChainIndex>> = conflict_indices
            .iter()
            .flat_map(|b| b.deploy_chains.iter().cloned())
            .collect();
        let final_set: BTreeSet<Arc<DeployChainIndex>> = final_indices
            .iter()
            .flat_map(|b| b.deploy_chains.iter().cloned())
            .collect();

        // A chain from an older base must not re-apply a read the merged base
        // has since consumed; see `chains_conflicting_with_base`.
        let base_conflict_chains =
            chains_conflicting_with_base(&conflict_set, &final_set, base_state, history_repository)
                .await?;

        // Finalization decisions made in the final set — see [`RejectionsMap`]. The caller derived
        // this from per-block facts (`multi_parent_casper.rs::final_scope_rejections`); `merge` only
        // reads it, and `rejections.get` treats absence as "not rejected", so a block the caller did
        // not derive has no rejections rather than an error.
        let mut rejected_finally: BTreeSet<Arc<DeployChainIndex>> = BTreeSet::new();
        let mut accepted_finally: BTreeSet<Arc<DeployChainIndex>> = BTreeSet::new();
        for b in &final_indices {
            let rejected = rejections.get(&b.block_hash);
            for chain in &b.deploy_chains {
                // Borrowed rather than cloned: only used for a set lookup below.
                let first_id = chain.deploys_with_cost.iter().next().map(|d| &d.id);
                let is_rejected = match (rejected, first_id) {
                    // A system deploy is consensus-mandated: even a map that still names one must
                    // not reject its chain (C344). The derivation filters them too; this is the
                    // second layer, so no caller can reintroduce the drop.
                    (Some(rej), Some(id)) => rej.contains(id) && !is_system_deploy_id(id),
                    _ => false,
                };
                if is_rejected {
                    rejected_finally.insert(chain.clone());
                } else {
                    accepted_finally.insert(chain.clone());
                }
            }
        }

        // Mergeable channels.
        // A view, not a copy: each diff is owned by the chain it describes, and those live in
        // `conflict_set` for the whole merge, so the map only needs to point at them (#117 — this
        // copied one diff map per chain per merge).
        let mergeable_diffs_map: BTreeMap<Arc<DeployChainIndex>, &NumberChannelsDiff> =
            conflict_set
                .iter()
                .map(|b| (Arc::clone(b), &b.event_log_index.number_channels_data))
                .collect();
        let mut all_channel_hashes: BTreeSet<Blake2b256Hash> = BTreeSet::new();
        for diffs in mergeable_diffs_map.values() {
            all_channel_hashes.extend(diffs.keys().copied());
        }
        let init_mergeable_values =
            read_mergeable_values(history_repository, base_state, &all_channel_hashes).await?;

        // A chain relation is its event-log relation, widened by the chain's **own** native writes
        // (issue #83, #280): see `NativeRelations`.
        let native = NativeRelations {
            ancestry: &merge_scope.ancestry,
        };
        let events = EventRelations {
            ancestry: &merge_scope.ancestry,
        };
        let (conflicts_map, dependency_map) = compute_relation_map_for_merge_set(
            &conflict_set,
            &final_set,
            |a, b| events.conflicting(a, b) || native.conflicting(a, b),
            |a, b| events.depends(a, b) || native.depends(a, b),
        );

        let ((mut to_merge, mut rejected), search) = resolve_conflict_set_with_census(
            &conflict_set,
            &accepted_finally,
            &rejected_finally,
            // The scope sets hold `Arc<DeployChainIndex>`, so the cost closure that the SDK's generic
            // `D` sees takes the shared handle; `rejection_cost` stays a plain `Fn(&DeployChainIndex)`
            // for every caller, and the deref coercion bridges the two here rather than at each call
            // site.
            |c: &Arc<DeployChainIndex>| rejection_cost(c),
            &conflicts_map,
            &dependency_map,
            &mergeable_diffs_map,
            &init_mergeable_values,
            // **The bound, and where its refusal goes.** `SearchBudget::NODE` is node-local policy, not
            // a protocol constant: an exceeded search returns **no answer**, this refuses the merge, and
            // the `Err` travels as `String` to `ValidateError::Internal` — a *drop*, which is the same
            // class as a missing dependency. It must never become a `ValidationFailed`: a budget is this
            // node's own resource policy, and marking the *block* for it would estrange the node from a
            // proposer for a local problem (C173). The restoring rule C173's fix added is keyed on a
            // view-dependent `Divergence` and does not cover a local budget — so the drop stays a drop,
            // and every node that does run the search inside its budget gets the identical answer.
            SearchBudget::NODE,
        )
        .map_err(|e| {
            format!(
                "merge search exceeded its budget ({} steps, {} options, budget {} steps / {} options):                  refused locally rather than answered from a partial enumeration",
                e.steps, e.options, e.budget.max_steps, e.budget.max_options
            )
        })?;
        // #117's instrument: what this merge handed the search. See `search_census`.
        search_census::record(&search);
        // **The fork rule, applied to the answer.** Every chain of a non-descendant conflict block is
        // rejected, and so is every chain that depends on one. The search cannot keep them, whatever
        // its cost minimisation chose; this is a structural decision, not a conflict to resolve.
        // **The fork rule, applied to the answer.** Every chain of a non-descendant conflict block
        // is rejected, and so is every chain that depends on one. The search cannot keep them,
        // whatever its cost minimisation chose; this is a structural decision, not a conflict to
        // resolve.
        let structural_rejections: BTreeSet<Arc<DeployChainIndex>> =
            fork_chains.union(&base_conflict_chains).cloned().collect();
        if !structural_rejections.is_empty() {
            let forced = rchain_sdk::dag::merging::with_dependencies(
                &structural_rejections,
                &dependency_map,
            );
            to_merge = to_merge.difference(&forced).cloned().collect();
            rejected = rejected.union(&forced).cloned().collect();
        }
        // **`reject_whole_blocks` used to run here**, closing resolution over whole native-writing
        // blocks. It is deleted rather than narrowed (#280): the relation is on the chain, so a chain
        // is rejected for a slot it wrote or not at all, and "reject every chain of a block because of
        // a write the block made" is no longer an expressible operation. Its second loop — the cascade
        // to blocks that depend on a rejected one — is already implied by the resolution's own
        // `with_dependencies` closure.

        // The native effects of the chains that survive resolution, one action per slot. A chain that
        // wrote nothing contributes nothing, and — the point of the fix — cannot be dropped for a
        // write it did not make. Two accepted writers of one slot are ancestor and descendant, or
        // chains of one block in deploy order, and the last write of a slot wins; see
        // `NativeRelations::fold`.
        //
        // This replaced the first #83 fix (b5e024d), which kept one write per slot by taking the last
        // accepted host in hash order: that restored liveness but decided a disagreement by hash, and
        // two concurrent blocks' absolute values are two transitions, so keeping either discards the
        // other's.
        // **A chain whose spend this merge cannot fund is rejected, not a merge failure** (the
        // 2026-11-23 halt). Cost accounting composes each accepted deploy's moves onto the merge's
        // base. When the chain that *funded* the payer lost conflict resolution — a sibling boundary
        // block rejected whole, with the spender a descendant of it — the spender's burned phlo
        // composes onto a vault that never received the funding. Refusing the whole merge made every
        // proposal fail on that view and stopped the chain: the spender's block is not executable
        // here, which is exactly what the merge's rejection ledger is for. Reject that chain (and
        // its dependents) and recompose; a system-deploy chain is never dropped (C344).
        let native_changes: BTreeMap<(u8, Blake2b256Hash), NativeStoreAction>;
        let mut winners: BTreeMap<(u8, Blake2b256Hash), NativeWriterAt>;
        loop {
            let folded = native.fold(&to_merge)?;
            winners = folded
                .iter()
                .map(|(slot, (writer, _))| (*slot, *writer))
                .collect();
            let mut changes: BTreeMap<(u8, Blake2b256Hash), NativeStoreAction> = folded
                .into_values()
                .map(|(_, action)| (action.slot(), action))
                .collect();
            // **And cost accounting, which no longer travels in a block's sidecar.** Applied per
            // accepted chain rather than per block, which is the granularity the tuple space already
            // merges its effects at — and the reason a user deploy's own native writes no longer die
            // with a whole-block rejection (AUDIT C207).
            let mut refused_chains: Vec<Arc<DeployChainIndex>> = Vec::new();
            match compose_cost_accounting(
                history_repository,
                base_state,
                &to_merge,
                |a, b| native.sees(a, b),
                &winners,
                &mut changes,
                &mut refused_chains,
            )
            .await
            {
                Ok(()) => {
                    native_changes = changes;
                    break;
                }
                Err(message) => {
                    let mut dropped = false;
                    for chain in refused_chains {
                        // Only the chain that spends, never its whole host block: the block's own
                        // `CloseBlock` chain would make every real refusal undroppable (#789).
                        let offending = BTreeSet::from([chain]);
                        // A system deploy is consensus-mandated: never refuse it — including when it
                        // is a *dependent* of the offending chain, because `with_dependencies`
                        // returns the closure, not just the host (C344).
                        let Some(forced) = refusal_closure(&offending, &dependency_map) else {
                            continue;
                        };
                        let remaining: BTreeSet<Arc<DeployChainIndex>> =
                            to_merge.difference(&forced).cloned().collect();
                        if remaining.len() < to_merge.len() {
                            to_merge = remaining;
                            rejected = rejected.union(&forced).cloned().collect();
                            dropped = true;
                        }
                    }
                    if !dropped {
                        return Err(message);
                    }
                }
            }
        }
        let native_changes: Vec<NativeStoreAction> = native_changes.into_values().collect();

        let mut coverage = KeptEffectCoverage::default();
        let new_state = MergeScope::compute_merged_state(
            &to_merge,
            base_state,
            history_repository,
            &native_changes,
            Some(&mut coverage),
        )
        .await?;
        let kept_ids = kept_deploy_ids(&to_merge);
        let duplicate_rejections = rejected
            .iter()
            .filter(|chain| {
                chain.deploys_with_cost.iter().next().is_some_and(|deploy| {
                    !is_system_deploy_id(&deploy.id) && kept_ids.contains(&deploy.id)
                })
            })
            .count();
        let effect_free_rejections = rejected
            .iter()
            .filter(|chain| {
                chain.deploys_with_cost.iter().next().is_some_and(|deploy| {
                    !is_system_deploy_id(&deploy.id)
                        && !kept_ids.contains(&deploy.id)
                        && !chain_has_effects(chain)
                })
            })
            .count();
        let system_rejections = rejected
            .iter()
            .filter(|chain| {
                chain
                    .deploys_with_cost
                    .iter()
                    .next()
                    .is_some_and(|deploy| is_system_deploy_id(&deploy.id))
            })
            .count();
        // **The lossy ledger.** A rejected chain whose deploy is a duplicate (kept elsewhere) or has
        // no effect is not a lost write; it must not enter `rejectedDeploys` or the finalised floor.
        let rejected_ids: BTreeSet<Vec<u8>> = rejected
            .iter()
            .filter(|chain| rejection_is_loss(chain, &kept_ids))
            .flat_map(|d| d.deploys_with_cost.iter().map(|x| x.id.clone()))
            .collect();
        // **What this merge did, for the caller that holds a logger** (#280). Computed here rather
        // than logged here: `merge` has no log handle by design, and the two invariants are worth
        // stating where the maps that decide them are still in hand.
        let rejected_hosts: BTreeSet<BlockHash> = rejected
            .iter()
            .map(|c| BlockHash::new(*c.host_block.as_bytes()))
            .collect();
        // A genuine user deploy rejection is the finalised-write loss; a duplicate, an effect-free
        // dummy, or a close chain's rejection is not. The floor and the trace read this set, while
        // `rejected_hosts` keeps the full ledger.
        let rejected_user_hosts = rejected_user_loss_hosts(&rejected, &to_merge);
        let report = MergeReport {
            conflict_chains: conflict_set.len(),
            kept_chains: to_merge.len(),
            rejected_chains: rejected.len(),
            fork_rejected_chains: fork_chains.len(),
            base_rejected_chains: base_conflict_chains.len(),
            // The other scope's ledger (C260): chains of *finalised* blocks whose derived rejection set
            // names them. Computed in the loop over `final_indices` above, and until this field existed
            // the set was handed to `resolve_conflict_set_with_census` and reported by nothing.
            final_scope_rejected_chains: rejected_finally.len(),
            final_scope_rejected_deploys: rejected_finally
                .iter()
                .flat_map(|c| c.deploys_with_cost.iter().map(|d| d.id.clone()))
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect(),
            duplicate_rejections,
            effect_free_rejections,
            system_rejections,
            dropped_native_slots: rejected
                .iter()
                .flat_map(|c| {
                    c.native_effects
                        .iter()
                        .map(|a| (c.host_block, a.slot()))
                        .collect::<Vec<_>>()
                })
                .collect(),
            rejected_cost_accounted_chains: rejected
                .iter()
                .filter(|c| !c.cost_moves.is_empty())
                .count(),
            // I1: a rejected chain must have a reason — a conflict with a kept chain, or a dependency
            // on another rejected one. Include finalized decisions as reasons: a conflict-scope
            // chain forced out by those decisions is not an unexplained rejection.
            rejections_without_a_conflict: rejected
                .iter()
                .filter(|c| conflict_set.contains(*c))
                // **A fork rejection has a structural reason** (`Rchain.MergeScope.KeptRule`), not a
                // conflict with a kept chain; I1 asks for an explanation, and the block's descent is
                // it. Its dependents still get a reason through the dependency arm below.
                .filter(|c| !fork_chains.contains(*c) && !base_conflict_chains.contains(*c))
                .filter(|c| {
                    !rejection_has_a_reason(
                        *c,
                        &to_merge,
                        &rejected,
                        &conflicts_map,
                        &dependency_map,
                        &accepted_finally,
                        &rejected_finally,
                    )
                })
                .flat_map(|c| c.deploys_with_cost.iter().map(|d| d.id.clone()))
                .collect(),
            // I2: every slot a kept chain wrote is in the batch. `fold` builds the batch from exactly
            // those chains' actions, so a violation means the fold dropped one — which is the injury
            // this whole change is about, and why it is checked rather than assumed.
            unapplied_kept_writes: to_merge
                .iter()
                .flat_map(|c| c.native_slots())
                .filter(|slot| !native_changes.iter().any(|a| a.slot() == *slot))
                .collect(),
            // I2's tuple-space half, computed where the combined change exists (M5-06).
            unapplied_kept_datums: coverage.unapplied_kept_datums,
            unapplied_kept_konts: coverage.unapplied_kept_konts,
            native_writer_of_slot: winners.iter().map(|(s, w)| (*s, w.host)).collect(),
            // The per-chain ledger (M5-03): every conflict- and final-scope chain, once.
            per_chain_fates: per_chain_fates(
                &conflict_set,
                &final_set,
                &to_merge,
                &rejected,
                &rejected_finally,
                &accepted_finally,
                &fork_chains,
                &base_conflict_chains,
                &conflicts_map,
                &dependency_map,
            ),
        };
        Ok(MergeOutcome {
            state: new_state,
            rejected_deploys: rejected_ids,
            rejected_hosts,
            rejected_user_hosts,
            report,
        })
    }

    /// Merge a set of deploy chains into the base state and produce the new state hash (port of
    /// `MergeScope.computeMergedState`).
    ///
    /// `native_changes` are the native state mutations of the blocks contributing to `to_merge`.
    /// They are folded into the same checkpoint as the tuple-space changes: the `StateChange`s
    /// reconstruct only tuple space, so without them a merge would revert every native write the
    /// merged branches made (issue #74).
    pub async fn compute_merged_state(
        to_merge: &BTreeSet<Arc<DeployChainIndex>>,
        base_state: Blake2b256Hash,
        history_repository: &RhoHistoryRepository,
        native_changes: &[NativeStoreAction],
        // **I2's tuple-space half (M5-06).** Asked for by the caller that builds a report; a caller
        // that does not pays nothing. Computed here because `all_changes` is already in hand — a
        // second fold on the merge path would be the cost this out-parameter exists to avoid.
        coverage: Option<&mut KeptEffectCoverage>,
    ) -> Result<Blake2b256Hash, String> {
        let history_reader = history_repository.get_history_reader(base_state).await;
        let base_reader = history_reader.reader_binary();

        // Combine all state changes + mergeable diffs.
        let all_changes = to_merge.iter().fold(StateChange::empty(), |acc, b| {
            StateChange::combine(&acc, &b.state_changes)
        });
        if let Some(slot) = coverage {
            *slot = kept_effect_coverage(
                to_merge.iter().map(|chain| &chain.state_changes),
                &all_changes,
            );
        }
        let mut mergeable_diffs: NumberChannelsDiff = BTreeMap::new();
        for b in to_merge {
            for (k, v) in &b.event_log_index.number_channels_data {
                let entry = mergeable_diffs.entry(*k).or_insert(0);
                let sum = entry.checked_add(*v).ok_or_else(|| {
                    format!(
                        "number channel diff accumulation overflow: {entry} + {v} does not fit i64"
                    )
                })?;
                *entry = sum;
            }
        }

        // Pre-compute the mergeable-channel override actions.
        let mut overrides: BTreeMap<
            Blake2b256Hash,
            HotStoreTrieAction<SortedProc, BindPattern, ListParWithRandom, TaggedContinuation>,
        > = BTreeMap::new();
        for (hash, diff) in &mergeable_diffs {
            let changes = all_changes
                .datums_changes
                .get(hash)
                .cloned()
                .unwrap_or_default();
            let action =
                calculate_number_channel_merge(*hash, *diff, &changes, history_reader.as_ref())
                    .await?;
            overrides.insert(*hash, action);
        }

        let trie_actions = compute_trie_actions(
            &all_changes,
            base_reader.as_ref(),
            mergeable_diffs.clone(),
            |hash, _changes, _chs| overrides.get(hash).cloned(),
        )
        .await?;

        // **`reset_volatile`, not `reset`** (the programme's L2). `reset` publishes `base_state` as
        // `CURRENT_ROOT` before the merged trie exists, so a crash between it and the checkpoint below
        // left the node naming an *ancestor* on restart — neither the pre-merge nor the post-merge
        // state. The base is still validated; only the publication moves to the one place where the
        // merged state is real.
        let reset_repo = history_repository
            .reset_volatile(base_state)
            .await
            .map_err(|e| e.to_string())?;
        let new_repo = reset_repo
            .do_checkpoint_with_native(&trie_actions, native_changes)
            .await
            .map_err(|e| e.to_string())?;
        Ok(new_repo.root())
    }
}

// --- observability for a start-up replay ------------------------------------
//
// Indexing every stored block is the expensive half of a restart, and the port reported nothing about
// it: no progress, no count, and no hint that an "unresponsive" node was in fact working through its
// DAG (#60). These counters make that visible; the node logs them from its block-index closure while a
// replay runs (`wire_block_processing` in `node_runtime.rs`).
static INDEX_CALLS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static INDEX_REPLAY_FALLBACKS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static INDEX_REPLAY_MILLIS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// How many blocks had to be **re-indexed** because their sidecar was written before native effects
/// carried the deploy that made them (#280).
///
/// A migration that happens silently is a migration nobody can tell from "nothing happened", which is
/// this repository's recurring failure: the counter is what makes the transition observable, and it must
/// fall to zero and stay there once every block in the store has been replayed.
static LEGACY_SIDECARS_REGENERATED: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);
static INDEX_REPLAY_SAVE_FAILURES: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);
static INDEX_CACHE_PRUNED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static INDEX_CACHE_CAPACITY_EVICTED: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);
static INDEX_CACHE_LEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// A snapshot of the block-index counters, for a node's progress line.
#[derive(Clone, Copy, Debug, Default)]
pub struct IndexStats {
    pub calls: u64,
    pub replay_fallbacks: u64,
    pub replay_millis: u64,
    pub replay_save_failures: u64,
    pub cache_len: u64,
    pub cache_pruned: u64,
    pub cache_capacity_evicted: u64,
}

impl IndexStats {
    /// Read the counters. Relaxed ordering throughout: this is a progress report, not a barrier.
    pub fn read() -> Self {
        use std::sync::atomic::Ordering::Relaxed;
        IndexStats {
            calls: INDEX_CALLS.load(Relaxed),
            replay_fallbacks: INDEX_REPLAY_FALLBACKS.load(Relaxed),
            replay_millis: INDEX_REPLAY_MILLIS.load(Relaxed),
            replay_save_failures: INDEX_REPLAY_SAVE_FAILURES.load(Relaxed),
            cache_len: INDEX_CACHE_LEN.load(Relaxed),
            cache_pruned: INDEX_CACHE_PRUNED.load(Relaxed),
            cache_capacity_evicted: INDEX_CACHE_CAPACITY_EVICTED.load(Relaxed),
        }
    }

    /// One line, for a log: what indexing has cost so far.
    pub fn summary(&self) -> String {
        format!(
            "{} blocks indexed, {} replay fallbacks ({} ms, {} not persisted), index cache {} entries, {} pruned, cap {}, {} capacity evicted",
            self.calls,
            self.replay_fallbacks,
            self.replay_millis,
            self.replay_save_failures,
            self.cache_len,
            self.cache_pruned,
            BLOCK_INDEX_CACHE_MAX_ENTRIES,
            self.cache_capacity_evicted
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn chain(id: u8, cost: i64) -> DeployChainIndex {
        DeployChainIndex {
            native_effects: Vec::new(),
            first_deploy_ordinal: 0,
            native_ordinals: BTreeMap::new(),
            host_block: Blake2b256Hash::from_bytes([id; 32]),
            deploys_with_cost: BTreeSet::from([DeployIdWithCost { id: vec![id], cost }]),
            pre_state_hash: Blake2b256Hash::from_bytes([0u8; 32]),
            post_state_hash: Blake2b256Hash::from_bytes([0u8; 32]),
            event_log_index: EventLogIndex::empty(),
            state_changes: StateChange::empty(),
            cost_moves: BTreeMap::new(),
            executor: String::new(),
        }
    }

    #[test]
    fn deploy_chain_cost_sums() {
        let a = chain(1, 5);
        let b = chain(2, 7);
        assert_eq!(DeployChainIndex::deploy_chain_cost(&a), 5);
        assert_eq!(DeployChainIndex::deploy_chain_cost(&b), 7);
    }

    /// **Equality is the same key as ordering and hashing** — `(host_block, post_state_hash,
    /// deploys_with_cost)`; see the `Ord` impl above for why, and for the hang that proved it.
    ///
    /// Until #281 this test asserted the opposite: equality was over `deploysWithCost` alone (the Scala
    /// override), so two chains of *different blocks* with the same deploy set were equal while the
    /// order called them apart. That is legal in Scala, where a `TreeMap` reads only the `Ordering`, and
    /// it is not legal in Rust, where `BTreeMap`/`BTreeSet`/`sort` read the order as the identity. Its
    /// cost was not a slower search but a **lost chain** — a `BTreeSet` of chains held one of two
    /// distinct members. Inverted rather than deleted, so the correction stands where the claim stood.
    #[test]
    fn equality_is_the_same_key_as_ordering_and_hashing() {
        let a = chain(1, 5);
        let mut b = chain(1, 5);
        // A different host block is a different chain.
        b.host_block = Blake2b256Hash::from_bytes([9; 32]);
        assert_ne!(a, b, "chains of different blocks are different chains");
        assert_ne!(
            a.cmp(&b),
            Ordering::Equal,
            "and the order agrees with that, which is the requirement Rust imposes on the pair"
        );
        // Different cost — not equal, and ordered apart for the same reason.
        let c = chain(1, 6);
        assert_ne!(a, c);
        assert_ne!(a.cmp(&c), Ordering::Equal);
        // A chain is equal to itself, both ways round.
        assert_eq!(a, chain(1, 5));
        assert_eq!(a.cmp(&chain(1, 5)), Ordering::Equal);
    }

    #[test]
    fn deploys_are_conflicting_by_shared_id() {
        let a = chain(1, 5);
        let mut b = chain(1, 5);
        // Same deploy id -> conflicting (shared id), regardless of event logs.
        b.host_block = Blake2b256Hash::from_bytes([9; 32]);
        assert!(DeployChainIndex::deploys_are_conflicting(&a, &b));
        // Different ids, empty event logs -> not conflicting.
        assert!(!DeployChainIndex::deploys_are_conflicting(
            &chain(1, 5),
            &chain(2, 5)
        ));
    }

    fn msg(id: u8, parents: &[u8], seen: &[u8]) -> Message<BlockHash, Validator> {
        let hash = |b: u8| BlockHash::new([b; 32]);
        Message {
            id: hash(id),
            height: rchain_shared::refined::BlockHeight::zero(),
            sender: Validator::new([id; 65]),
            sender_seq: rchain_shared::refined::SeqNum::zero(),
            bonds_map: BTreeMap::new(),
            parents: parents.iter().map(|&b| hash(b)).collect(),
            fringe: BTreeSet::new(),
            seen: Arc::new(seen.iter().map(|&b| hash(b)).collect()),
        }
    }

    #[test]
    fn merge_scope_genesis_returns_genesis_as_base() {
        let g = msg(1, &[], &[1]);
        let c = msg(2, &[1], &[1, 2]);
        let dag = BTreeMap::from([(g.id, g.clone()), (c.id, c.clone())]);

        let (scope, base) = MergeScope::from_fringes(
            &[c.id].into_iter().collect(),
            &BTreeSet::new(),
            &BTreeSet::new(),
            &dag,
        )
        .unwrap();
        // Final scope empty -> genesis is the base; conflict scope excludes it.
        assert!(scope.final_scope.is_empty());
        assert_eq!(scope.conflict_scope, [c.id].into_iter().collect());
        assert_eq!(base, Some(g.id));
    }

    /// A non-empty final fringe: the final scope is what the final fringe has *seen* (a block's
    /// `seen` set includes itself, so the fringe block is in it), there is no base block to return,
    /// and the conflict scope is the merge fringe's own ancestors minus the final scope — here
    /// empty, because the merge fringe is the final fringe.
    #[test]
    fn merge_scope_with_a_final_fringe_has_no_base() {
        let g = msg(1, &[], &[1]);
        let c = msg(2, &[1], &[1, 2]);
        let dag = BTreeMap::from([(g.id, g.clone()), (c.id, c.clone())]);

        let (scope, base) = MergeScope::from_fringes(
            &[c.id].into_iter().collect(),
            &[c.id].into_iter().collect(),
            &BTreeSet::new(),
            &dag,
        )
        .expect("a well-formed dag");

        assert_eq!(
            scope.final_scope,
            [g.id, c.id].into_iter().collect::<BTreeSet<_>>(),
            "the final scope is what the final fringe has seen"
        );
        assert!(
            scope.conflict_scope.is_empty(),
            "the merge fringe is the final fringe, so nothing is left to merge"
        );
        assert_eq!(base, None, "a non-empty final scope has no base block");
    }

    /// **Law 113's base guard.** A non-empty final fringe must never fall back to genesis, even when
    /// the final scope happens to be empty (a child carries the same fringe, so `between` is empty).
    /// The old condition keyed on `f_scope_ids` and returned genesis here — the strongest form of an
    /// undone finalised write.
    #[test]
    fn a_non_empty_final_fringe_never_falls_back_to_genesis() {
        let g = msg(1, &[], &[1]);
        let c = msg(2, &[1], &[1, 2]);
        let dag = BTreeMap::from([(g.id, g.clone()), (c.id, c.clone())]);

        let (scope, base) = MergeScope::from_fringes(
            &[c.id].into_iter().collect(),
            &[c.id].into_iter().collect(),
            &[c.id].into_iter().collect(), // a child carries the same fringe: between is empty
            &dag,
        )
        .expect("a well-formed dag");

        assert!(
            scope.final_scope.is_empty(),
            "between(final, prune) is empty"
        );
        assert_eq!(
            base, None,
            "a non-empty final fringe must not use genesis as its base"
        );
    }

    /// **Law 113's native-write guard is bounded (`Rchain.MergeScope.KeptRule`).** A conflict-scope
    /// block that does not descend from the final fringe is a **fork**: the final scope stays the
    /// trimmed layer `{f}` and the fork is named so `merge` rejects its chains. The old rule widened
    /// the final scope to the whole finalised closure so the conflict relation could see `h`; that
    /// read is unbounded, and a checkpoint joiner could not hydrate the closure's pre-states
    /// (`unknown root`, cold-rejoin 2026-11-17). The closure is never a scope.
    #[test]
    fn a_non_descendant_conflict_block_is_a_fork_and_the_final_scope_stays_trimmed() {
        let h = msg(1, &[], &[1]); // older finalised writer
        let f = msg(2, &[1], &[1, 2]); // the final fringe
        let c = msg(3, &[], &[3]); // a fork that does not see the final fringe
        let dag = BTreeMap::from([(h.id, h.clone()), (f.id, f.clone()), (c.id, c.clone())]);

        let (scope, _) = MergeScope::from_fringes(
            &[c.id].into_iter().collect(), // merge fringe
            &[f.id].into_iter().collect(), // final fringe
            &[h.id].into_iter().collect(), // a child carries the older fringe: prune = {h}
            &dag,
        )
        .expect("a well-formed dag");

        assert_eq!(
            scope.final_scope,
            [f.id].into_iter().collect::<BTreeSet<_>>(),
            "the final scope is the trimmed layer"
        );
        assert!(
            !scope.final_scope.contains(&h.id),
            "the closure is never read: a joiner cannot hydrate it"
        );
        assert_eq!(
            scope.fork_blocks,
            [c.id].into_iter().collect::<BTreeSet<_>>(),
            "the non-descendant is named as a fork, so its chains are rejected"
        );
        assert!(scope.conflict_scope.contains(&c.id));
    }

    /// **A child that finalised nothing is not a prune frontier.** A refused block is inserted with
    /// an empty fringe; treating it as the lowest fringe made `between(final_fringe, ∅)` the whole
    /// ancestry, and a checkpoint joiner then indexed a height-2 block whose pre-state it never
    /// hydrated (`unknown root`, measured 2026-11-17). The derived-empty prune frontier is the final
    /// fringe itself, so the final scope is empty rather than the closure.
    #[test]
    fn a_child_that_finalised_nothing_does_not_widen_the_final_scope_to_the_closure() {
        let h = msg(1, &[], &[1]); // an older finalised block
        let f = msg(2, &[1], &[1, 2]); // the final fringe
        let c = msg(3, &[], &[1, 2, 3]); // a child of f that finalised nothing (e.g. refused)
        let dag = BTreeMap::from([(h.id, h.clone()), (f.id, f.clone()), (c.id, c.clone())]);
        let child_map = BTreeMap::from([(f.id, BTreeSet::from([c.id]))]);

        let (scope, base) = MergeScope::from_dag(
            &[c.id].into_iter().collect(), // merge fringe
            &[f.id].into_iter().collect(), // final fringe
            &child_map,
            &dag,
        )
        .expect("a well-formed dag");

        assert!(
            scope.final_scope.is_empty(),
            "no derived child frontier means no finalised layer beyond the final fringe, not the closure"
        );
        assert_eq!(
            base, None,
            "a non-empty final fringe must not use genesis as its base"
        );
        assert_eq!(
            scope.conflict_scope,
            [c.id].into_iter().collect::<BTreeSet<_>>(),
            "the child is still what the merge reconciles"
        );
    }

    /// A child that *did* finalise something is still the prune frontier, and bounds the scope.
    #[test]
    fn a_finalising_child_still_bounds_the_final_scope() {
        let h = msg(1, &[], &[1]);
        let f = msg(2, &[1], &[1, 2]);
        let mut c = msg(3, &[], &[1, 2, 3]); // finalised {h}
        c.fringe = [h.id].into_iter().collect();
        let dag = BTreeMap::from([(h.id, h.clone()), (f.id, f.clone()), (c.id, c.clone())]);
        let child_map = BTreeMap::from([(f.id, BTreeSet::from([c.id]))]);

        let (scope, _) = MergeScope::from_dag(
            &[c.id].into_iter().collect(),
            &[f.id].into_iter().collect(),
            &child_map,
            &dag,
        )
        .expect("a well-formed dag");

        assert_eq!(
            scope.final_scope,
            [f.id].into_iter().collect::<BTreeSet<_>>(),
            "between(f, h) is the trimmed layer {{f}}"
        );
    }

    /// A merge fringe that has *seen* a block the final fringe has not: that block is the conflict
    /// scope, because it is what merging has to reconcile.
    #[test]
    fn merge_scope_conflicts_are_the_fringe_blocks_the_final_fringe_has_not_seen() {
        // g <- a <- b, with `a` seen only by `b`; the final fringe is `a`, the merge fringe is `b`.
        let g = msg(1, &[], &[1]);
        let a = msg(2, &[1], &[1, 2]);
        let b = msg(3, &[2], &[1, 2, 3]);
        let dag = BTreeMap::from([(g.id, g.clone()), (a.id, a.clone()), (b.id, b.clone())]);

        let (scope, base) = MergeScope::from_fringes(
            &[b.id].into_iter().collect(),
            &[a.id].into_iter().collect(),
            &BTreeSet::new(),
            &dag,
        )
        .expect("a well-formed dag");

        assert_eq!(
            scope.final_scope,
            [g.id, a.id].into_iter().collect::<BTreeSet<_>>()
        );
        assert_eq!(
            scope.conflict_scope,
            [b.id].into_iter().collect::<BTreeSet<_>>(),
            "b is seen by the merge fringe only, so it is what must be merged"
        );
        assert_eq!(base, None);
    }

    /// **A pinned fringe still grows the conflict scope when a parent advances (C201).**
    ///
    /// `from_dag`'s base half is derived from the fringes alone — `final_scope`, the base and the base
    /// state — so a fringe that cannot advance cannot advance the base either. The **conflict scope** is
    /// the other half: it is `merge_fringe.seen \ final_fringe.seen`, derived from the *parents*.
    ///
    /// That is the fact that bounds C201's diagnosis, and it was written because the A2 rig measured a
    /// pre-state that never changed across 133 parent sets while one parent advanced to height 122
    /// (`spec/audit/evidence/c201/`). With the fringe held fixed, a parent further along contributes
    /// strictly more to the scope — so **the scope is not where that constancy comes from**, and a pinned
    /// fringe alone cannot explain it. What is left is that those blocks' chains were rejected in the
    /// merge, or that the caller never handed the merge an advancing parent at all.
    ///
    /// A `from_dag` that derived the conflict scope from the fringe rather than the parents would fail
    /// this, which is the mutation it exists to catch.
    #[test]
    fn a_pinned_fringe_still_grows_the_conflict_scope_with_a_parent_that_advances() {
        // g <- x2 <- x3 <- x4, with y a sibling off g that never advances.
        let g = msg(1, &[], &[1]);
        let y = msg(2, &[1], &[1, 2]);
        let x2 = msg(3, &[1], &[1, 3]);
        let x3 = msg(4, &[3], &[1, 3, 4]);
        let x4 = msg(5, &[4], &[1, 3, 4, 5]);
        let dag = BTreeMap::from([
            (g.id, g.clone()),
            (y.id, y.clone()),
            (x2.id, x2.clone()),
            (x3.id, x3.clone()),
            (x4.id, x4.clone()),
        ]);
        // The fringe neither parent can advance past — `g` alone, which is the stalled-network shape.
        let pinned: BTreeSet<BlockHash> = [g.id].into_iter().collect();
        let no_children: BTreeMap<BlockHash, BTreeSet<BlockHash>> = BTreeMap::new();

        let scope_of = |x: &Message<BlockHash, Validator>| {
            MergeScope::from_dag(
                &[x.id, y.id].into_iter().collect(),
                &pinned,
                &no_children,
                &dag,
            )
            .expect("a well-formed dag")
        };
        let (early, base_early) = scope_of(&x2);
        let (late, base_late) = scope_of(&x4);

        assert_eq!(
            early.final_scope, late.final_scope,
            "the fringe-derived half is the pinned one, which is the premise"
        );
        assert_eq!(base_early, base_late, "and so is the base it implies");
        assert!(
            early.conflict_scope.len() < late.conflict_scope.len(),
            "the parent-derived half grows with the parent: {} then {}",
            early.conflict_scope.len(),
            late.conflict_scope.len()
        );
        assert!(
            late.conflict_scope.contains(&x4.id),
            "and the block the advancing parent added is in it"
        );
    }

    /// A fringe hash that is **not in the DAG** is an error naming which fringe and which hash —
    /// never a silent omission, which would merge a scope that is quietly missing a branch.
    #[test]
    fn a_fringe_hash_absent_from_the_dag_is_an_error_naming_the_fringe() {
        let g = msg(1, &[], &[1]);
        let c = msg(2, &[1], &[1, 2]);
        let dag = BTreeMap::from([(g.id, g.clone()), (c.id, c.clone())]);
        let missing = BlockHash::new([9u8; 32]);

        let err = MergeScope::from_fringes(
            &[missing].into_iter().collect(),
            &BTreeSet::new(),
            &BTreeSet::new(),
            &dag,
        )
        .expect_err("the merge fringe is not in the dag");
        assert!(
            err.starts_with("merge fringe not in dag: "),
            "the error names the fringe: {err}"
        );
        assert!(err.contains(&missing.to_hex()), "{err}");

        let err = MergeScope::from_fringes(
            &BTreeSet::new(),
            &[missing].into_iter().collect(),
            &BTreeSet::new(),
            &dag,
        )
        .expect_err("the final fringe is not in the dag");
        assert!(err.starts_with("final fringe not in dag: "), "{err}");

        let err = MergeScope::from_fringes(
            &BTreeSet::new(),
            &BTreeSet::new(),
            &[missing].into_iter().collect(),
            &dag,
        )
        .expect_err("the prune fringe is not in the dag");
        assert!(err.starts_with("prune fringe not in dag: "), "{err}");
    }

    /// `prune_cache` is advisory: with nothing cached it returns without touching anything, and the
    /// hashes it is given are simply not there. The interesting property is that it never panics on
    /// a hashes-not-present input — it runs on the finalization path, where a panic would stop the
    /// node.
    #[test]
    fn pruning_a_cache_that_holds_nothing_is_a_no_op() {
        BlockIndex::prune_cache(&[]);
        BlockIndex::prune_cache(&[BlockHash::new([1u8; 32]), BlockHash::new([2u8; 32])]);
    }

    /// The cache must stay bounded even when finality never advances, and eviction must not invalidate
    /// an index already handed to a merge. The latter is the reason entries are `Arc`-shared: removing
    /// the cache's reference only changes whether the next lookup recomputes it.
    #[test]
    fn capacity_eviction_bounds_the_cache_and_keeps_in_flight_indices_alive() {
        let first_hash = block_hash(0);
        let first = Arc::new(BlockIndex {
            block_hash: first_hash,
            deploy_chains: Vec::new(),
        });
        let mut cache = BlockIndexCache::default();
        assert_eq!(cache.insert(first_hash, Arc::clone(&first)), 0);

        let mut last = Arc::clone(&first);
        for id in 1..=BLOCK_INDEX_CACHE_MAX_ENTRIES {
            let hash = block_hash(u16::try_from(id).expect("cache test id fits in u16"));
            last = Arc::new(BlockIndex {
                block_hash: hash,
                deploy_chains: Vec::new(),
            });
            cache.insert(hash, Arc::clone(&last));
        }

        assert_eq!(cache.len(), BLOCK_INDEX_CACHE_MAX_ENTRIES);
        assert!(
            cache.get(&first_hash).is_none(),
            "the least-recently-used cache entry is evicted"
        );
        assert_eq!(
            first.block_hash, first_hash,
            "an in-flight Arc remains valid after cache eviction"
        );
        let cached_last = cache
            .get(&last.block_hash)
            .expect("the newest index remains cached");
        assert!(Arc::ptr_eq(&cached_last, &last));
    }

    /// A hit refreshes recency. This distinguishes the shipped policy from FIFO: after filling the
    /// cache, touching the oldest entry must keep it resident when one new entry arrives, and the
    /// second-oldest entry is the one evicted.
    #[test]
    fn a_cache_hit_refreshes_lru_recency() {
        let mut cache = BlockIndexCache::default();
        for id in 0..u16::try_from(BLOCK_INDEX_CACHE_MAX_ENTRIES).expect("cache bound fits in u16")
        {
            let hash = block_hash(id);
            cache.insert(
                hash,
                Arc::new(BlockIndex {
                    block_hash: hash,
                    deploy_chains: Vec::new(),
                }),
            );
        }

        let oldest = block_hash(0);
        let second_oldest = block_hash(1);
        let _ = cache.get(&oldest).expect("oldest entry is resident");

        let newcomer = block_hash(
            u16::try_from(BLOCK_INDEX_CACHE_MAX_ENTRIES).expect("cache bound fits in u16"),
        );
        cache.insert(
            newcomer,
            Arc::new(BlockIndex {
                block_hash: newcomer,
                deploy_chains: Vec::new(),
            }),
        );

        assert!(
            cache.get(&oldest).is_some(),
            "the refreshed entry stays resident"
        );
        assert!(
            cache.get(&second_oldest).is_none(),
            "the least-recently-used entry is evicted"
        );
        assert!(cache.get(&newcomer).is_some());
        assert_eq!(cache.len(), BLOCK_INDEX_CACHE_MAX_ENTRIES);
    }

    /// Explicit finality pruning must also remove its bookkeeping entry; otherwise the queue used to
    /// enforce the hard bound would become the new unbounded structure.
    #[test]
    fn finality_pruning_removes_cache_order_bookkeeping_too() {
        let mut cache = BlockIndexCache::default();
        for id in 0..4u16 {
            let hash = block_hash(id);
            cache.insert(
                hash,
                Arc::new(BlockIndex {
                    block_hash: hash,
                    deploy_chains: Vec::new(),
                }),
            );
        }

        assert_eq!(cache.remove_many(&[block_hash(1), block_hash(3)]), 2);
        assert_eq!(cache.len(), 2);
        assert_eq!(cache.insertion_order.len(), 2);
        assert!(cache.get(&block_hash(1)).is_none());
        assert!(cache.get(&block_hash(3)).is_none());
    }

    fn block_hash(id: u16) -> BlockHash {
        let mut bytes = [0u8; 32];
        bytes[..2].copy_from_slice(&id.to_le_bytes());
        BlockHash::new(bytes)
    }

    /// The rejections a finaliser declares, as a one-element set — the per-block fact the derivation
    /// folds. Named `finaliser_rejects` rather than `fringe_data`: there is no record type any more.
    fn finaliser_rejects(marker: u8) -> BTreeSet<Vec<u8>> {
        [vec![marker]].into_iter().collect()
    }

    /// **The merge's rejection map is keyed by block, for the final scope only — absence means "not
    /// rejected".**
    ///
    /// This replaces `rejections_are_indexed_for_the_final_scope_only`. That test asserted the merge
    /// built its map by walking every fringe in `fringe_states` and cloning each set — the whole-DAG
    /// shape, with a *bound* (50 fringes × 10 blocks became 500 clones). **Both the store and that
    /// walk retired** (Law 66/68; C250's residue, C270): the derivation is per-block now and lives at
    /// the caller (`multi_parent_casper.rs::final_scope_rejections`), bounded by the fringe's members
    /// and their children rather than by the DAG. What is left here, and what `merge` itself reads,
    /// is the *shape*: one entry per final-scope block, the union of that fringe's finalisers, and
    /// **absence read as "not rejected"** (`merge`'s `_ => false`).
    ///
    /// The old test's bound half is not re-expressible here — there is no whole-DAG walk on this side
    /// of the call any more to be large — so it is *moved*, not weakened: the caller's derivation is
    /// where the bound now has to be shown, and the derivation is exercised over a real DAG by
    /// `casper/tests/merge_determinism.rs`. What stays here is the part `merge` owns.
    #[test]
    fn rejections_are_keyed_by_block_for_the_final_scope_and_absence_means_not_rejected() {
        // A fringe of three blocks, finalised by two blocks that both rejected the deploy `7`.
        let members: BTreeSet<BlockHash> = [490u16, 491, 492].into_iter().map(block_hash).collect();
        let map = rejections_of_fringe(&members, [finaliser_rejects(7), finaliser_rejects(7)]);

        assert_eq!(
            map.len(),
            3,
            "one entry per fringe member — keyed by block, not by a fringe key"
        );
        for h in &members {
            assert_eq!(
                map.get(h).expect("every member of the fringe has an entry"),
                &finaliser_rejects(7),
                "and the entry is the finalisers' rejected set"
            );
        }
        // The merge's own read: a block the derivation did not put in the map is not rejected
        // (`_ => false`), and a deploy outside the set is not rejected either.
        let absent = block_hash(499);
        assert!(
            !map.get(&absent).is_some_and(|rej| rej.contains(&vec![7u8])),
            "absence reads as 'not rejected'"
        );
        assert!(
            !map.get(&block_hash(490))
                .is_some_and(|rej| rej.contains(&vec![9u8])),
            "and so does a deploy the set does not name"
        );
    }

    /// **A disagreement between a fringe's finalisers is a union, not a written value.**
    ///
    /// This replaces `two_caches_of_one_block_set_reject_differently`, C215's second link. That test
    /// showed the merge's *input* was a function of the cache: two finalisers of one fringe wrote one
    /// key, last write won, and the two arrival orders read different records → different verdicts on
    /// the same chain. **The key retired with the store** (Law 66/68; C250's residue, C270), so that
    /// collision cannot arise — there is no one-key-many-bases to be written — and the assertion is
    /// re-expressed around what replaced it: the map is folded by **union**, so it is the same value
    /// in either arrival order, and it is *not* vacuously so (the two finalisers' sets differ, and
    /// the union is strictly larger than either).
    ///
    /// This is the property the whole unit exists for: the merge's answer is a function of the blocks,
    /// not of the order they arrived in.
    #[test]
    fn a_disagreement_between_a_fringes_finalisers_is_a_union_not_a_written_value() {
        let members: BTreeSet<BlockHash> = (490u16..500).map(block_hash).collect();

        // Two finalisers of *one* fringe that disagree about what it rejected — the C215 pair.
        let a = finaliser_rejects(7);
        let b = finaliser_rejects(8);
        assert_ne!(
            a, b,
            "the finalisers disagree — without this the union test says nothing"
        );

        let forward = rejections_of_fringe(&members, [a.clone(), b.clone()]);
        let reversed = rejections_of_fringe(&members, [b.clone(), a.clone()]);
        assert_eq!(
            forward, reversed,
            "arrival order does not reach the map: the fold is a union, so every node holding these \
             blocks derives the same rejections"
        );

        // …and the union is not a constant: it is strictly the two finalisers' sets together, larger
        // than either alone, so the equality above is about the union and not about an empty map.
        let expected: BTreeSet<Vec<u8>> = a.union(&b).cloned().collect();
        let block = block_hash(495);
        assert_eq!(
            forward.get(&block),
            Some(&expected),
            "the entry is the union of what the finalisers rejected"
        );
        assert!(
            expected.len() > a.len() && expected.len() > b.len(),
            "the union is strictly larger than either finaliser's set — the disagreement is not folded \
             away, it is *added*"
        );
    }
}

#[cfg(test)]
mod merge_relation_tests {
    use super::*;

    use rchain_rspace::trace::event::Produce as RProduce;

    fn hash(byte: u8) -> Blake2b256Hash {
        Blake2b256Hash::from_bytes([byte; 32])
    }

    fn deploy_id(byte: u8, cost: i64) -> DeployIdWithCost {
        DeployIdWithCost {
            id: vec![byte],
            cost,
        }
    }

    /// A deploy index whose event log touches one produce (so conflicts/dependencies can be built).
    fn deploy_index(id: Vec<u8>, cost: i64, channel: u8) -> DeployIndex {
        let produce = RProduce::apply(&format!("chan{channel}"), &format!("datum{channel}"), false);
        DeployIndex {
            deploy_id: id,
            cost,
            event_log_index: EventLogIndex {
                produces_linear: [produce.clone()].into_iter().collect(),
                ..Default::default()
            },
        }
    }

    fn chain(host: u8, post: u8, deploys: &[(u8, i64, u8)]) -> DeployChainIndex {
        DeployChainIndex {
            native_effects: Vec::new(),
            first_deploy_ordinal: 0,
            native_ordinals: BTreeMap::new(),
            host_block: hash(host),
            deploys_with_cost: deploys
                .iter()
                .map(|(id, cost, _)| deploy_id(*id, *cost))
                .collect(),
            pre_state_hash: hash(0),
            post_state_hash: hash(post),
            event_log_index: deploys
                .iter()
                .fold(EventLogIndex::empty(), |acc, (_, _, ch)| {
                    // A test chain's diffs are small; an error here would be a test bug, not a merge path.
                    EventLogIndex::combine(&acc, &deploy_index(vec![1], 0, *ch).event_log_index)
                        .expect("a test chain's accumulation cannot overflow")
                }),
            state_changes: StateChange::empty(),
            cost_moves: BTreeMap::new(),
            executor: String::new(),
        }
    }

    /// `DeployIndex` orders by **deploy id**, not cost: the rejection-option search sorts deploys by
    /// id, so two deploys with the same cost are distinguished only by their id.
    #[test]
    fn a_deploy_index_orders_by_id() {
        let a = deploy_index(vec![1], 100, 1);
        let b = deploy_index(vec![2], 1, 2);
        assert!(a < b, "id 1 sorts before id 2 regardless of cost");
        assert_eq!(
            a.deploy_id,
            vec![1],
            "the ordering key is the id field itself"
        );
        assert_eq!(DeployIndex::sys_slash_deploy_id(), vec![1]);
        assert_eq!(DeployIndex::sys_close_block_deploy_id(), vec![2]);
        assert_eq!(DeployIndex::sys_empty_deploy_id(), vec![3]);
        assert_eq!(DeployIndex::SYS_SLASH_DEPLOY_COST, 0);
    }

    /// **A chain's equality, ordering and hash are one key** — `(host_block, post_state_hash,
    /// deploys_with_cost)` — which is what Rust requires of a type used as a `BTreeMap`/`BTreeSet` key.
    ///
    /// Until #281 this test asserted the *mismatch*: "equality over the deploy set (the Scala override),
    /// ordering over `(host_block, post_state_hash)` … pinned here so the mismatch is visible rather
    /// than latent." It was visible, and it still hung the merge. Chains of one block are equal on the
    /// hash pair and distinct on the deploy set, so the dependency map the chain-level native relation
    /// builds could hold one key whose own value looked that key up again — and `traverse_tree`, which
    /// had no visited set, walked a one-element cycle until CI's 45-minute job limit killed the job. The
    /// debt the pin marked is paid here rather than carried further.
    #[test]
    fn a_chains_equality_ordering_and_hash_are_one_key() {
        let a = chain(1, 2, &[(1, 10, 1)]);
        let mut b = chain(9, 8, &[(1, 10, 1)]);
        b.pre_state_hash = hash(7);

        assert_ne!(
            a, b,
            "same deploys, different block hashes — different chains, so not equal"
        );
        assert_ne!(
            a.cmp(&b),
            Ordering::Equal,
            "and the ordering agrees with that, which is the whole requirement"
        );

        // Identical in every part of the key: equal, and ordered equal.
        let identical = chain(1, 2, &[(1, 10, 1)]);
        assert_eq!(a, identical);
        assert_eq!(a.cmp(&identical), Ordering::Equal);

        // A different deploy set on the same hashes is a different chain: the deploy key is the
        // tie-breaker the hash pair alone does not carry.
        let different_deploys = chain(1, 2, &[(2, 5, 1)]);
        assert_ne!(a, different_deploys);
        assert_ne!(a.cmp(&different_deploys), Ordering::Equal);

        // The Scala ordering's primary pair still decides chains of *different* blocks, so the relative
        // order the merge relied on is unchanged: post-state hash 2 sorts before 3.
        let later_post = chain(1, 3, &[(1, 10, 1)]);
        assert!(a < later_post, "post state hash 2 < 3");
    }

    /// `deploy_chain_cost` is the sum of the member costs (the merge's cost objective).
    #[test]
    fn the_chain_cost_is_the_sum_of_its_deploys() {
        let c = chain(1, 2, &[(1, 10, 1), (2, 5, 2), (3, 0, 3)]);
        assert_eq!(DeployChainIndex::deploy_chain_cost(&c), 15);
        assert_eq!(DeployChainIndex::deploy_chain_cost(&chain(1, 2, &[])), 0);
    }

    /// Two chains that share a deploy id conflict (the same deploy cannot be in both branches), and
    /// so do two chains whose event logs conflict — but *disjoint, non-conflicting* chains do not.
    #[test]
    fn chain_conflicts_cover_the_id_overlap_and_the_event_relation() {
        let a = chain(1, 2, &[(1, 10, 1)]);
        let shared_id = chain(3, 4, &[(1, 10, 9)]);
        let disjoint = chain(5, 6, &[(2, 10, 2)]);

        assert!(
            DeployChainIndex::deploys_are_conflicting(&a, &shared_id),
            "a shared deploy id is a conflict"
        );
        assert!(
            !DeployChainIndex::deploys_are_conflicting(&a, &disjoint),
            "disjoint deploys on different channels do not conflict"
        );

        // Two chains that destroy the *same* produce (different ids, same channel) conflict through
        // their event logs, not through their ids — the second half of the relation.
        let produced = RProduce::apply(&"shared".to_string(), &"datum".to_string(), false);
        let destroys = |id: u8, host: u8, produced: RProduce| DeployChainIndex {
            native_effects: Vec::new(),
            first_deploy_ordinal: 0,
            native_ordinals: BTreeMap::new(),
            host_block: hash(host),
            deploys_with_cost: [deploy_id(id, 0)].into_iter().collect(),
            pre_state_hash: hash(0),
            post_state_hash: hash(host),
            event_log_index: EventLogIndex {
                produces_consumed: [produced].into_iter().collect(),
                ..Default::default()
            },
            state_changes: StateChange::empty(),
            cost_moves: BTreeMap::new(),
            executor: String::new(),
        };
        let first = destroys(10, 1, produced.clone());
        let second = destroys(11, 2, produced.clone());
        assert!(
            DeployChainIndex::deploys_are_conflicting(&first, &second),
            "both destroy the same produce: a conflict with no shared id"
        );
        assert!(
            !DeployChainIndex::deploys_are_conflicting(&first, &disjoint),
            "and a chain that touches neither the produce nor the id does not conflict"
        );
    }

    /// `branches_are_conflicting` lifts the same test to *sets* of chains: a shared id anywhere in
    /// either branch is a conflict, and so is a conflicting pair of combined event logs. It is
    /// fallible (AUDIT C41), so this test unwraps: a test chain's diffs are small.
    fn conflicts(a: &BTreeSet<Arc<DeployChainIndex>>, b: &BTreeSet<Arc<DeployChainIndex>>) -> bool {
        DeployChainIndex::branches_are_conflicting(a, b)
            .expect("a test chain's accumulation cannot overflow")
    }

    #[test]
    fn branch_conflicts_lift_the_chain_relation() {
        let a: BTreeSet<Arc<DeployChainIndex>> =
            [Arc::new(chain(1, 2, &[(1, 10, 1)]))].into_iter().collect();
        let b: BTreeSet<Arc<DeployChainIndex>> =
            [Arc::new(chain(3, 4, &[(1, 10, 9)]))].into_iter().collect();
        let c: BTreeSet<Arc<DeployChainIndex>> =
            [Arc::new(chain(5, 6, &[(2, 10, 2)]))].into_iter().collect();

        assert!(conflicts(&a, &b));
        assert!(!conflicts(&a, &c));
        // An empty branch conflicts with nothing.
        assert!(!conflicts(&BTreeSet::new(), &a));
    }

    /// `depends` between chains is the event-log dependency: a target that consumed what the source
    /// created depends on it. With disjoint logs it does not.
    #[test]
    fn chain_dependency_follows_the_event_logs() {
        let produce = RProduce::apply(&"chan".to_string(), &"datum".to_string(), false);
        let source = DeployChainIndex {
            native_effects: Vec::new(),
            first_deploy_ordinal: 0,
            native_ordinals: BTreeMap::new(),
            host_block: hash(1),
            deploys_with_cost: [deploy_id(1, 0)].into_iter().collect(),
            pre_state_hash: hash(0),
            post_state_hash: hash(1),
            event_log_index: EventLogIndex {
                produces_linear: [produce.clone()].into_iter().collect(),
                ..Default::default()
            },
            state_changes: StateChange::empty(),
            cost_moves: BTreeMap::new(),
            executor: String::new(),
        };
        // The target consumed the same produce.
        let target = DeployChainIndex {
            native_effects: Vec::new(),
            first_deploy_ordinal: 0,
            native_ordinals: BTreeMap::new(),
            host_block: hash(2),
            deploys_with_cost: [deploy_id(2, 0)].into_iter().collect(),
            pre_state_hash: hash(1),
            post_state_hash: hash(2),
            event_log_index: EventLogIndex {
                produces_consumed: [produce].into_iter().collect(),
                ..Default::default()
            },
            state_changes: StateChange::empty(),
            cost_moves: BTreeMap::new(),
            executor: String::new(),
        };

        assert!(DeployChainIndex::depends(&target, &source));
        assert!(!DeployChainIndex::depends(&source, &target));
        assert!(!DeployChainIndex::depends(&source, &source));
    }

    /// The deploy id is what the wire types carry too: `DeployIdWithCost` hashes and orders by both
    /// fields (the pair), unlike `DeployIndex` which orders by the id alone.
    #[test]
    fn a_deploy_with_cost_orders_by_id_then_cost() {
        let a = deploy_id(1, 100);
        let b = deploy_id(1, 5);
        let c = deploy_id(2, 0);
        assert!(b < a, "same id: the lower cost sorts first");
        assert!(a < c, "a lower id sorts first regardless of cost");
        // Hashing covers both fields (a `HashSet` keyed by the pair).
        let mut set = std::collections::HashSet::new();
        set.insert(a.clone());
        assert!(set.contains(&a));
    }
}

/// The falsifier for issue #74: a multi-parent merge must carry the **native** writes of the branches
/// it merges.
///
/// `DeployChainIndex::state_changes` is a `StateChange` - datums, continuations and joins only. Native
/// system-contract state (PoS pool/active/trusted/params, vault balances, registry) lives under
/// dedicated trie prefixes and produces no Rholang event, so it has no representation there. Before
/// this change `compute_merged_state` checkpointed a branch's tuple-space effects without its native
/// ones, and every PoS write in a merged branch - a `trust`, a `bond`, an epoch's activation, a
/// slashed stake - silently reverted. That is the state loss #74 reported (`getBonds` 3 -> 1 with no
/// slashing and no error), and it is why a one-validator chain (single parent, no merge) grew its
/// validator set while a multi-validator chain could not.
#[cfg(test)]
mod native_merge_tests {
    use super::*;

    use rchain_rspace::factory::create_history_repository;
    use rchain_rspace::native_store::PREFIX_POS;
    use rchain_shared::store_manager::InMemoryStoreManager;

    fn key(byte: u8) -> Blake2b256Hash {
        Blake2b256Hash::from_bytes([byte; 32])
    }

    async fn empty_repo() -> RhoHistoryRepository {
        let manager = InMemoryStoreManager::default();
        create_history_repository::<SortedProc, BindPattern, ListParWithRandom, TaggedContinuation>(
            &manager, "rspace",
        )
        .await
        .expect("an in-memory history repository")
    }

    /// **The two intra-block obligations, which the block-level rule never had** (#280).
    ///
    /// They are the half through which a chain-level relation could fix the incident and introduce a
    /// *different* lost write, which is why they are asserted rather than left to the implementation:
    ///
    /// - **order** — two chains of one block that write one slot are applied in **deploy order**, so
    ///   the slot holds the later chain's value. (The `(seen_count, host)` key the fold used before
    ///   cannot express this: two chains of one block tie on both, so their order was the `BTreeSet`'s.)
    /// - **dependency** — the later chain *depends* on the earlier one and not the reverse, because its
    ///   absolute value was computed on top of the earlier's. Without the edge, resolution could keep
    ///   the later chain and reject the earlier, applying a value built on a write the state does not
    ///   hold.
    #[tokio::test]
    async fn a_blocks_own_chains_are_ordered_and_dependent() {
        let base_repo = empty_repo().await;
        let base_state = base_repo.root();
        let shared = key(21);
        let host = BlockHash::new([0xa0; 32]);

        let chain = |ordinal: u32, id: u8, value: u8| DeployChainIndex {
            host_block: Blake2b256Hash::from_bytes(*host.as_bytes()),
            deploys_with_cost: BTreeSet::from([DeployIdWithCost {
                id: vec![id],
                cost: 0,
            }]),
            pre_state_hash: base_state,
            post_state_hash: base_state,
            event_log_index: EventLogIndex::empty(),
            state_changes: StateChange::empty(),
            cost_moves: BTreeMap::new(),
            executor: String::new(),
            native_effects: vec![NativeStoreAction::Put {
                prefix: PREFIX_POS,
                key: shared,
                value: vec![value],
            }],
            first_deploy_ordinal: ordinal,
            native_ordinals: BTreeMap::new(),
        };
        let earlier = chain(0, 1, 1);
        let later = chain(1, 2, 2);

        // **Dependency**: later → earlier, and never the reverse.
        let rel = NativeRelations {
            ancestry: &BTreeMap::new(),
        };
        assert!(
            rel.depends(&later, &earlier),
            "the later chain's value was computed on top of the earlier's, so it depends on it"
        );
        assert!(
            !rel.depends(&earlier, &later),
            "and not the reverse — the earlier chain's value cannot contain the later's"
        );
        assert!(
            !rel.conflicting(&earlier, &later),
            "they are one block's own chains, so the native relation does not call them concurrent: \
             the deploy order decides, which is the obligation above"
        );

        // **Order**: merged alone, the slot holds the **later** chain's value.
        let block = BlockIndex {
            block_hash: host,
            deploy_chains: vec![Arc::new(earlier), Arc::new(later)],
        };
        let scope = MergeScope {
            fork_blocks: BTreeSet::new(),
            final_scope: BTreeSet::new(),
            conflict_scope: BTreeSet::from([host]),
            ancestry: BTreeMap::new(),
        };
        let lookup = move |h: BlockHash| {
            let found = (block.block_hash == h).then(|| block.clone());
            async move {
                found
                    .map(Arc::new)
                    .ok_or_else(|| format!("no index for {h:?}"))
            }
        };
        let outcome = MergeScope::merge(
            &scope,
            base_state,
            &RejectionsMap::new(),
            &base_repo,
            &lookup,
            DeployChainIndex::deploy_chain_cost,
        )
        .await
        .expect("a block with two chains on one slot merges");
        assert!(
            outcome.rejected_deploys.is_empty(),
            "nothing to conflict with: {:?}",
            outcome.rejected_deploys
        );
        let reader = base_repo.get_history_reader(outcome.state).await;
        assert_eq!(
            reader
                .get_native(PREFIX_POS, shared)
                .await
                .expect("a readable native slot"),
            Some(vec![2]),
            "the slot holds the **later** chain's value: the deploy order is applied, which is the \
             obligation the `(seen_count, host)` key could not express"
        );
    }

    /// **A chain's order must agree with its equality**, because `BTreeMap`, `BTreeSet` and `sort` all
    /// read the order as the identity.
    ///
    /// The port kept the Scala's split — order over `(hostBlock, postStateHash)`, equality over
    /// `deploysWithCost` — which is legal in Scala (a `TreeMap` there reads only the `Ordering`) and is
    /// not legal in Rust. Two chains of one block, same host and same post-state but different deploys,
    /// therefore compared `Ordering::Equal` while `==` said they differed: a `BTreeSet` of them held
    /// **one**, and the dependency map the merge builds could hold a key whose own value looked the key
    /// up again.
    ///
    /// Falsifier, both forms. **Pre-fix (witnessed)**: the two assertions below fail on the old impls —
    /// `cmp` answered `Equal` for the pair and the set held one element — and the merge test above does
    /// not fail at all for the same input, it **hangs**: the dependency map had one key whose value was
    /// the other chain, so `traverse_tree`, which had no visited set, walked a one-element cycle until
    /// CI's 45-minute job limit killed the job (`#281`). Post-fix: the order is total, and the set holds
    /// both chains.
    #[test]
    fn a_chains_order_agrees_with_its_equality() {
        let chain = |ordinal: u32, id: u8, value: u8| DeployChainIndex {
            host_block: Blake2b256Hash::from_bytes(*BlockHash::new([0xa0; 32]).as_bytes()),
            deploys_with_cost: BTreeSet::from([DeployIdWithCost {
                id: vec![id],
                cost: 0,
            }]),
            pre_state_hash: key(31),
            post_state_hash: key(32),
            event_log_index: EventLogIndex::empty(),
            state_changes: StateChange::empty(),
            cost_moves: BTreeMap::new(),
            executor: String::new(),
            native_effects: vec![NativeStoreAction::Put {
                prefix: PREFIX_POS,
                key: key(21),
                value: vec![value],
            }],
            first_deploy_ordinal: ordinal,
            native_ordinals: BTreeMap::new(),
        };
        let earlier = chain(0, 1, 1);
        let later = chain(1, 2, 2);

        assert_ne!(earlier, later, "different deploys are different chains");
        assert_ne!(
            earlier.cmp(&later),
            Ordering::Equal,
            "so the order must not call them equal — this is the disagreement that hung the merge"
        );
        assert_eq!(earlier, chain(0, 1, 1), "the same chain is equal to itself");
        assert_eq!(
            earlier.cmp(&chain(0, 1, 1)),
            Ordering::Equal,
            "and it orders equal to itself, the other direction of the same requirement"
        );

        let set: BTreeSet<DeployChainIndex> = [earlier.clone(), later].into_iter().collect();
        assert_eq!(
            set.len(),
            2,
            "a set of two distinct chains holds two elements; holding one is a lost chain"
        );
    }

    /// **The merge-level acceptance condition** (aixaria0's review on #281): two deploys in one block
    /// write the same native slot, the **later** writer is rejected by an actual merge conflict, and the
    /// **earlier** accepted value is what the merged state holds.
    ///
    /// `a_blocks_own_chains_are_ordered_and_dependent` pins the *relation* — a block's own chains are
    /// ordered by deploy order and dependent, later on earlier. What that cannot show is the consequence
    /// the relation exists for. Here a sibling block writes the second slot the later chain wrote, so
    /// resolution must reject exactly one of {later, sibling}; the later chain carries the smaller cost,
    /// so it is the one rejected — and the earlier chain's value must still be **in the merged state**,
    /// rather than going down with its block-mate.
    ///
    /// **What this adds over the rejection-set tests, including the one beside it.**
    /// `a_rejected_boundary_chain_does_not_take_its_blocks_other_chains` asserts *which* chains land in
    /// the rejection set and says nothing about the merged state. This asserts the **value**: the earlier
    /// chain's write is what the merged state holds for the contended slot. That is the condition a reader
    /// of the incident actually depends on — the lost write was a *value* missing from the tip, not an id
    /// in a set — and it is the form the pre-#280 rule fails, because `reject_whole_blocks` closed a
    /// rejection over the whole block: the earlier chain would have been rejected as the later one's
    /// block-mate and the slot would hold nothing at all. The inversion of
    /// `a_rejected_native_block_loses_every_chain` into the test beside it is the witness that the old
    /// rule did exactly that.
    #[tokio::test]
    async fn a_rejected_later_chain_leaves_the_earlier_ones_value_in_the_merged_state() {
        let base_repo = empty_repo().await;
        let base_state = base_repo.root();
        let contended = key(21);
        let only_later = key(22);

        let host = BlockHash::new([0xa0; 32]);
        let sibling_host = BlockHash::new([0xb0; 32]);

        let chain =
            |host: BlockHash, ordinal: u32, id: u8, cost: i64, writes: &[(Blake2b256Hash, u8)]| {
                DeployChainIndex {
                    host_block: Blake2b256Hash::from_bytes(*host.as_bytes()),
                    deploys_with_cost: BTreeSet::from([DeployIdWithCost { id: vec![id], cost }]),
                    pre_state_hash: base_state,
                    post_state_hash: base_state,
                    event_log_index: EventLogIndex::empty(),
                    state_changes: StateChange::empty(),
                    cost_moves: BTreeMap::new(),
                    executor: String::new(),
                    native_effects: writes
                        .iter()
                        .map(|(key, value)| NativeStoreAction::Put {
                            prefix: PREFIX_POS,
                            key: *key,
                            value: vec![*value],
                        })
                        .collect(),
                    first_deploy_ordinal: ordinal,
                    native_ordinals: BTreeMap::new(),
                }
            };

        // The block's own two chains: both write `contended`, and the later one also writes `only_later`.
        let earlier = chain(host, 0, 0xa1, 1000, &[(contended, 1)]);
        let later = chain(host, 1, 0xa2, 1, &[(contended, 2), (only_later, 2)]);
        // The sibling wrote only `only_later`, so it conflicts with the later chain and with nothing
        // else; it carries the larger cost, so resolution rejects the later chain rather than it.
        let sibling = chain(sibling_host, 0, 0xb1, 1000, &[(only_later, 9)]);

        let block = BlockIndex {
            block_hash: host,
            deploy_chains: vec![Arc::new(earlier), Arc::new(later)],
        };
        let other = BlockIndex {
            block_hash: sibling_host,
            deploy_chains: vec![Arc::new(sibling)],
        };
        let lookup = move |h: BlockHash| {
            let found = if block.block_hash == h {
                Some(block.clone())
            } else if other.block_hash == h {
                Some(other.clone())
            } else {
                None
            };
            async move {
                found
                    .map(Arc::new)
                    .ok_or_else(|| format!("no index for {h:?}"))
            }
        };
        let scope = MergeScope {
            fork_blocks: BTreeSet::new(),
            final_scope: BTreeSet::new(),
            conflict_scope: BTreeSet::from([host, sibling_host]),
            ancestry: BTreeMap::new(),
        };
        let outcome = MergeScope::merge(
            &scope,
            base_state,
            &RejectionsMap::new(),
            &base_repo,
            &lookup,
            DeployChainIndex::deploy_chain_cost,
        )
        .await
        .expect("a block whose own chains share a slot, beside a conflicting sibling, merges");

        assert_eq!(
            outcome.rejected_deploys,
            BTreeSet::from([vec![0xa2u8]]),
            "the later chain is rejected, and only it"
        );
        let reader = base_repo.get_history_reader(outcome.state).await;
        assert_eq!(
            reader
                .get_native(PREFIX_POS, contended)
                .await
                .expect("a readable native slot"),
            Some(vec![1]),
            "so the merged state holds the **earlier** chain's value: the later chain's rejection \
             cannot take a write it never made"
        );
        assert_eq!(
            reader
                .get_native(PREFIX_POS, only_later)
                .await
                .expect("a readable native slot"),
            Some(vec![9]),
            "and the sibling that won the contended slot keeps its write"
        );
    }

    #[tokio::test]
    async fn a_merge_carries_the_native_writes_of_the_branches_it_merges() {
        // A base state that already holds a native leaf, so the test also shows the merge keeps the
        // base's own native state.
        let base_key = key(1);
        let base_repo = empty_repo()
            .await
            .do_checkpoint_with_native(
                &[],
                &[NativeStoreAction::Put {
                    prefix: PREFIX_POS,
                    key: base_key,
                    value: vec![9],
                }],
            )
            .await
            .expect("the base checkpoint");
        let base_state = base_repo.root();

        // One branch block whose only effect is a native write: a PoS call produces no tuple-space
        // chain, which is exactly the shape that was dropped.
        let branch_key = key(2);
        let child = BlockHash::new([3u8; 32]);
        let branch_index = BlockIndex {
            block_hash: child,
            deploy_chains: vec![Arc::new(DeployChainIndex {
                first_deploy_ordinal: 0,
                native_ordinals: BTreeMap::new(),
                host_block: key(3),
                deploys_with_cost: BTreeSet::from([DeployIdWithCost {
                    id: vec![42],
                    cost: 0,
                }]),
                pre_state_hash: base_state,
                post_state_hash: base_state,
                event_log_index: EventLogIndex::empty(),
                state_changes: StateChange::empty(),
                cost_moves: BTreeMap::new(),
                executor: String::new(),
                // **The write rides on the chain, not on the block** (#280) — which is what the
                // merge now reads, and the only shape in which a write can be attributed at all.
                native_effects: vec![NativeStoreAction::Put {
                    prefix: PREFIX_POS,
                    key: branch_key,
                    value: vec![7],
                }],
            })],
        };
        let block_index = move |_h: BlockHash| {
            let index = branch_index.clone();
            async move { Ok::<Arc<BlockIndex>, String>(Arc::new(index)) }
        };

        // The branch is the conflict scope; nothing has finalised.
        let scope = MergeScope {
            fork_blocks: BTreeSet::new(),
            final_scope: BTreeSet::new(),
            conflict_scope: BTreeSet::from([child]),
            ancestry: BTreeMap::new(),
        };
        let outcome = MergeScope::merge(
            &scope,
            base_state,
            &RejectionsMap::new(),
            &base_repo,
            &block_index,
            |_| 0,
        )
        .await
        .expect("the merge");
        let (merged, _rejected) = (outcome.state, outcome.rejected_deploys);

        let reader = base_repo.get_history_reader(merged).await;
        assert!(
            reader
                .get_native(PREFIX_POS, branch_key)
                .await
                .expect("a readable native leaf")
                .is_some(),
            "the branch's native write must survive the merge (#74)"
        );
        assert!(
            reader
                .get_native(PREFIX_POS, base_key)
                .await
                .expect("a readable native leaf")
                .is_some(),
            "and the base's native state must still be there"
        );
    }

    /// **The reproduction for #83, at the granularity the defect lives at.**
    ///
    /// `merge` derives one action per slot from the accepted chains' own effects (`NativeRelations::
    /// fold`). Each *chain's* own list is duplicate-free by construction —
    /// `InMemNativeStore::drain_native` maps a `BTreeMap<(prefix, key), _>`, one action per slot, and
    /// clears the overlay — but **two blocks at the same height can write the same slot**, and
    /// at an epoch boundary that is not a rare race: *every* proposer runs `close_block`, which
    /// writes the same five `PREFIX_POS` leaves (`bonds`, `active`, `withdrawers`,
    /// `pending_withdrawers`, `committed_rewards`) from the same pre-state. Two of those blocks both
    /// accepted into one merge produce the same key twice, and `RadixHistory::process` refuses the
    /// batch with the panic the issue reports — on every node, at the same height, because the
    /// inputs are identical.
    ///
    /// This is the deterministic half of the diagnosis: no devnet, no scheduler, two branches and
    /// one slot. What it asserts is the contract a fix owes, which is *not* merely "does not panic":
    /// the two concurrent writers **conflict**, so exactly one host is rejected and the slot holds
    /// the other's value whole. (The first fix kept the last host's write in hash order and rejected
    /// nothing; `boundary_merge_tests` shows why a kept-both merge loses a transition.)
    ///
    /// The fixture is chosen so that assertion can discriminate. The *values* are swapped between
    /// the two rounds, so the choice of which host survives must not depend on them: a rule that
    /// took the numerically larger value, or the last-arriving write, would pick differently.
    #[tokio::test]
    async fn two_branch_blocks_writing_one_native_slot_do_not_panic_the_merge() {
        let base_repo = empty_repo().await;
        let base_state = base_repo.root();
        let shared = key(9);

        let branch = |host: u8, value: u8| BlockIndex {
            block_hash: BlockHash::new([host; 32]),
            deploy_chains: vec![Arc::new(DeployChainIndex {
                first_deploy_ordinal: 0,
                native_ordinals: BTreeMap::new(),
                host_block: key(host),
                deploys_with_cost: BTreeSet::from([DeployIdWithCost {
                    id: vec![host],
                    cost: 0,
                }]),
                pre_state_hash: base_state,
                post_state_hash: base_state,
                event_log_index: EventLogIndex::empty(),
                state_changes: StateChange::empty(),
                cost_moves: BTreeMap::new(),
                executor: String::new(),
                // **The write rides on the chain** (#280) — see `branch_index` above.
                native_effects: vec![NativeStoreAction::Put {
                    prefix: PREFIX_POS,
                    key: shared,
                    value: vec![value],
                }],
            })],
        };
        let hosts = [BlockHash::new([1u8; 32]), BlockHash::new([2u8; 32])];
        let mut rejected_hosts = Vec::new();

        for (first_value, second_value) in [(99u8, 22u8), (22u8, 99u8)] {
            let indexes: BTreeMap<BlockHash, BlockIndex> = [
                (hosts[0], branch(1, first_value)),
                (hosts[1], branch(2, second_value)),
            ]
            .into_iter()
            .collect();
            let block_index = move |h: BlockHash| {
                let index = indexes.get(&h).cloned();
                async move {
                    index
                        .map(Arc::new)
                        .ok_or_else(|| format!("no index for {h:?}"))
                }
            };
            let scope = MergeScope {
                fork_blocks: BTreeSet::new(),
                final_scope: BTreeSet::new(),
                conflict_scope: BTreeSet::from(hosts),
                ancestry: BTreeMap::new(),
            };

            let outcome = MergeScope::merge(
                &scope,
                base_state,
                &RejectionsMap::new(),
                &base_repo,
                &block_index,
                |_| 0,
            )
            .await
            .expect(
                "two accepted blocks writing one native slot must merge rather than panic (#83): \
                 an epoch boundary puts several `close_block`s at one height by construction",
            );
            let (merged, rejected) = (outcome.state, outcome.rejected_deploys);

            assert_eq!(rejected.len(), 1, "the two concurrent writers conflict");
            let rejected_host = rejected.iter().next().expect("one rejected host")[0];
            rejected_hosts.push(rejected_host);
            let surviving_value = if rejected_host == 1 {
                second_value
            } else {
                first_value
            };
            let reader = base_repo.get_history_reader(merged).await;
            assert_eq!(
                reader
                    .get_native(PREFIX_POS, shared)
                    .await
                    .expect("a readable native leaf"),
                Some(vec![surviving_value]),
                "the slot holds the surviving host's write"
            );
        }
        assert_eq!(
            rejected_hosts[0], rejected_hosts[1],
            "which host is rejected must not depend on what the hosts wrote: every node decides it \
             from the same DAG, whatever the values"
        );
    }
}

/// Issue #83: two blocks that each wrote a native key, merged in one scope.
///
/// Every epoch boundary's `close_block` writes the same six PoS keys, so two unfinalised sibling
/// blocks at a boundary height - routine with three validators - used to reach radix history as one
/// batch with every key twice, and every node panicked (`Cannot process duplicate actions on one
/// key`) in the same second. These play the boundary for real on `NativeSystemState`, then merge.
#[cfg(test)]
mod rejection_reason_tests {
    use super::rejection_has_a_reason;
    use std::collections::{BTreeMap, BTreeSet};

    fn set(xs: impl IntoIterator<Item = i32>) -> BTreeSet<i32> {
        xs.into_iter().collect()
    }

    #[test]
    fn i1_includes_finalized_conflicts_and_rejected_dependencies() {
        let conflicts = BTreeMap::from([(1, set([10]))]);
        let dependencies = BTreeMap::from([(20, set([2]))]);
        assert!(rejection_has_a_reason(
            &1,
            &set([]),
            &set([1]),
            &conflicts,
            &dependencies,
            &set([10]),
            &set([20]),
        ));
        assert!(rejection_has_a_reason(
            &2,
            &set([]),
            &set([2]),
            &conflicts,
            &dependencies,
            &set([10]),
            &set([20]),
        ));
        assert!(!rejection_has_a_reason(
            &3,
            &set([]),
            &set([3]),
            &conflicts,
            &dependencies,
            &set([10]),
            &set([20]),
        ));
    }

    #[test]
    fn i1_accepts_a_dependency_cascade_and_rejects_self_justification() {
        let kept = set([10]);
        let rejected = set([1, 2, 3]);

        // 1 conflicts with a kept chain: a direct reason.
        let conflicts = BTreeMap::from([(1, set([10])), (3, set([2]))]);
        // 2 depends on rejected 1; 3 depends on rejected 2.  These are the exact directed edges
        // `with_dependencies` follows when it cascades a rejection.
        let dependencies = BTreeMap::from([(1, set([2])), (2, set([3]))]);

        assert!(rejection_has_a_reason(
            &1,
            &kept,
            &rejected,
            &conflicts,
            &dependencies,
            &set([]),
            &set([])
        ));
        assert!(rejection_has_a_reason(
            &2,
            &kept,
            &rejected,
            &conflicts,
            &dependencies,
            &set([]),
            &set([])
        ));
        assert!(rejection_has_a_reason(
            &3,
            &kept,
            &rejected,
            &conflicts,
            &dependencies,
            &set([]),
            &set([])
        ));

        // A conflict only with another rejected chain is not a reason by itself.
        let no_dependencies = BTreeMap::new();
        assert!(!rejection_has_a_reason(
            &3,
            &BTreeSet::new(),
            &set([2, 3]),
            &conflicts,
            &no_dependencies,
            &set([]),
            &set([]),
        ));
    }
}

#[cfg(test)]
mod boundary_merge_tests {
    use super::*;
    use std::sync::Arc;

    use rchain_crypto::public_key::PublicKey;
    use rchain_rholang::native_state::{
        pos_slash_votes_key, NativeSystemState, PosGenesis, PosParams,
    };
    use rchain_rholang::pos_liveness::BallotKey;
    use rchain_rholang::util::rev_address::RevAddress;
    use rchain_rspace::factory::create_history_repository;
    use rchain_rspace::native_store::{
        BlockNativeEffects, InMemNativeStore, NativeWriter, PREFIX_POS,
    };
    use rchain_shared::store_manager::InMemoryStoreManager;

    const EPOCH: i64 = 10;

    fn validator(byte: u8) -> Validator {
        Validator::from_slice(&[byte; 65])
    }

    fn nn(x: i64) -> NonNegI64 {
        NonNegI64::try_from(x).unwrap()
    }

    fn payer(byte: u8) -> (PublicKey, String) {
        let pk = PublicKey::new(vec![byte; 65]);
        let address = RevAddress::from_public_key(&pk).unwrap().to_base58();
        (pk, address)
    }

    /// The issue's genesis - bonds 100/100/50, `--epoch-length 10` - with two funded deployers.
    async fn genesis() -> (RhoHistoryRepository, Blake2b256Hash) {
        genesis_with_fees(0, None).await
    }

    /// [`genesis`], with a producer share and a developer fee reserve (#655).
    async fn genesis_with_fees(
        executor_share: i64,
        developer_reserve: Option<rchain_rholang::native_state::DeveloperReserve>,
    ) -> (RhoHistoryRepository, Blake2b256Hash) {
        let manager = InMemoryStoreManager::default();
        let repo = create_history_repository::<
            SortedProc,
            BindPattern,
            ListParWithRandom,
            TaggedContinuation,
        >(&manager, "rspace")
        .await
        .unwrap();
        let store = Arc::new(InMemNativeStore::empty());
        let native = NativeSystemState::new(store.clone());
        native
            .install_genesis(&PosGenesis {
                bonds: [
                    (validator(1), nn(100)),
                    (validator(2), nn(100)),
                    (validator(3), nn(50)),
                ]
                .into_iter()
                .collect(),
                trusted: BTreeSet::new(),
                params: PosParams {
                    epoch_length: EPOCH,
                    quarantine_length: EPOCH,
                    minimum_bond: nn(1),
                    maximum_bond: nn(100),
                    number_of_active_validators: 10,
                    executor_share: nn(executor_share),
                    absence_slack: nn(0),
                    participation_grace: nn(0),
                    min_phlo_price: NonNegI64::zero(),
                    max_number_of_parents: 0,
                    dev_tax_vesting_blocks: NonNegI64::zero(),
                    liveness_absence_threshold: 0,
                    liveness_jail_after_boundaries: 0,
                    liveness_jail_epochs: 0,
                    liveness_vote_window: 0,
                    liveness_slash_severity: 0,
                },
                dev_vesting: None,
                developer_share: developer_reserve.as_ref().map(|r| r.share),
            })
            .unwrap();
        // The genesis binds the reserve to its custody vault after its deploys; here the address is
        // given directly, because this test is about the merge, not about custody.
        if let Some(reserve) = &developer_reserve {
            let params = native.params().await.unwrap();
            native.bind_developer_reserve(&params, reserve).unwrap();
        }
        for byte in [8, 9] {
            native.set_vault_balance(&payer(byte).1, nn(1000));
        }
        let repo = repo
            .do_checkpoint_with_native(&[], &store.drain_changes())
            .await
            .unwrap();
        let root = repo.root();
        (repo, root)
    }

    /// What a block does besides closing itself.
    enum Body {
        Nothing,
        /// Validator 3 asks to withdraw: the stake change.
        Withdraw,
        /// A user deploy by `payer(byte)` whose phlo, 500, goes into the staking vault.
        Deploy(u8),
        /// A `voteSlash` deploy by `voter` against validator 4, which the liveness fixture has
        /// already jailed. It writes `pos:slash-votes` from the block's own pre-state.
        Vote(u8),
    }

    /// What playing a block left behind, split the way the block path splits it (AUDIT C207): the
    /// writes the block's **own** terms and its boundary made, and the cost-accounting moves the
    /// merge re-derives from the accepted deploys rather than the sidecar carrying them.
    #[derive(Clone)]
    struct Played {
        own: Vec<NativeStoreAction>,
        moves: BTreeMap<Vec<u8>, CostMoves>,
        /// The block's **complete** native effect — `own` plus the cost-accounting writes — which is
        /// what the block's own post-state holds. Only `own` travels in the sidecar; a test that
        /// needs to stand up a descendant's pre-state needs both.
        full: Vec<NativeStoreAction>,
        /// The block's own writes keyed by the deploy ordinal that made them — the sidecar's shape,
        /// and what lets a fixture put a user deploy's ballot on the deploy's chain and the
        /// boundary's writes on the CloseBlock chain.
        by_deploy: BTreeMap<u32, Vec<NativeStoreAction>>,
    }

    /// Play block `number` on `pre_state`: its body, then `close_block`. Returns the block's own
    /// native writes and its cost-accounting moves, split as `RSpace::create_checkpoint` splits them
    /// (`begin_cost_accounting` around the system deploys is the whole of the difference).
    async fn play(
        repo: &RhoHistoryRepository,
        pre_state: Blake2b256Hash,
        number: i64,
        fringe: u8,
        body: Body,
    ) -> Played {
        play_with(repo, pre_state, number, fringe, body, &[]).await
    }

    /// [`play`], with the participation map the liveness prelude reads. The original helper passes an
    /// empty map, which the prelude treats as "not this boundary" (`native_state.rs:2540-2543`); the
    /// C344 fixtures need a real one to advance and tally.
    async fn play_with(
        repo: &RhoHistoryRepository,
        pre_state: Blake2b256Hash,
        number: i64,
        fringe: u8,
        body: Body,
        participation: &[(u8, i64)],
    ) -> Played {
        let store = Arc::new(InMemNativeStore::new(
            repo.get_native_reader(pre_state).await,
        ));
        let native = NativeSystemState::new(store.clone());
        let mut moves: BTreeMap<Vec<u8>, CostMoves> = BTreeMap::new();
        // **The block's deploy list, in the order the ordinal names** (#280): the user deploy (when
        // there is one) first, then the block-level system deploy — `close_block` — whose window is
        // opened below. Without these windows a write belongs to no deploy and `from_drain` refuses
        // it, which is the type doing its job rather than a fixture inconvenience.
        let user_ordinal = match body {
            Body::Nothing | Body::Withdraw => None,
            Body::Deploy(_) | Body::Vote(_) => Some(0u32),
        };
        let sys_ordinal = if user_ordinal.is_some() { 1u32 } else { 0u32 };
        match body {
            Body::Nothing => {}
            Body::Withdraw => native
                .withdraw(&validator(3), number)
                .await
                .unwrap()
                .unwrap(),
            Body::Deploy(byte) => {
                // The window `play_deploy_with_cost_accounting_once` opens around `pre_charge`,
                // `refund` and `pay_executor`. Here only the charge runs, so the deploy is charged
                // its whole 500 and refunded nothing — which is what the moves below say. The cost
                // window nests inside the deploy's own, exactly as the runtime opens them.
                store.begin_writer(NativeWriter::Deploy(user_ordinal.unwrap()));
                store.begin_writer(NativeWriter::CostAccounting);
                native
                    .pre_charge(&payer(byte).0, nn(500))
                    .await
                    .unwrap()
                    .unwrap();
                store.end_writer();
                store.end_writer();
                moves.insert(
                    vec![number as u8],
                    CostMoves {
                        deployer: payer(byte).1,
                        charge: 500,
                        refund: 0,
                        burned: 500,
                        ordinal: 0,
                    },
                );
            }
            Body::Vote(voter) => {
                // The deploy's own window, exactly as the vote system process writes it. The deploy
                // is played from the block's pre-state, so its value contains every ballot that
                // state has and its own — which is what a stale-voter block would not.
                store.begin_writer(NativeWriter::Deploy(user_ordinal.unwrap()));
                native
                    .cast_vote(&validator(voter), &validator(4), true)
                    .await
                    .unwrap()
                    .expect("the jailed target has an open window");
                store.end_writer();
            }
        }
        store.begin_writer(NativeWriter::Deploy(sys_ordinal));
        native
            .close_block(
                number,
                Blake2b256Hash::create(&[fringe]),
                &present(participation),
            )
            .await
            .unwrap()
            .unwrap();
        store.end_writer();
        let drain = store.drain_native();
        // `by_deploy` is provenance and can legitimately contain several historical writes to the
        // same slot.  The block's actual post-state is the drain's final checkpoint view: exactly one
        // action per slot.  Reconstructing it as `own + cost` would re-introduce duplicate actions.
        let full = drain.all();
        let own: Vec<NativeStoreAction> = drain
            .by_deploy
            .values()
            .flat_map(|actions| actions.iter().cloned())
            .collect();
        let by_deploy = drain.by_deploy.clone();
        Played {
            own,
            moves,
            full,
            by_deploy,
        }
    }

    /// The participation map `close_block` reads, in the shape `native_state`'s liveness tests use:
    /// a validator absent from the list said nothing at that boundary.
    fn present(heights: &[(u8, i64)]) -> BTreeMap<Validator, BlockHeight> {
        heights
            .iter()
            .map(|(b, h)| {
                (
                    validator(*b),
                    BlockHeight::try_from(*h).expect("a test height"),
                )
            })
            .collect()
    }

    /// The state a played block leaves: its own pre-state plus the block's complete native effect.
    async fn checkpoint(
        repo: &RhoHistoryRepository,
        pre_state: Blake2b256Hash,
        played: &Played,
    ) -> Blake2b256Hash {
        repo.reset(pre_state)
            .await
            .unwrap()
            .do_checkpoint_with_native(&[], &played.full)
            .await
            .unwrap()
            .root()
    }

    /// A genesis armed for C344: four validators at 10 each, jail after two advancing boundaries,
    /// a five-boundary jail term and a five-boundary vote window. Epoch 10 and quarantine 50 make
    /// `PosParams::validate` accept the window (5 x 10 <= 50).
    async fn liveness_genesis() -> (RhoHistoryRepository, Blake2b256Hash) {
        let manager = InMemoryStoreManager::default();
        let repo = create_history_repository::<
            SortedProc,
            BindPattern,
            ListParWithRandom,
            TaggedContinuation,
        >(&manager, "rspace")
        .await
        .unwrap();
        let store = Arc::new(InMemNativeStore::empty());
        let native = NativeSystemState::new(store.clone());
        native
            .install_genesis(&PosGenesis {
                bonds: (1..=4).map(|b| (validator(b), nn(10))).collect(),
                trusted: (1..=4).map(validator).collect(),
                params: PosParams {
                    epoch_length: EPOCH,
                    quarantine_length: 50,
                    minimum_bond: nn(1),
                    maximum_bond: nn(1000),
                    number_of_active_validators: 0,
                    executor_share: nn(0),
                    absence_slack: nn(0),
                    participation_grace: nn(0),
                    min_phlo_price: NonNegI64::zero(),
                    max_number_of_parents: 0,
                    dev_tax_vesting_blocks: NonNegI64::zero(),
                    liveness_absence_threshold: 10,
                    liveness_jail_after_boundaries: 2,
                    liveness_jail_epochs: 5,
                    liveness_vote_window: 5,
                    liveness_slash_severity: 2,
                },
                dev_vesting: None,
                developer_share: None,
            })
            .unwrap();
        let repo = repo
            .do_checkpoint_with_native(&[], &store.drain_changes())
            .await
            .unwrap();
        let root = repo.root();
        (repo, root)
    }

    /// A block whose chains carry exactly what their own deploys wrote: ordinal 0's writes on the
    /// user-deploy chain (`user_id` when the block carried one) and every other ordinal's on the
    /// CloseBlock chain. This is the shape `BlockIndex::apply` builds from a sidecar, which the
    /// module-level `index` fixture flattens onto one chain — and, like `apply`, it filters the
    /// chain's slot set to the writes that changed a value (law 17e).
    async fn index_from_by_deploy(
        repo: &RhoHistoryRepository,
        n: u8,
        pre_state: Blake2b256Hash,
        played: &Played,
        user_id: Option<u8>,
    ) -> BlockIndex {
        let effects = effective_native_effects(
            repo,
            pre_state,
            BlockNativeEffects::from_map(played.by_deploy.clone()),
            &BTreeSet::new(),
        )
        .await
        .expect("the block pre-state is readable");
        let host = Blake2b256Hash::from_bytes([n; 32]);
        let mut chains = Vec::new();
        for (ordinal, actions) in effects.into_map() {
            let is_user = user_id.is_some() && ordinal == 0;
            let (id, cost) = if is_user {
                (vec![user_id.expect("checked")], 500)
            } else {
                // A system deploy's id is `blockHash ++ prefix` (`sys_deploy_id`) and costs 0.
                let mut id = block_hash(n).as_bytes().to_vec();
                id.push(2);
                (id, 0)
            };
            chains.push(Arc::new(DeployChainIndex {
                first_deploy_ordinal: ordinal,
                native_ordinals: BTreeMap::new(),
                native_effects: actions.clone(),
                host_block: host,
                deploys_with_cost: BTreeSet::from([DeployIdWithCost { id, cost }]),
                pre_state_hash: pre_state,
                post_state_hash: Blake2b256Hash::create(&[n, ordinal as u8]),
                event_log_index: EventLogIndex::empty(),
                state_changes: StateChange::empty(),
                cost_moves: BTreeMap::new(),
                executor: String::new(),
            }));
        }
        BlockIndex {
            block_hash: block_hash(n),
            deploy_chains: chains,
        }
    }

    /// [`merge_with_report`], with a final scope — the shape the production fringe merge has and the
    /// sibling-boundary fixtures do not.
    async fn merge_scoped(
        repo: &RhoHistoryRepository,
        base: Blake2b256Hash,
        blocks: Vec<BlockIndex>,
        final_scope: BTreeSet<BlockHash>,
        conflict_scope: BTreeSet<BlockHash>,
        ancestry: BTreeMap<BlockHash, BTreeSet<BlockHash>>,
    ) -> Result<MergeOutcome, String> {
        let lookup = move |h: BlockHash| {
            let found = blocks.iter().find(|b| b.block_hash == h).cloned();
            async move {
                found
                    .map(Arc::new)
                    .ok_or_else(|| format!("no index for {h:?}"))
            }
        };
        MergeScope::merge(
            &MergeScope {
                fork_blocks: BTreeSet::new(),
                final_scope,
                conflict_scope,
                ancestry,
            },
            base,
            &RejectionsMap::new(),
            repo,
            &lookup,
            DeployChainIndex::deploy_chain_cost,
        )
        .await
    }

    fn block_hash(n: u8) -> BlockHash {
        BlockHash::new([n; 32])
    }

    /// A block index with one (close-block) chain, as every block has.
    ///
    /// **The block's own writes ride on that chain** (#280) — that is the whole representation
    /// change: a block has no native set of its own any more, and a chain carries what its own deploys
    /// wrote.
    fn index(n: u8, pre_state: Blake2b256Hash, played: Played) -> BlockIndex {
        BlockIndex {
            block_hash: block_hash(n),
            deploy_chains: vec![Arc::new(DeployChainIndex {
                first_deploy_ordinal: 0,
                native_ordinals: BTreeMap::new(),
                native_effects: played.own.clone(),
                host_block: Blake2b256Hash::from_bytes([n; 32]),
                deploys_with_cost: BTreeSet::from([DeployIdWithCost {
                    id: vec![n],
                    cost: 0,
                }]),
                pre_state_hash: pre_state,
                post_state_hash: pre_state,
                event_log_index: EventLogIndex::empty(),
                state_changes: StateChange::empty(),
                cost_moves: played.moves,
                executor: payer(1).1,
            })],
        }
    }

    /// Regression for the finer-grained #280 failure found in review: two deploys in one block write
    /// the same native slot; a concurrent chain conflicts with the **later** deploy for an independent
    /// reason; resolution rejects that later chain; the earlier accepted native value must remain.
    ///
    /// This deliberately drives the real resolver and `NativeRelations::fold`.  A store-only test can
    /// prove provenance was recorded, but not that the merge consumes that provenance correctly.
    #[test]
    fn rejecting_a_later_same_block_writer_keeps_the_earlier_value() {
        let base = Blake2b256Hash::from_bytes([0x11; 32]);
        let slot = Blake2b256Hash::from_bytes([0x44; 32]);
        let host = Blake2b256Hash::from_bytes([0xa0; 32]);
        let other_host = Blake2b256Hash::from_bytes([0xc0; 32]);

        let chain = |host_block: Blake2b256Hash, ordinal: u32, id: u8, value: Option<u8>| {
            Arc::new(DeployChainIndex {
                first_deploy_ordinal: ordinal,
                native_ordinals: BTreeMap::new(),
                native_effects: value
                    .map(|v| {
                        vec![NativeStoreAction::Put {
                            prefix: PREFIX_POS,
                            key: slot,
                            value: vec![v],
                        }]
                    })
                    .unwrap_or_default(),
                host_block,
                deploys_with_cost: BTreeSet::from([DeployIdWithCost {
                    id: vec![id],
                    cost: 0,
                }]),
                pre_state_hash: base,
                post_state_hash: base,
                event_log_index: EventLogIndex::empty(),
                state_changes: StateChange::empty(),
                cost_moves: BTreeMap::new(),
                executor: String::new(),
            })
        };

        let earlier = chain(host, 0, 1, Some(1));
        let later = chain(host, 1, 2, Some(2));
        let concurrent = chain(other_host, 0, 3, None);
        let native = NativeRelations {
            ancestry: &BTreeMap::new(),
        };

        assert!(
            native.depends(&later, &earlier),
            "later same-block writer must depend on earlier"
        );
        assert!(!native.depends(&earlier, &later), "dependency is directed");

        // The conflict resolver has rejected `later` (its cascade semantics are pinned separately by
        // `rejection_reason_tests`).  At the merge boundary the accepted set must therefore be able
        // to reconstruct the state from the earlier deploy rather than silently losing the slot.
        let accepted = BTreeSet::from([earlier.clone(), concurrent]);
        let folded = native.fold(&accepted).expect("accepted native writes fold");
        let (_, action) = folded
            .get(&(PREFIX_POS, slot))
            .expect("the earlier native slot remains in the batch");
        assert_eq!(
            action,
            &NativeStoreAction::Put {
                prefix: PREFIX_POS,
                key: slot,
                value: vec![1],
            },
            "rejecting the later writer must reveal the earlier accepted value, not erase the slot"
        );
    }

    /// The same merge, with the outcome rather than the tuple — for the tests that assert on what the
    /// merge *did* (#280).
    async fn merge_with_report(
        repo: &RhoHistoryRepository,
        base: Blake2b256Hash,
        blocks: Vec<BlockIndex>,
    ) -> Result<MergeOutcome, String> {
        let scope = MergeScope {
            fork_blocks: BTreeSet::new(),
            final_scope: BTreeSet::new(),
            conflict_scope: blocks.iter().map(|b| b.block_hash).collect(),
            ancestry: BTreeMap::new(),
        };
        let lookup = move |h: BlockHash| {
            let found = blocks.iter().find(|b| b.block_hash == h).cloned();
            async move {
                found
                    .map(Arc::new)
                    .ok_or_else(|| format!("no index for {h:?}"))
            }
        };
        MergeScope::merge(
            &scope,
            base,
            &RejectionsMap::new(),
            repo,
            &lookup,
            DeployChainIndex::deploy_chain_cost,
        )
        .await
    }

    /// A second chain for `block`, as a block that carried a deploy has: **the deploy's own chain**,
    /// which wrote **nothing native** (#280).
    ///
    /// That emptiness is the point of the fixture and it is why this is a function rather than a
    /// clone at each call site: a clone would inherit the first chain's native effects, and a chain
    /// that "carries" its host's boundary writes is exactly the shape the old rule assumed and this
    /// one removes. The ordinal is 1 — the deploy runs before the block's `close_block`.
    fn user_chain(block: &BlockIndex, id: u8) -> Arc<DeployChainIndex> {
        let mut second = (*block.deploy_chains[0]).clone();
        second.deploys_with_cost = BTreeSet::from([DeployIdWithCost {
            id: vec![id],
            cost: 0,
        }]);
        second.native_effects = Vec::new();
        second.first_deploy_ordinal = 1;
        Arc::new(second)
    }

    /// A boundary round's **deploying** block, as the incident's was: its `close_block` chain and,
    /// beside it, the chain of the deploy it carried — the charge on the deploy's chain (which is
    /// where the runtime puts `cost_moves`, keyed by deploy id) and the boundary's writes on the
    /// boundary's, since those are what each deploy actually wrote (#280).
    fn index_with_deploy(n: u8, pre_state: Blake2b256Hash, played: Played, id: u8) -> BlockIndex {
        let block = index(n, pre_state, played.clone());
        let mut boundary = (*block.deploy_chains[0]).clone();
        boundary.cost_moves = BTreeMap::new();
        let mut deploy = (*block.deploy_chains[0]).clone();
        deploy.deploys_with_cost = BTreeSet::from([DeployIdWithCost {
            id: vec![id],
            cost: 500,
        }]);
        deploy.native_effects = Vec::new();
        deploy.first_deploy_ordinal = 1;
        deploy.cost_moves = played.moves;
        BlockIndex {
            block_hash: block.block_hash,
            deploy_chains: vec![Arc::new(boundary), Arc::new(deploy)],
        }
    }

    async fn merge(
        repo: &RhoHistoryRepository,
        base: Blake2b256Hash,
        blocks: Vec<BlockIndex>,
        ancestry: BTreeMap<BlockHash, BTreeSet<BlockHash>>,
    ) -> Result<(Blake2b256Hash, BTreeSet<Vec<u8>>), String> {
        let scope = MergeScope {
            fork_blocks: BTreeSet::new(),
            final_scope: BTreeSet::new(),
            conflict_scope: blocks.iter().map(|b| b.block_hash).collect(),
            ancestry,
        };
        let lookup = move |h: BlockHash| {
            let found = blocks.iter().find(|b| b.block_hash == h).cloned();
            async move {
                found
                    .map(Arc::new)
                    .ok_or_else(|| format!("no index for {h:?}"))
            }
        };
        MergeScope::merge(&scope, base, &RejectionsMap::new(), repo, &lookup, |_| 0)
            .await
            .map(|o| (o.state, o.rejected_deploys))
    }

    /// Every native value the writes of `actions` leave behind, read back from `state`.
    async fn read_back(
        repo: &RhoHistoryRepository,
        state: Blake2b256Hash,
        actions: &[NativeStoreAction],
    ) -> Vec<Option<Vec<u8>>> {
        let reader = repo.get_native_reader(state).await;
        let mut out = Vec::new();
        for action in actions {
            let (prefix, key) = action.slot();
            out.push(reader.get_native(prefix, key).await.unwrap());
        }
        out
    }

    fn values(actions: &[NativeStoreAction]) -> Vec<Option<Vec<u8>>> {
        actions
            .iter()
            .map(|a| match a {
                NativeStoreAction::Put { value, .. } => Some(value.clone()),
                NativeStoreAction::Delete { .. } => None,
            })
            .collect()
    }

    /// Two sibling boundary blocks on one pre-state: the merge must neither panic nor error, must
    /// reject exactly one of them, and must leave exactly the other's boundary behind - never a mix.
    async fn siblings_resolve_to_one(a_body: Body, a_fringe: u8, b_body: Body, b_fringe: u8) {
        let (repo, base) = genesis().await;
        let a = play(&repo, base, EPOCH, a_fringe, a_body).await;
        let b = play(&repo, base, EPOCH, b_fringe, b_body).await;
        let (merged, rejected) = merge(
            &repo,
            base,
            vec![index(0xa0, base, a.clone()), index(0xb0, base, b.clone())],
            BTreeMap::new(),
        )
        .await
        .expect("sibling boundary blocks merge (#83)");

        assert_eq!(rejected.len(), 1, "exactly one sibling is rejected");
        let kept = if rejected.contains(&vec![0xa0]) {
            &b
        } else {
            &a
        };
        assert_eq!(
            read_back(&repo, merged, &kept.own).await,
            values(&kept.own),
            "the merged state is the surviving sibling's boundary, whole"
        );
    }

    /// The panic of #83 itself: identical boundaries (same pre-state, same fringe, no stake change).
    /// Equal writes are still two transitions, so one sibling is rejected rather than both kept.
    #[tokio::test]
    async fn identical_sibling_boundaries_merge() {
        siblings_resolve_to_one(Body::Nothing, 1, Body::Nothing, 1).await;
    }

    /// **The shape the merge search is really handed (#117).** Every other statement about the search's
    /// cost in this tree is made against a *chosen* shape (`sdk/tests/merging_scaling.rs` picks a fork;
    /// `sdk/src/dag/merging.rs`'s table picks four). This one is produced by the merge path itself, out
    /// of the fixtures the sibling-boundary tests use, and it answers the question the choice of fix
    /// turns on: **is the relation symmetric?** If it is, the exact output-sensitive rewrite is the
    /// classical maximal-independent-set enumeration and is output-polynomial; if it is not, the
    /// rewrite needs the directed argument instead.
    ///
    /// The assertion is on a process-wide maximum, and it is still deterministic: `MAX_ASYMMETRIC` is
    /// monotone, so it holds every merge this test binary ran, and any test whose real merge produced an
    /// asymmetric pair would raise it above zero regardless of the order the tests ran in.
    /// The width distribution's boundaries — the half of C182 that can be tested without racing the
    /// process-wide counters, since every other test in this binary that runs a merge updates them.
    #[test]
    fn the_width_buckets_are_inclusive_at_their_edges() {
        use crate::merging::search_census::{bucket_index, EXPANDED_EDGES, WIDTH_EDGES};
        assert_eq!(bucket_index(&WIDTH_EDGES, 0), 0);
        assert_eq!(bucket_index(&WIDTH_EDGES, 16), 0, "the edge is inclusive");
        assert_eq!(bucket_index(&WIDTH_EDGES, 17), 1);
        assert_eq!(bucket_index(&WIDTH_EDGES, 32), 1);
        assert_eq!(bucket_index(&WIDTH_EDGES, 33), 2);
        assert_eq!(bucket_index(&WIDTH_EDGES, 64), 2);
        assert_eq!(bucket_index(&WIDTH_EDGES, 65), 3);
        assert_eq!(bucket_index(&WIDTH_EDGES, 128), 3);
        assert_eq!(
            bucket_index(&WIDTH_EDGES, 129),
            4,
            "past the last edge is the open-ended bucket"
        );
        assert_eq!(bucket_index(&WIDTH_EDGES, 1_000_000), 4);
        // And the cost's edges, which are logarithmic — a merge that expanded a million states is the
        // order the heap profile reached, and it must not land in the same bucket as one that did a
        // thousand.
        assert_eq!(bucket_index(&EXPANDED_EDGES, 1_000), 0);
        assert_eq!(bucket_index(&EXPANDED_EDGES, 1_001), 1);
        assert_eq!(bucket_index(&EXPANDED_EDGES, 1_000_000), 3);
        assert_eq!(
            bucket_index(&EXPANDED_EDGES, 1_663_395),
            4,
            "the census run's worst merge"
        );
    }

    #[tokio::test]
    async fn the_merge_search_sees_the_shape_the_merge_builds() {
        siblings_resolve_to_one(Body::Nothing, 1, Body::Nothing, 1).await;
        eprintln!("{}", search_census::summary());
        assert_eq!(
            search_census::MAX_ASYMMETRIC.load(std::sync::atomic::Ordering::Relaxed),
            0,
            "the conflict relation the merge hands the search is not symmetric, so the exact \
             rewrite cannot be the symmetric (maximal-independent-set) case without more work"
        );
    }

    /// The proposers saw different finalised fringes, so their epoch seeds differ.
    #[tokio::test]
    async fn sibling_boundaries_with_different_fringes_merge() {
        siblings_resolve_to_one(Body::Nothing, 1, Body::Nothing, 2).await;
    }

    /// The stake changed in one sibling only (a withdrawal staged in the boundary block).
    #[tokio::test]
    async fn sibling_boundaries_with_a_stake_change_merge() {
        siblings_resolve_to_one(Body::Withdraw, 1, Body::Nothing, 1).await;
    }

    /// One sibling carried a deploy, so its reward pot - and the committed rewards - differ.
    #[tokio::test]
    async fn sibling_boundaries_with_different_pots_merge() {
        siblings_resolve_to_one(Body::Deploy(9), 1, Body::Nothing, 1).await;
    }

    /// **The invariant that made `_do_not_destroy_rev` the name of this test, and still does.**
    ///
    /// Two concurrent blocks off a boundary, each charging a different deployer the same 500 of
    /// phlo: both left `pos:vault` at `base + 500`. Keeping **one** value for both — which is what
    /// de-duplicating equal writes does — credits the vault once for two debits and destroys 500
    /// REV. When that was the only recourse the merge had, the test pinned the resolution that
    /// avoided it (reject one block, and with it both debits and both credits).
    ///
    /// **Since AUDIT C207 the merge does better than choosing:** each charge is a *move* the merge
    /// re-applies per accepted deploy, so the two compose. The test's claim is unchanged — REV is
    /// conserved — and it now has a sharper half: the merge keeps **both** blocks and the vault
    /// holds **both** charges, which a "keep one" rule fails on the same assertion REV does.
    #[tokio::test]
    async fn equal_concurrent_vault_writes_do_not_destroy_rev() {
        let (repo, base) = genesis().await;
        let x = play(&repo, base, EPOCH - 3, 1, Body::Deploy(8)).await;
        let y = play(&repo, base, EPOCH - 3, 1, Body::Deploy(9)).await;
        let (merged, rejected) = merge(
            &repo,
            base,
            vec![index(0xa0, base, x), index(0xb0, base, y)],
            BTreeMap::new(),
        )
        .await
        .expect("the merge");
        assert!(
            rejected.is_empty(),
            "the two charges are moves, not competing snapshots, so neither block is rejected"
        );

        let read = |state: Blake2b256Hash| {
            let repo = repo.clone();
            async move {
                let native = NativeSystemState::new(Arc::new(InMemNativeStore::new(
                    repo.get_native_reader(state).await,
                )));
                let mut vaults = Vec::new();
                for byte in [8, 9] {
                    vaults.push(
                        native
                            .vault_balance(&payer(byte).1)
                            .await
                            .unwrap()
                            .map_or(0, i64::from),
                    );
                }
                (i64::from(native.pos_vault_balance().await.unwrap()), vaults)
            }
        };
        let (merged_vault, merged_payers) = read(merged).await;
        let (base_vault, base_payers) = read(base).await;

        assert_eq!(
            merged_vault,
            base_vault + 1000,
            "the staking vault holds **both** charges: paying it once for two debits is the REV this \
             test exists to keep"
        );
        let paid = |base: i64| base - 500;
        assert_eq!(
            merged_payers,
            base_payers.iter().map(|b| paid(*b)).collect::<Vec<_>>(),
            "and each payer is out exactly its own charge — not one payer twice"
        );
        assert_eq!(
            merged_vault + merged_payers.iter().sum::<i64>(),
            base_vault + base_payers.iter().sum::<i64>(),
            "REV is conserved"
        );
    }

    /// A block with a user deploy has at least two chains (the deploy's and the close-block's), and
    /// its native writes make them one unit. The merge must terminate on such a block: the
    /// dependency map is walked by traversals that do not tolerate a cycle.
    #[tokio::test]
    async fn a_native_block_with_two_chains_merges() {
        let (repo, base) = genesis().await;
        let x = play(&repo, base, EPOCH - 3, 1, Body::Deploy(8)).await;
        let block = index_with_deploy(0xa0, base, x, 0xa1);
        let merged = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            merge(&repo, base, vec![block], BTreeMap::new()),
        )
        .await
        .expect("the merge terminates")
        .expect("the merge");
        assert!(merged.1.is_empty(), "nothing conflicts with a lone block");
    }

    /// A rejected native block loses every chain, including a second one: its user deploy's
    /// effects go with the boundary it rode in on.
    #[tokio::test]
    async fn a_rejected_boundary_chain_does_not_take_its_blocks_other_chains() {
        let (repo, base) = genesis().await;
        let a = play(&repo, base, EPOCH, 1, Body::Nothing).await;
        let b = play(&repo, base, EPOCH, 2, Body::Nothing).await;
        let with_second_chain = |mut block: BlockIndex, id: u8| {
            block.deploy_chains.push(user_chain(&block, id));
            block
        };
        let (_, rejected) = merge(
            &repo,
            base,
            vec![
                with_second_chain(index(0xa0, base, a), 0xa1),
                with_second_chain(index(0xb0, base, b), 0xb1),
            ],
            BTreeMap::new(),
        )
        .await
        .expect("sibling boundary blocks with two chains each merge");
        // **This test used to assert the opposite, and the inversion is the fix** (#280). It read
        // "a rejected native block loses every chain, including a second one: its user deploy's
        // effects go with the boundary it rode in on" — the defect written down as intent, which is
        // why nothing caught it: the boundary chains are the ones that contend, and the user chains
        // wrote nothing contested, so they cannot be conflict partners at all now.
        assert_eq!(
            rejected.len(),
            1,
            "exactly one **boundary** chain is rejected: {rejected:?}"
        );
        assert!(
            rejected.contains(&vec![0xa0]) || rejected.contains(&vec![0xb0]),
            "and it is a boundary chain: {rejected:?}"
        );
        assert!(
            !rejected.contains(&vec![0xa1]) && !rejected.contains(&vec![0xb1]),
            "while neither block's user chain is rejected — it wrote no contended slot, so it has no \
             business in the rejection set: {rejected:?}"
        );
    }

    /// The same two charges, but the second block has seen the first: its vault balance already
    /// includes the first charge, so both blocks are kept and the descendant's value is the state.
    #[tokio::test]
    async fn an_ancestor_and_descendant_writing_one_key_both_merge() {
        let (repo, base) = genesis().await;
        let x = play(&repo, base, EPOCH - 3, 1, Body::Deploy(8)).await;
        let after_x = repo
            .reset(base)
            .await
            .unwrap()
            .do_checkpoint_with_native(&[], &x.full)
            .await
            .unwrap()
            .root();
        let y = play(&repo, after_x, EPOCH - 2, 1, Body::Deploy(9)).await;
        let ancestry = BTreeMap::from([(block_hash(0xb0), BTreeSet::from([block_hash(0xa0)]))]);
        let (merged, rejected) = merge(
            &repo,
            base,
            vec![index(0xa0, base, x), index(0xb0, after_x, y)],
            ancestry,
        )
        .await
        .expect("the merge");
        assert!(rejected.is_empty(), "a chain of writers is not a conflict");

        let native = NativeSystemState::new(Arc::new(InMemNativeStore::new(
            repo.get_native_reader(merged).await,
        )));
        let base_native = NativeSystemState::new(Arc::new(InMemNativeStore::new(
            repo.get_native_reader(base).await,
        )));
        assert_eq!(
            i64::from(native.pos_vault_balance().await.unwrap()),
            i64::from(base_native.pos_vault_balance().await.unwrap()) + 1000,
            "both charges reach the staking vault"
        );
    }
    /// **C207's falsifier, inverted by the fix: a cost-accounted block keeps its *own* native writes
    /// through a merge with a concurrent sibling.**
    ///
    /// The defect this replaces was in process the whole time and looked like nothing: `pre_charge`,
    /// `refund` and `pay_executor` run for **every user deploy** and all three write `pos:vault`, so
    /// on a network with concurrent proposers **every** user-deploy block overlapped every sibling on
    /// that one slot. Two concurrent absolute snapshots of one slot cannot be composed, so the merge
    /// rejected one block **whole** — and the deploy's *own* writes (a delegation, a bond, a `trust`)
    /// died with it. The live ablation is in `spec/audit/evidence/c207-merge-loses-native-writes.md`:
    /// two validators with autopropose lose the write, one validator, or two without autopropose,
    /// keep it.
    ///
    /// **A system deploy never had the symptom**, and that asymmetry is why nothing looked wrong: a
    /// boundary writes no `pos:vault`, and two sibling boundaries compute identical values from one
    /// pre-state, so rejecting one leaves the other's equal write in place while the epoch machinery
    /// keeps working.
    ///
    /// The fixture is the network's shape rather than a hand-written overlap: two blocks at one
    /// height, **each carrying a user deploy** (so each charges a payer and the staking vault), and
    /// one of them additionally making a native write of its own — the stand-in for `pos:delegations`.
    /// The unique write is put on the *first* block and then on the *second*, because the merge's
    /// surviving host is decided by the DAG and the hash rather than by the values.
    ///
    /// Both halves are asserted, because either alone is satisfiable by a bad fix: the merge keeps
    /// **both** blocks (so the write survives) *and* the merged vault is the **sum** of the two
    /// charges (so nothing was minted or destroyed by composing them). The control is the same block
    /// merged alone, which shows the write survives on its own too — so a failure is the concurrency,
    /// not the merge's application.
    #[tokio::test]
    async fn a_cost_accounted_block_keeps_its_own_native_writes_through_the_merge() {
        let (repo, base) = genesis().await;
        // Stands in for `pos:delegations`: a leaf written by one block's own terms and no other's.
        let unique = Blake2b256Hash::from_bytes([10; 32]);
        let with_unique_write = |played: &mut Played| {
            played.own.push(NativeStoreAction::Put {
                prefix: PREFIX_POS,
                key: unique,
                value: vec![40],
            });
        };

        // --- the control: the writing block merged alone keeps its write ---
        let mut alone = play(&repo, base, EPOCH - 3, 1, Body::Deploy(8)).await;
        with_unique_write(&mut alone);
        let (merged_alone, rejected_alone) =
            merge(&repo, base, vec![index(0xa0, base, alone)], BTreeMap::new())
                .await
                .expect("a single block merges");
        assert!(
            rejected_alone.is_empty(),
            "nothing to conflict with, so nothing is rejected"
        );
        assert_eq!(
            repo.get_native_reader(merged_alone)
                .await
                .get_native(PREFIX_POS, unique)
                .await
                .expect("a readable native leaf"),
            Some(vec![40]),
            "**control**: merged alone, the unique write survives — so a loss in the concurrent case \
             is the concurrency and not the merge's application"
        );

        // --- C207: the same block, concurrent with another cost-accounted block ---
        //
        // Both orderings, because which host the DAG keeps is hash-determined rather than
        // value-determined (`two_branch_blocks_writing_one_native_slot_do_not_panic_the_merge`
        // asserts exactly that). Running one ordering would let the test pass by luck of which host
        // won.
        let base_vault = {
            let native = NativeSystemState::new(Arc::new(InMemNativeStore::new(
                repo.get_native_reader(base).await,
            )));
            i64::from(native.pos_vault_balance().await.unwrap())
        };
        for unique_on in [0xa0u8, 0xb0u8] {
            let mut first = play(&repo, base, EPOCH - 3, 1, Body::Deploy(8)).await;
            let mut second = play(&repo, base, EPOCH - 3, 1, Body::Deploy(9)).await;
            if unique_on == 0xa0 {
                with_unique_write(&mut first);
            } else {
                with_unique_write(&mut second);
            }
            let (merged, rejected) = merge(
                &repo,
                base,
                vec![index(0xa0, base, first), index(0xb0, base, second)],
                BTreeMap::new(),
            )
            .await
            .expect("two concurrent cost-accounted blocks merge");

            assert!(
                rejected.is_empty(),
                "each block's cost accounting is now a set of moves the merge re-applies, so two \
                 concurrent charges are not competing snapshots of one slot and neither block loses \
                 its own writes with a whole-block rejection"
            );
            let reader = repo.get_native_reader(merged).await;
            assert_eq!(
                reader
                    .get_native(PREFIX_POS, unique)
                    .await
                    .expect("a readable native leaf"),
                Some(vec![40]),
                "**C207, fixed**: the block carrying the unique write is kept, and so is the write"
            );
            let native = NativeSystemState::new(Arc::new(InMemNativeStore::new(
                repo.get_native_reader(merged).await,
            )));
            assert_eq!(
                i64::from(native.pos_vault_balance().await.unwrap()),
                base_vault + 1000,
                "and the vault holds the **sum** of the two charges: keeping both blocks must not \
                 become paying the vault once for two debits, which is the REV this whole path is \
                 answerable for"
            );
        }
    }

    /// **The developer fee reserve composes through the merge** (#655). Two concurrent blocks each
    /// carry a deploy that burned 1 000 on a genesis with the shipped producer share and a
    /// 500-basis-point reserve. Cost accounting is composed at merge time, so the merged state must
    /// pay the reserve **both** deploys' shares, from the same `fee_split` `pay_executor` uses, and the
    /// staking vault must keep exactly the rest: the reserve's address is an additive slot, so the two
    /// blocks compose on it rather than conflict.
    #[tokio::test]
    async fn the_developer_reserve_composes_across_concurrent_blocks() {
        let reserve_addr = payer(7).1;
        let (repo, base) = genesis_with_fees(
            2500,
            Some(rchain_rholang::native_state::DeveloperReserve {
                share: nn(500),
                address: reserve_addr.clone(),
            }),
        )
        .await;
        let read = |state: Blake2b256Hash| {
            let repo = &repo;
            async move {
                NativeSystemState::new(Arc::new(InMemNativeStore::new(
                    repo.get_native_reader(state).await,
                )))
            }
        };
        let base_vault = i64::from(read(base).await.pos_vault_balance().await.unwrap());
        let chain = |n: u8, payer_byte: u8| {
            Arc::new(DeployChainIndex {
                first_deploy_ordinal: 0,
                native_ordinals: BTreeMap::new(),
                native_effects: Vec::new(),
                host_block: Blake2b256Hash::from_bytes([n; 32]),
                deploys_with_cost: BTreeSet::from([DeployIdWithCost {
                    id: vec![n],
                    cost: 1000,
                }]),
                pre_state_hash: base,
                post_state_hash: base,
                event_log_index: EventLogIndex::empty(),
                state_changes: StateChange::empty(),
                cost_moves: BTreeMap::from([(
                    vec![n],
                    CostMoves {
                        deployer: payer(payer_byte).1,
                        charge: 1000,
                        refund: 0,
                        burned: 1000,
                        ordinal: 0,
                    },
                )]),
                executor: payer(1).1,
            })
        };
        let blocks = vec![
            BlockIndex {
                block_hash: block_hash(0xa0),
                deploy_chains: vec![chain(0xa0, 8)],
            },
            BlockIndex {
                block_hash: block_hash(0xb0),
                deploy_chains: vec![chain(0xb0, 9)],
            },
        ];
        let (merged, rejected) = merge(&repo, base, blocks, BTreeMap::new())
            .await
            .expect("two funded deploys merge");
        assert!(rejected.is_empty(), "nothing conflicts: {rejected:?}");
        let native = read(merged).await;
        assert_eq!(
            i64::from(native.vault_balance(&reserve_addr).await.unwrap().unwrap()),
            100,
            "five percent of each burn, from both blocks"
        );
        assert_eq!(
            i64::from(native.vault_balance(&payer(1).1).await.unwrap().unwrap()),
            500,
            "a quarter of each burn to the producer"
        );
        assert_eq!(
            i64::from(native.pos_vault_balance().await.unwrap()),
            base_vault + 1400,
            "and the staking vault keeps the 700 of each burn that neither share took"
        );
    }

    /// **The 2026-11-23 halt (C405), at the merge boundary.** A spender's funding chain lost conflict
    /// resolution (a sibling block rejected whole), and the spender — a descendant of it — stayed in
    /// the accepted set. Cost accounting then composed its burned phlo onto a vault the base never
    /// funded. The old behaviour refused the whole merge, so every proposal on that view failed and
    /// the chain stopped (`cost accounting would take a vault to -1902`). This arm pins the fix: the
    /// unfundable chain is **rejected**, the merge succeeds, and the innocent chain survives.
    #[tokio::test]
    async fn a_spend_whose_funding_chain_lost_is_rejected_rather_than_halting_the_merge() {
        check_unfundable_spender_repair(None).await;
    }

    /// #789: preserving a mandatory chain must not make every unrelated user chain of
    /// its host irremovable. A rejected spender has its own native write and accounting.
    #[tokio::test]
    async fn unfundable_spender_preserves_independent_same_host_system_and_user_chains() {
        check_unfundable_spender_repair(Some(false)).await;
    }

    /// Negative control: an actual dependency on the spender is different from a
    /// shared host. A mandatory dependent must remain non-removable.
    #[tokio::test]
    async fn unfundable_spender_with_dependent_system_chain_still_refuses_merge() {
        check_unfundable_spender_repair(Some(true)).await;
    }

    async fn check_unfundable_spender_repair(system_depends_on_spender: Option<bool>) {
        let (repo, base) = genesis().await;
        // `payer(10)` was never funded at genesis: the base holds nothing for it.
        let spender = Arc::new(DeployChainIndex {
            first_deploy_ordinal: 0,
            native_ordinals: BTreeMap::new(),
            // An effect of its own, so its rejection is a loss the ledger names rather than an
            // effect-free dummy.
            native_effects: vec![NativeStoreAction::Put {
                prefix: PREFIX_POS,
                key: Blake2b256Hash::from_bytes([12; 32]),
                value: vec![1],
            }],
            host_block: Blake2b256Hash::from_bytes([0xa0; 32]),
            deploys_with_cost: BTreeSet::from([DeployIdWithCost {
                id: vec![0xa0],
                cost: 500,
            }]),
            pre_state_hash: base,
            post_state_hash: base,
            event_log_index: EventLogIndex::empty(),
            state_changes: StateChange::empty(),
            cost_moves: BTreeMap::from([(
                vec![0xa0],
                CostMoves {
                    deployer: payer(10).1,
                    charge: 500,
                    refund: 0,
                    burned: 500,
                    ordinal: 0,
                },
            )]),
            executor: payer(1).1,
        });
        let unique = Blake2b256Hash::from_bytes([11; 32]);
        let innocent = Arc::new(DeployChainIndex {
            first_deploy_ordinal: 0,
            native_ordinals: BTreeMap::new(),
            native_effects: vec![NativeStoreAction::Put {
                prefix: PREFIX_POS,
                key: unique,
                value: vec![5],
            }],
            host_block: Blake2b256Hash::from_bytes([0xb0; 32]),
            deploys_with_cost: BTreeSet::from([DeployIdWithCost {
                id: vec![0xb0],
                cost: 0,
            }]),
            pre_state_hash: base,
            post_state_hash: base,
            event_log_index: EventLogIndex::empty(),
            state_changes: StateChange::empty(),
            cost_moves: BTreeMap::new(),
            executor: payer(1).1,
        });
        let mut same_host = vec![spender];
        let same_host_user_id = vec![0xa1; 32];
        let system_id = sys_deploy_id(&block_hash(0xa0), 2);
        let same_host_user_key = Blake2b256Hash::from_bytes([13; 32]);
        let system_key = Blake2b256Hash::from_bytes([14; 32]);
        if let Some(dependent) = system_depends_on_spender {
            let mut same_host_user =
                (*chain_for_refusal(0xa0, same_host_user_id.clone(), base)).clone();
            same_host_user.first_deploy_ordinal = 1;
            same_host_user.native_effects = vec![NativeStoreAction::Put {
                prefix: PREFIX_POS,
                key: same_host_user_key,
                value: vec![6],
            }];
            let mut system = (*chain_for_refusal(0xa0, system_id.clone(), base)).clone();
            system.first_deploy_ordinal = 2;
            system.native_effects = vec![NativeStoreAction::Put {
                prefix: PREFIX_POS,
                key: if dependent {
                    Blake2b256Hash::from_bytes([12; 32])
                } else {
                    system_key
                },
                value: vec![7],
            }];
            same_host.extend([Arc::new(same_host_user), Arc::new(system)]);
        }
        let blocks = vec![
            BlockIndex {
                block_hash: block_hash(0xa0),
                deploy_chains: same_host,
            },
            BlockIndex {
                block_hash: block_hash(0xb0),
                deploy_chains: vec![innocent],
            },
        ];

        let result = merge(&repo, base, blocks, BTreeMap::new()).await;
        if system_depends_on_spender == Some(true) {
            let error = result.expect_err("a true mandatory dependent cannot be removed");
            assert!(
                error.contains("cost accounting would take a vault to -500"),
                "must fail closed on the actual accounting deficit: {error}"
            );
            return;
        }
        let (merged, rejected) =
            result.expect("the merge must reject the unfundable chain, not fail closed");

        assert!(
            rejected.contains(&vec![0xa0]),
            "the chain whose burn the base cannot fund is the rejected deploy, not a merge error: \
             {rejected:?}"
        );
        assert!(
            !rejected.contains(&vec![0xb0]),
            "the innocent chain is untouched"
        );
        let reader = repo.get_native_reader(merged).await;
        assert_eq!(
            rejected,
            BTreeSet::from([vec![0xa0]]),
            "only the unfundable spender is rejected"
        );
        if system_depends_on_spender == Some(false) {
            assert!(!rejected.contains(&system_id));
            assert!(!rejected.contains(&same_host_user_id));
            assert_eq!(
                reader
                    .get_native(PREFIX_POS, same_host_user_key)
                    .await
                    .unwrap(),
                Some(vec![6]),
                "an independent same-host user write survives"
            );
            assert_eq!(
                reader.get_native(PREFIX_POS, system_key).await.unwrap(),
                Some(vec![7]),
                "an independent mandatory close write survives"
            );
        }
        assert_eq!(
            reader
                .get_native(PREFIX_POS, unique)
                .await
                .expect("a readable native leaf"),
            Some(vec![5]),
            "the rest of the merge still applies"
        );
        assert_eq!(
            reader
                .get_native(
                    rchain_rspace::native_store::PREFIX_VAULT,
                    vault_key(&payer(10).1),
                )
                .await
                .expect("a readable vault leaf"),
            None,
            "and the rejected chain's charge was not invented against an empty vault"
        );
        assert_eq!(
            reader
                .get_native(PREFIX_POS, Blake2b256Hash::from_bytes([12; 32]))
                .await
                .unwrap(),
            None,
            "the rejected spender's native effect is absent"
        );
        let base_reader = repo.get_native_reader(base).await;
        assert_eq!(
            reader
                .get_native(PREFIX_POS, pos_vault_key())
                .await
                .unwrap(),
            base_reader
                .get_native(PREFIX_POS, pos_vault_key())
                .await
                .unwrap(),
            "rejected accounting cannot credit the staking vault"
        );
        let producer_slot = vault_key(&payer(1).1);
        assert_eq!(
            reader
                .get_native(rchain_rspace::native_store::PREFIX_VAULT, producer_slot)
                .await
                .unwrap(),
            base_reader
                .get_native(rchain_rspace::native_store::PREFIX_VAULT, producer_slot)
                .await
                .unwrap(),
            "rejected accounting cannot credit the producer"
        );
    }

    fn chain_for_refusal(host: u8, id: Vec<u8>, base: Blake2b256Hash) -> Arc<DeployChainIndex> {
        Arc::new(DeployChainIndex {
            first_deploy_ordinal: 0,
            native_ordinals: BTreeMap::new(),
            native_effects: Vec::new(),
            host_block: Blake2b256Hash::from_bytes([host; 32]),
            deploys_with_cost: BTreeSet::from([DeployIdWithCost { id, cost: 0 }]),
            pre_state_hash: base,
            post_state_hash: base,
            event_log_index: EventLogIndex::empty(),
            state_changes: StateChange::empty(),
            cost_moves: BTreeMap::new(),
            executor: payer(1).1,
        })
    }

    /// **A system deploy in the dependent closure is not dropped.** The repair's closure is the
    /// offending chain *plus its dependents*; checking only the host would drop a close chain that
    /// descends from the unfundable one (C344). The positive control is the same graph without the
    /// system deploy, where the closure is removable and no user chain is lost.
    #[test]
    fn a_system_deploy_in_the_dependent_closure_is_not_dropped() {
        let base = Blake2b256Hash::from_bytes([0u8; 32]);
        let spender = chain_for_refusal(0xa0, vec![0xa0; 32], base);
        let dependent = chain_for_refusal(0xb0, vec![0xb0; 32], base);
        let mut system_id = vec![0xc0u8; 33];
        system_id[32] = 2; // CloseBlock
        let system = chain_for_refusal(0xc0, system_id, base);

        let mut dependency_map: BTreeMap<Arc<DeployChainIndex>, BTreeSet<Arc<DeployChainIndex>>> =
            BTreeMap::new();
        dependency_map.insert(
            Arc::clone(&spender),
            BTreeSet::from([Arc::clone(&dependent), Arc::clone(&system)]),
        );
        let offending = BTreeSet::from([Arc::clone(&spender)]);
        assert!(
            refusal_closure(&offending, &dependency_map).is_none(),
            "a closure containing a system deploy must not be droppable"
        );

        let mut user_only = dependency_map.clone();
        user_only.insert(
            Arc::clone(&spender),
            BTreeSet::from([Arc::clone(&dependent)]),
        );
        let closure =
            refusal_closure(&offending, &user_only).expect("a closure of user chains is removable");
        assert!(closure.contains(&spender));
        assert!(closure.contains(&dependent));
        assert!(!closure.contains(&system));
    }

    /// The state the C344 merge fixtures fork from: v4 jailed at boundary 30 with a vote window
    /// open, validator 1's ballot recorded in block 31, then a boundary block at 40 that rewrites
    /// the ballot map **unchanged** and a concurrent block at 32 that adds validator 2's ballot.
    /// Both are played from the same pre-state and neither has seen the other.
    async fn exact_threshold_branch() -> (RhoHistoryRepository, Blake2b256Hash, Played, Played) {
        let (repo, base) = liveness_genesis().await;
        let anchor = play_with(
            &repo,
            base,
            10,
            10,
            Body::Nothing,
            &[(1, 10), (2, 10), (3, 10), (4, 10)],
        )
        .await;
        let after_anchor = checkpoint(&repo, base, &anchor).await;
        let first_absence = play_with(
            &repo,
            after_anchor,
            20,
            20,
            Body::Nothing,
            &[(1, 20), (2, 20), (3, 20)],
        )
        .await;
        let after_first = checkpoint(&repo, after_anchor, &first_absence).await;
        let jail = play_with(
            &repo,
            after_first,
            30,
            30,
            Body::Nothing,
            &[(1, 30), (2, 30), (3, 30)],
        )
        .await;
        let after_jail = checkpoint(&repo, after_first, &jail).await;

        // The fixture's premise: v4 is jailed and a vote window is open for it.
        let armed = NativeSystemState::new(Arc::new(InMemNativeStore::new(
            repo.get_native_reader(after_jail).await,
        )));
        assert!(
            armed.liveness().await.unwrap()[&validator(4)].is_jailed(),
            "the fixture must have jailed v4 before it votes"
        );
        assert!(
            armed
                .vote_windows()
                .await
                .unwrap()
                .contains_key(&validator(4)),
            "the fixture must have an open window before it votes"
        );

        // Validator 1's ballot lands in block 31. It is not a boundary, so its only native write is
        // the ballot map itself.
        let ballot = play_with(&repo, after_jail, 31, 31, Body::Vote(1), &[]).await;
        let after_ballot = checkpoint(&repo, after_jail, &ballot).await;
        let with_one = NativeSystemState::new(Arc::new(InMemNativeStore::new(
            repo.get_native_reader(after_ballot).await,
        )));
        assert_eq!(
            with_one.slash_votes().await.unwrap().len(),
            1,
            "block 31 records exactly one ballot"
        );

        // **A** is a boundary block built on the same pre-state. Its prelude tallies the one ballot
        // (10 of 30 active stake — not a passing vote) and writes the map back **unchanged**. **B**
        // is a concurrent block that casts validator 2's ballot from the same pre-state, so its value
        // is `{v1, v2}`. B does not see A.
        let block_a_played = play_with(
            &repo,
            after_ballot,
            40,
            40,
            Body::Nothing,
            &[(1, 40), (2, 40), (3, 40)],
        )
        .await;
        let block_b_played = play_with(&repo, after_ballot, 32, 32, Body::Vote(2), &[]).await;
        (repo, after_ballot, block_a_played, block_b_played)
    }

    /// **C344's exact-threshold failure, reduced to a merge fixture.**
    ///
    /// The live run lost validator 1's ballot while the target stayed jailed: the prelude rewrites
    /// `pos:slash-votes` at **every** advancing boundary, and `NativeStore` records the `Put` even when
    /// the map is byte-for-byte what the pre-state already held. That no-op write is enough to make a
    /// finalized boundary chain a conflict partner of a concurrent user `voteSlash` chain — and the
    /// conflict is resolved by rejecting the **user** chain, because a conflict-scope chain that
    /// conflicts with a finally-accepted one is forced out (`incompatible_with_final`,
    /// `sdk/src/dag/merging.rs:54-72`). The ballot dies though nothing wrote a different value.
    ///
    /// This is the shape the cost-based tests cannot see: with both chains in the conflict scope the
    /// resolver would reject the **zero-cost** boundary instead (`merge_by_cost`, below). The veto only
    /// exists across the final/conflict boundary, so the fixture puts the boundary in the final scope.
    #[tokio::test]
    async fn a_finalized_boundary_noop_does_not_reject_a_concurrent_ballot() {
        let (repo, after_ballot, block_a_played, block_b_played) = exact_threshold_branch().await;
        let block_a = index_from_by_deploy(&repo, 0xa0, after_ballot, &block_a_played, None).await;
        let block_b =
            index_from_by_deploy(&repo, 0xb0, after_ballot, &block_b_played, Some(0xb1)).await;

        let outcome = merge_scoped(
            &repo,
            after_ballot,
            vec![block_a, block_b],
            BTreeSet::from([block_hash(0xa0)]),
            BTreeSet::from([block_hash(0xb0)]),
            BTreeMap::new(),
        )
        .await
        .expect("the two-block scope merges");

        let merged = NativeSystemState::new(Arc::new(InMemNativeStore::new(
            repo.get_native_reader(outcome.state).await,
        )));
        let ballots = merged.slash_votes().await.unwrap();
        let first = BallotKey {
            target: validator(4),
            voter: validator(1),
        };
        let second = BallotKey {
            target: validator(4),
            voter: validator(2),
        };
        assert!(
            ballots.contains_key(&first),
            "validator 1's ballot must survive: {ballots:?}"
        );
        assert!(
            ballots.contains_key(&second),
            "the concurrent ballot must not die with a boundary that wrote the same bytes back: \
             rejected={:?}, dropped={:?}",
            outcome.rejected_deploys,
            outcome.report.dropped_native_slots
        );
        assert!(
            outcome.rejected_deploys.is_empty(),
            "nothing had to be rejected: the finalized boundary changed nothing: {:?}",
            outcome.rejected_deploys
        );
        assert_eq!(
            outcome.report.rejected_chains, 0,
            "the merge report must agree: {:?}",
            outcome.report
        );
        assert_eq!(
            outcome
                .report
                .native_writer_of_slot
                .get(&(PREFIX_POS, pos_slash_votes_key()))
                .copied(),
            Some(Blake2b256Hash::from_bytes([0xb0; 32])),
            "the surviving ballot map is the vote block's, not the boundary's equal rewrite"
        );
    }

    /// **The same two blocks with both in the conflict scope.** Production cost would already reject
    /// the zero-cost boundary here, so this fixture is not what caught the defect — it pins that the
    /// fix does not need cost ordering to keep the ballot, and that the fold does not let the
    /// boundary's equal rewrite win after the conflict is gone.
    #[tokio::test]
    async fn a_concurrent_boundary_noop_does_not_overwrite_a_ballot() {
        let (repo, after_ballot, block_a_played, block_b_played) = exact_threshold_branch().await;
        let block_a = index_from_by_deploy(&repo, 0xa0, after_ballot, &block_a_played, None).await;
        let block_b =
            index_from_by_deploy(&repo, 0xb0, after_ballot, &block_b_played, Some(0xb1)).await;
        let outcome = merge_scoped(
            &repo,
            after_ballot,
            vec![block_a, block_b],
            BTreeSet::new(),
            BTreeSet::from([block_hash(0xa0), block_hash(0xb0)]),
            BTreeMap::new(),
        )
        .await
        .expect("the two-block scope merges");
        let merged = NativeSystemState::new(Arc::new(InMemNativeStore::new(
            repo.get_native_reader(outcome.state).await,
        )));
        let ballots = merged.slash_votes().await.unwrap();
        assert_eq!(ballots.len(), 2, "both ballots survive: {ballots:?}");
        assert!(ballots.contains_key(&BallotKey {
            target: validator(4),
            voter: validator(1),
        }));
        assert!(ballots.contains_key(&BallotKey {
            target: validator(4),
            voter: validator(2),
        }));
        assert!(outcome.rejected_deploys.is_empty());
        assert_eq!(outcome.report.conflict_chains, 2);
        assert_eq!(outcome.report.kept_chains, 2);
        assert_eq!(outcome.report.rejected_chains, 0);
    }

    /// **The negative control: a boundary that changes the ballot map is still a conflict partner.**
    /// The window opened at boundary 30 has five boundaries; at boundary 80 it expires and the
    /// prelude clears the target's ballots (`native_state.rs:2700-2720`). That `Delete` is a change,
    /// so it survives the effective-write filter and the boundary chain keeps the slot.
    #[tokio::test]
    async fn a_boundary_that_changes_the_ballot_map_still_conflicts() {
        let (repo, base) = liveness_genesis().await;
        let anchor = play_with(
            &repo,
            base,
            10,
            10,
            Body::Nothing,
            &[(1, 10), (2, 10), (3, 10), (4, 10)],
        )
        .await;
        let mut state = checkpoint(&repo, base, &anchor).await;
        for (number, participation) in [
            (20i64, vec![(1u8, 20i64), (2, 20), (3, 20)]),
            (30, vec![(1, 30), (2, 30), (3, 30)]),
        ] {
            let played = play_with(
                &repo,
                state,
                number,
                number as u8,
                Body::Nothing,
                &participation,
            )
            .await;
            state = checkpoint(&repo, state, &played).await;
        }
        let ballot = play_with(&repo, state, 31, 31, Body::Vote(1), &[]).await;
        state = checkpoint(&repo, state, &ballot).await;
        // The window opened at 30 has five boundaries; at 80 the prelude closes it and clears the
        // target's ballots. Capture that boundary with its own pre-state.
        let mut expiring = None;
        for number in [40i64, 50, 60, 70, 80] {
            let pre = state;
            let played = play_with(
                &repo,
                pre,
                number,
                number as u8,
                Body::Nothing,
                &[(1, number), (2, number), (3, number)],
            )
            .await;
            if number == 80 {
                expiring = Some((pre, played.clone()));
            }
            state = checkpoint(&repo, pre, &played).await;
        }
        let (pre80, played80) = expiring.expect("the fixture walked five boundaries");
        let effects = effective_native_effects(
            &repo,
            pre80,
            BlockNativeEffects::from_map(played80.by_deploy.clone()),
            &BTreeSet::new(),
        )
        .await
        .unwrap()
        .into_map();
        let slot = (PREFIX_POS, pos_slash_votes_key());
        let action = effects
            .values()
            .flatten()
            .find(|action| action.slot() == slot)
            .expect("the expiring boundary changes the ballot map, so its write survives");
        assert!(
            matches!(action, NativeStoreAction::Delete { .. }),
            "the change is the window's close clearing the ballots: {action:?}"
        );
    }

    /// **Law 17e's unit half**: the ordered walk drops unchanged writes and keeps changes, including
    /// a later ordinal that restores an earlier value.
    #[tokio::test]
    async fn a_noop_native_write_is_not_a_chain_slot() {
        let (repo, base) = liveness_genesis().await;
        let slot = pos_slash_votes_key();
        let put = |prefix, key, value: &[u8]| NativeStoreAction::Put {
            prefix,
            key,
            value: value.to_vec(),
        };
        let effects = BlockNativeEffects::from_map(BTreeMap::from([
            (0u32, vec![put(PREFIX_POS, slot, &[1])]), // absent -> 1: kept
            (1u32, vec![put(PREFIX_POS, slot, &[1])]), // 1 -> 1: dropped
            (2u32, vec![put(PREFIX_POS, slot, &[2])]), // 1 -> 2: kept
            (
                3u32,
                vec![NativeStoreAction::Delete {
                    prefix: PREFIX_POS,
                    key: slot,
                }],
            ), // 2 -> absent: kept
            (
                4u32,
                vec![NativeStoreAction::Delete {
                    prefix: PREFIX_POS,
                    key: slot,
                }],
            ), // absent -> absent: dropped
            (5u32, vec![put(PREFIX_POS, slot, &[1])]), // absent -> 1: kept (a restore)
        ]));
        let effective = effective_native_effects(&repo, base, effects, &BTreeSet::new())
            .await
            .unwrap()
            .into_map();
        assert_eq!(
            effective.keys().copied().collect::<Vec<_>>(),
            vec![0, 2, 3, 5]
        );
    }

    /// `merge`, but with the rejection key the **production** path uses.
    ///
    /// `merge` above passes `|_| 0`, which is law 17a's cost component discarded: every option costs
    /// the same, so the resolution is decided by size and then by the sorted chain set alone. That is
    /// right for the sibling-boundary tests, which are about *values*, and it is exactly wrong for
    /// #280, where the whole question is whether the option that keeps a user chain loses to the one
    /// that keeps three zero-cost boundary chains. Production passes
    /// `DeployChainIndex::deploy_chain_cost` (`casper/src/multi_parent_casper.rs`), and so does this.
    async fn merge_by_cost(
        repo: &RhoHistoryRepository,
        base: Blake2b256Hash,
        blocks: Vec<BlockIndex>,
    ) -> Result<(Blake2b256Hash, BTreeSet<Vec<u8>>), String> {
        let scope = MergeScope {
            fork_blocks: BTreeSet::new(),
            final_scope: BTreeSet::new(),
            conflict_scope: blocks.iter().map(|b| b.block_hash).collect(),
            ancestry: BTreeMap::new(),
        };
        let lookup = move |h: BlockHash| {
            let found = blocks.iter().find(|b| b.block_hash == h).cloned();
            async move {
                found
                    .map(Arc::new)
                    .ok_or_else(|| format!("no index for {h:?}"))
            }
        };
        MergeScope::merge(
            &scope,
            base,
            &RejectionsMap::new(),
            repo,
            &lookup,
            DeployChainIndex::deploy_chain_cost,
        )
        .await
        .map(|o| (o.state, o.rejected_deploys))
    }

    /// **The merge's report is the ledger the live incident lacked** (#280).
    ///
    /// On the net, a merge rejected a boundary chain and with it a user deploy; the deploy's id went
    /// into the block's `rejectedDeploys`, its own status stayed `ProcessedWithSuccess`, and **nothing
    /// anywhere said what the rejection cost** — no counter, no line, no record of the effects that
    /// went unwritten. So this asserts the report against a rejection that really happens: which slots
    /// were dropped and who wrote them, that a rejected cost-accounted chain is counted, that the
    /// winner of each surviving slot is named, and — the two that must never fire — that every
    /// rejection has a reason (I1) and that every kept chain's write reached the batch (I2).
    #[tokio::test]
    async fn the_merge_report_names_every_dropped_native_write() {
        let (repo, base) = genesis().await;
        let a = play(&repo, base, EPOCH, 1, Body::Nothing).await;
        let b = play(&repo, base, EPOCH, 2, Body::Nothing).await;
        let a_slots = a.own.len();
        let report = merge_with_report(
            &repo,
            base,
            vec![index(0xa0, base, a), index(0xb0, base, b)],
        )
        .await
        .expect("sibling boundary blocks merge")
        .report;

        assert!(!report.is_quiet(), "a rejection is never quiet: {report:?}");
        assert_eq!(report.conflict_chains, 2, "two chains were in scope");
        assert_eq!(report.kept_chains, 1, "one survived");
        assert_eq!(report.rejected_chains, 1, "and one was rejected");
        assert_eq!(
            report.dropped_native_slots.len(),
            a_slots,
            "**every** native slot the rejected chain would have written is named, with its host — \
             this is the list the incident could not produce: {report:?}"
        );
        let in_scope = [
            Blake2b256Hash::from_bytes([0xa0; 32]),
            Blake2b256Hash::from_bytes([0xb0; 32]),
        ];
        assert!(
            !report.native_writer_of_slot.is_empty(),
            "a boundary round writes slots, so the survivors are named: {report:?}"
        );
        assert!(
            report
                .native_writer_of_slot
                .values()
                .all(|h| in_scope.contains(h)),
            "every surviving slot names **one of the blocks in scope** as its writer — the map the \
             incident had no way to read: {:?}",
            report.native_writer_of_slot
        );
        assert!(
            report.rejections_without_a_conflict.is_empty(),
            "**I1**: every rejected chain conflicts with a kept chain or depends on a rejected one — \
             a rejection with neither is a chain dropped for no reason of its own: {report:?}"
        );
        assert!(
            report.unapplied_kept_writes.is_empty(),
            "**I2**: every slot a kept chain wrote has its action in the merged batch: {report:?}"
        );
        assert!(
            report.describe().contains("chains in scope"),
            "and the line an operator gets names them: {}",
            report.describe()
        );
    }

    /// **#280: an epoch-boundary round loses the deploy that rode in on a contending block.**
    ///
    /// C207 removed the conflict that was *universal* — cost accounting left the block's native set,
    /// so a user-deploy block stopped overlapping every concurrent sibling on `pos:vault`. What it
    /// did not remove is the conflict C207's own note calls safe, in as many words: *"a boundary
    /// writes no `pos:vault`, and two sibling boundaries compute identical values from one pre-state,
    /// so rejecting one leaves the other's equal write in place while the epoch machinery keeps
    /// working."* At an **epoch boundary every** block runs `close_block`, so every block's native set
    /// holds the PoS slots the boundary writes and **all of them contend**. Two things then compose
    /// badly: the conflict relation is over the **host block** rather than the chain
    /// (`NativeRelations::conflicting` compares host key-sets), and the rejection rule is over the host
    /// block too (`reject_whole_blocks`) — so resolving the contention rejects a block *whole*, and a
    /// user deploy that rode in on it loses everything, including effects that touched no contended
    /// slot at all.
    ///
    /// **The fixture is the incident's shape, not a hand-written overlap**: four blocks at the boundary
    /// height, three of them empty and one carrying a user deploy, which is exactly the round the live
    /// chain ran at height 100 (`spec/audit/evidence/n280-merge-loses-a-write-results.md`). The block
    /// that carries the deploy gets a **second chain** for it, the way a real block does, and the
    /// question is whether that chain survives a contention it took no part in.
    ///
    /// **The assertion is the deploy's own effect, not a chain id**, because a chain id is the fix's
    /// vocabulary and an effect is the protocol's: `pre_charge` moves 500 out of the payer's vault, so
    /// at the merged root the payer is out exactly 500 — however the boundary contention was resolved,
    /// and whichever of the four blocks carried the deploy (which host the DAG keeps is hash-determined
    /// rather than value-determined, so one ordering could pass by luck).
    #[tokio::test]
    async fn a_boundary_round_does_not_lose_a_contained_deploys_charge() {
        let (repo, base) = genesis().await;
        let balance = |state: Blake2b256Hash| {
            let address = payer(8).1.clone();
            let repo = &repo;
            async move {
                let native = NativeSystemState::new(Arc::new(InMemNativeStore::new(
                    repo.get_native_reader(state).await,
                )));
                i64::from(native.vault_balance(&address).await.unwrap().unwrap())
            }
        };
        let base_balance = balance(base).await;
        assert_eq!(base_balance, 1000, "the fixture funds the payer");

        for deploying in [0xa0u8, 0xb0, 0xc0, 0xd0] {
            let mut blocks = Vec::new();
            for n in [0xa0u8, 0xb0, 0xc0, 0xd0] {
                let body = if n == deploying {
                    Body::Deploy(8)
                } else {
                    Body::Nothing
                };
                let played = play(&repo, base, EPOCH, 1, body).await;
                blocks.push(if n == deploying {
                    // The deploy's own chain, beside the boundary's: a real block has one per deploy,
                    // and **it is the chain that carries no contended slot** — which is the whole of
                    // why the fix works and why the fixture has to get it right rather than clone the
                    // boundary chain.
                    index_with_deploy(n, base, played, n + 1)
                } else {
                    index(n, base, played)
                });
            }

            let (merged, rejected) = merge_by_cost(&repo, base, blocks)
                .await
                .unwrap_or_else(|e| {
                    panic!("the boundary round merges (deploy on {deploying:#x}): {e}")
                });
            assert_eq!(
                balance(merged).await,
                base_balance - 500,
                "the deploy's charge must be applied at the merged root whichever block carried it \
                 (deploy on {deploying:#x}; the merge rejected {rejected:?})"
            );
        }
    }

    /// The issue's event-log shape: A leaves a linear produce, B consumes it through a persistent
    /// receive. `are_conflicting`'s potential-COMM check flags the pair because the persistent
    /// consume remains in `consumes_created_and_not_destroyed`, while `depends(B, A)` is also true.
    async fn event_repo() -> RhoHistoryRepository {
        let manager = InMemoryStoreManager::default();
        create_history_repository::<SortedProc, BindPattern, ListParWithRandom, TaggedContinuation>(
            &manager, "rspace",
        )
        .await
        .expect("an in-memory history repository")
    }

    fn persistent_receive_pair() -> (EventLogIndex, EventLogIndex) {
        let channel = "probe-channel".to_string();
        let produce = Produce::apply(&channel, &"probe-datum".to_string(), false);
        let consume = rchain_rspace::trace::event::Consume::apply(
            &[channel],
            &["m".to_string()],
            &"continuation".to_string(),
            true,
        );
        let a = EventLogIndex {
            produces_linear: BTreeSet::from([produce.clone()]),
            ..EventLogIndex::empty()
        };
        let b = EventLogIndex {
            produces_consumed: BTreeSet::from([produce]),
            consumes_produced: BTreeSet::from([consume.clone()]),
            consumes_persistent: BTreeSet::from([consume]),
            ..EventLogIndex::empty()
        };
        (a, b)
    }

    fn event_chain(
        host: u8,
        ordinal: u32,
        deploy_id: u8,
        event_log_index: EventLogIndex,
    ) -> DeployChainIndex {
        DeployChainIndex {
            host_block: Blake2b256Hash::from_bytes([host; 32]),
            deploys_with_cost: BTreeSet::from([DeployIdWithCost {
                id: vec![deploy_id],
                cost: 0,
            }]),
            pre_state_hash: Blake2b256Hash::from_bytes([0u8; 32]),
            post_state_hash: Blake2b256Hash::from_bytes([0u8; 32]),
            event_log_index,
            state_changes: StateChange::empty(),
            cost_moves: BTreeMap::new(),
            executor: String::new(),
            native_effects: Vec::new(),
            first_deploy_ordinal: ordinal,
            native_ordinals: BTreeMap::new(),
        }
    }

    fn sees_ancestry() -> BTreeMap<BlockHash, BTreeSet<BlockHash>> {
        BTreeMap::from([(
            BlockHash::new([2; 32]),
            BTreeSet::from([BlockHash::new([1; 32])]),
        )])
    }

    #[test]
    fn ordered_event_interference_is_a_dependency_not_a_conflict() {
        let (a_log, b_log) = persistent_receive_pair();
        let a = event_chain(1, 0, 1, a_log.clone());
        let b = event_chain(2, 0, 2, b_log.clone());

        assert!(
            are_conflicting(&a.event_log_index, &b.event_log_index),
            "the raw potential-COMM predicate flags the pair"
        );
        assert!(
            DeployChainIndex::depends(&b, &a),
            "B consumed A's produce, so the event-log dependency is true"
        );

        let concurrent = EventRelations {
            ancestry: &BTreeMap::new(),
        };
        assert!(
            concurrent.conflicting(&a, &b),
            "without ancestry the interference is a conflict"
        );

        let ancestry = sees_ancestry();
        let ordered = EventRelations {
            ancestry: &ancestry,
        };
        assert!(
            !ordered.conflicting(&a, &b) && !ordered.conflicting(&b, &a),
            "B saw A, so their interference is not a conflict in either argument order"
        );
        assert!(
            ordered.depends(&b, &a) && !ordered.depends(&a, &b),
            "the dependency points from the descendant to the ancestor"
        );

        let same_block_a = event_chain(1, 0, 1, a_log.clone());
        let same_block_b = event_chain(1, 1, 2, b_log);
        assert!(
            !ordered.conflicting(&same_block_a, &same_block_b),
            "one block's chains are ordered by deploy ordinal"
        );
        assert!(
            ordered.depends(&same_block_b, &same_block_a),
            "the later chain depends on the earlier one"
        );
    }

    #[test]
    fn concurrent_event_interference_still_conflicts() {
        let (a_log, b_log) = persistent_receive_pair();
        let a = event_chain(1, 0, 1, a_log);
        let b = event_chain(2, 0, 2, b_log);
        let rel = EventRelations {
            ancestry: &BTreeMap::new(),
        };
        assert!(rel.conflicting(&a, &b));
        assert!(rel.conflicting(&b, &a));
    }

    #[test]
    fn ordered_duplicate_deploy_ids_still_conflict() {
        let a = event_chain(1, 0, 7, EventLogIndex::empty());
        let b = event_chain(2, 0, 7, EventLogIndex::empty());
        let ancestry = sees_ancestry();
        let rel = EventRelations {
            ancestry: &ancestry,
        };
        assert!(
            rel.conflicting(&a, &b),
            "shared deploy ids remain conflict partners regardless of ancestry"
        );
    }

    async fn block_with_chain(host: u8, chain: DeployChainIndex) -> BlockIndex {
        BlockIndex {
            block_hash: block_hash(host),
            deploy_chains: vec![Arc::new(chain)],
        }
    }

    #[tokio::test]
    async fn the_fringe_merge_keeps_an_ordered_persistent_receiver() {
        let repo = event_repo().await;
        let base = repo.root();
        let (a_log, b_log) = persistent_receive_pair();
        let mut a = event_chain(1, 0, 1, a_log);
        a.pre_state_hash = base;
        a.post_state_hash = base;
        let mut b = event_chain(2, 0, 2, b_log);
        b.pre_state_hash = base;
        b.post_state_hash = base;
        let a_block = block_with_chain(1, a).await;
        let b_block = block_with_chain(2, b).await;
        let ancestry = sees_ancestry();
        let final_scope = BTreeSet::from([block_hash(1)]);
        let conflict_scope = BTreeSet::from([block_hash(2)]);

        let outcome = merge_scoped(
            &repo,
            base,
            vec![a_block, b_block],
            final_scope.clone(),
            conflict_scope.clone(),
            ancestry,
        )
        .await
        .expect("an ordered interfering chain is not a conflict");

        assert!(
            outcome.rejected_deploys.is_empty(),
            "B must not be rejected: {:?}",
            outcome.rejected_deploys
        );
        assert!(
            outcome.rejected_user_hosts.is_empty(),
            "and the finalised floor has no host to refuse: {:?}",
            outcome.rejected_user_hosts
        );
        let protected = MergeScope {
            final_scope,
            conflict_scope,
            fork_blocks: BTreeSet::new(),
            ancestry: BTreeMap::new(),
        };
        assert!(
            finalised_floor(
                &protected.already_final_hosts(),
                &outcome.rejected_user_hosts
            )
            .is_ok(),
            "the fringe merge passes the floor"
        );
    }

    /// Issue #803: two concurrent deploys consuming the same linear datum in the **same**
    /// finalising layer resolve to one winner with the loser in the rejection ledger; the new floor
    /// (already-final protected scope only) accepts the resolution, while putting the old
    /// conflict-scope set into the floor would refuse it.
    #[tokio::test]
    async fn a_conflicting_pair_in_the_finalising_layer_resolves_and_records_the_loser() {
        let repo = event_repo().await;
        let base = repo.root();
        let channel = "race-channel".to_string();
        let produce = Produce::apply(&channel, &"race".to_string(), false);
        let log = |continued: &str| EventLogIndex {
            produces_consumed: BTreeSet::from([produce.clone()]),
            consumes_produced: BTreeSet::from([rchain_rspace::trace::event::Consume::apply(
                &[channel.clone()],
                &["x".to_string()],
                &continued.to_string(),
                false,
            )]),
            ..EventLogIndex::empty()
        };
        let mut a = event_chain(1, 0, 1, log("continuation-a"));
        a.pre_state_hash = base;
        a.post_state_hash = base;
        let mut b = event_chain(2, 0, 2, log("continuation-b"));
        b.pre_state_hash = base;
        b.post_state_hash = base;
        let a_block = block_with_chain(1, a).await;
        let b_block = block_with_chain(2, b).await;
        let layer: BTreeSet<BlockHash> = [block_hash(1), block_hash(2)].into_iter().collect();

        let outcome = merge_scoped(
            &repo,
            base,
            vec![a_block, b_block],
            BTreeSet::new(),
            layer.clone(),
            BTreeMap::new(),
        )
        .await
        .expect("the conflicting pair in the finalising layer resolves");
        assert_eq!(outcome.report.kept_chains, 1);
        assert_eq!(outcome.report.rejected_chains, 1);
        assert_eq!(outcome.rejected_deploys.len(), 1, "the loser is recorded");
        assert_eq!(outcome.rejected_user_hosts.len(), 1);

        let new_scope = MergeScope {
            final_scope: BTreeSet::new(),
            conflict_scope: layer.clone(),
            fork_blocks: BTreeSet::new(),
            ancestry: BTreeMap::new(),
        };
        finalised_floor(
            &new_scope.already_final_hosts(),
            &outcome.rejected_user_hosts,
        )
        .expect("the layer being finalised may resolve its own conflict");

        let old_floor_scope = MergeScope {
            final_scope: layer,
            conflict_scope: BTreeSet::new(),
            fork_blocks: BTreeSet::new(),
            ancestry: BTreeMap::new(),
        };
        assert!(
            finalised_floor(
                &old_floor_scope.already_final_hosts(),
                &outcome.rejected_user_hosts
            )
            .is_err(),
            "the old same-layer floor would have refused this resolution (the #803 wedge)"
        );
    }
}

#[cfg(test)]
mod index_stats_tests {
    use super::{BlockIndex, IndexStats};

    /// The progress line must name every counter, because that line is the only place the numbers
    /// become visible (#60) - a summary that silently dropped one would hide it again.
    #[test]
    fn the_summary_names_every_counter() {
        let stats = IndexStats {
            calls: 3,
            replay_fallbacks: 1,
            replay_millis: 42,
            replay_save_failures: 1,
            cache_len: 3,
            cache_pruned: 2,
            cache_capacity_evicted: 4,
        };
        let line = stats.summary();
        for needle in [
            "3 blocks indexed",
            "1 replay fallbacks",
            "42 ms",
            "1 not persisted",
            "index cache 3 entries",
            "2 pruned",
            "4 capacity evicted",
        ] {
            assert!(
                line.contains(needle),
                "summary {line:?} must name {needle:?}"
            );
        }
    }

    /// `read` is a snapshot of process-wide counters: a second read agrees with the first, which is
    /// the property the node's progress line relies on.
    #[test]
    fn read_reports_the_live_counters() {
        let before = IndexStats::read().calls;
        // `prune_cache` on an empty list removes nothing, so it must not move the counters.
        BlockIndex::prune_cache(&[]);
        let after = IndexStats::read();
        assert_eq!(after.calls, before);
        assert!(after.summary().contains("blocks indexed"));
    }

    /// Regress a local-view-dependent merge scope after a partition.
    ///
    /// The same parent/merge fringe has the same causal ancestors on both nodes,
    /// but one node may hold a later sibling child of the final fringe that is
    /// absent from the parent's ancestry. That unrelated child can have an older
    /// fringe. Reading the global child map without a causal bound changes
    /// prune_fringe and, for a nonempty seen closure, final_scope itself.
    /// This fixture gives every message a real seen closure (including itself);
    /// empty seen sets masked the divergence in the earlier version of this test.
    ///
    /// The raw global prune boundaries below MUST differ for the fixture to be
    /// meaningful. Scope calculation must ignore the noncausal child and agree.
    #[test]
    fn the_merge_scope_does_not_depend_on_which_children_this_node_holds() {
        use std::collections::{BTreeMap, BTreeSet};
        use std::sync::Arc;

        use rchain_block_storage::dag::finalizer::Message;
        use rchain_models::block_hash::BlockHash;
        use rchain_models::validator::Validator;
        use rchain_shared::refined::{BlockHeight, SeqNum};

        use crate::merging::MergeScope;

        let v = |n: u8| Validator::new([n; 65]);
        let h = |n: u8| BlockHash::new([n; 32]);
        let msg = |id: BlockHash,
                   sender: Validator,
                   height: i64,
                   seq: i64,
                   parents: Vec<BlockHash>,
                   fringe: Vec<BlockHash>,
                   seen: Vec<BlockHash>| Message {
            id,
            height: BlockHeight::try_from(height).unwrap(),
            sender,
            sender_seq: SeqNum::try_from(seq).unwrap(),
            bonds_map: BTreeMap::new(),
            parents: parents.into_iter().collect(),
            fringe: fringe.into_iter().collect(),
            seen: Arc::new(seen.into_iter().collect()),
        };

        // G is the genesis-ish base; F is a block both nodes have just finalised; C1 and C2 are two
        // blocks that justify F — the unfinalised tip. C1 carries F in its fringe; C2 is further back.
        let g = msg(h(1), v(1), 0, 0, vec![], vec![h(1)], vec![h(1)]);
        let f = msg(h(2), v(1), 3, 1, vec![h(1)], vec![h(1)], vec![h(1), h(2)]);
        let c1 = msg(
            h(3),
            v(1),
            4,
            2,
            vec![h(2)],
            vec![h(2)],
            vec![h(1), h(2), h(3)],
        );
        let c2 = msg(
            h(4),
            v(2),
            4,
            0,
            vec![h(2)],
            vec![h(1)],
            vec![h(1), h(2), h(4)],
        );

        let dag_data: BTreeMap<BlockHash, Message<BlockHash, Validator>> = [
            (g.id, g.clone()),
            (f.id, f.clone()),
            (c1.id, c1.clone()),
            (c2.id, c2.clone()),
        ]
        .into_iter()
        .collect();

        // Node A has only C1 as a child of F; node B has also received C2.
        let child_map_a: BTreeMap<BlockHash, BTreeSet<BlockHash>> = BTreeMap::from([
            (h(1), BTreeSet::from([h(2)])),
            (h(2), BTreeSet::from([h(3)])),
        ]);
        let child_map_b: BTreeMap<BlockHash, BTreeSet<BlockHash>> = BTreeMap::from([
            (h(1), BTreeSet::from([h(2)])),
            (h(2), BTreeSet::from([h(3), h(4)])),
        ]);

        let merge_fringe = BTreeSet::from([c1.id]);
        let final_fringe = BTreeSet::from([f.id]);

        // **The probe must be able to fail.** If both nodes derive the same prune fringe the test says
        // nothing about the read, so the two fringes are asserted apart first — a check that the
        // construction really does differ in the thing under test.
        let prune_a = rchain_block_storage::dag::message_map::prune_fringe(
            &dag_data,
            &final_fringe,
            &child_map_a,
        );
        let prune_b = rchain_block_storage::dag::message_map::prune_fringe(
            &dag_data,
            &final_fringe,
            &child_map_b,
        );
        assert_ne!(
            prune_a, prune_b,
            "the probe is degenerate: both nodes derive the same prune fringe {prune_a:?}, so it \
             cannot test whether the read matters"
        );

        let (scope_a, _) =
            MergeScope::from_dag(&merge_fringe, &final_fringe, &child_map_a, &dag_data).unwrap();
        let (scope_b, _) =
            MergeScope::from_dag(&merge_fringe, &final_fringe, &child_map_b, &dag_data).unwrap();

        assert_eq!(
            scope_a.final_scope,
            BTreeSet::new(),
            "the causal child keeps the final scope empty"
        );
        assert_eq!(scope_a.conflict_scope, BTreeSet::from([c1.id]));
        assert_eq!(
            scope_a, scope_b,
            "law 17a: the same justifications must give the same merge scope. Node A holds only C1 \
             below F; node B also holds C2. A's scope is {:?}; B's is {:?} — the difference is \
             an unrelated later child must not influence causal pruning.",
            scope_a, scope_b
        );
    }
}

#[cfg(test)]
mod kept_effect_coverage_tests {
    use super::*;
    use rchain_rspace::merger::channel_change::ChannelChange;

    fn hash(byte: u8) -> Blake2b256Hash {
        Blake2b256Hash::from_byte_array(&[byte; 32])
    }

    fn change(added: &[u8], removed: &[u8]) -> ChannelChange<Vec<u8>> {
        ChannelChange {
            added: added.iter().map(|b| vec![*b]).collect(),
            removed: removed.iter().map(|b| vec![*b]).collect(),
        }
    }

    #[test]
    fn coverage_preserves_duplicate_occurrences_within_and_across_kept_chains() {
        for copies in 1..8 {
            let a = StateChange {
                datums_changes: BTreeMap::from([(
                    hash(1),
                    change(&vec![7; copies], &vec![8; copies]),
                )]),
                kont_changes: BTreeMap::from([(
                    vec![hash(2)],
                    change(&vec![9; copies], &vec![10; copies]),
                )]),
                ..StateChange::default()
            };
            let combined = StateChange::combine(&a, &a);
            assert!(kept_effect_coverage([&a, &a].into_iter(), &combined).is_empty());
            for removed in [false, true] {
                let mut lost = combined.clone();
                let diff = lost.datums_changes.get_mut(&hash(1)).unwrap();
                if removed {
                    diff.removed.pop();
                } else {
                    diff.added.pop();
                }
                let diff = lost.kont_changes.get_mut(&vec![hash(2)]).unwrap();
                if removed {
                    diff.removed.pop();
                } else {
                    diff.added.pop();
                }
                let coverage = kept_effect_coverage([&a, &a].into_iter(), &lost);
                assert_eq!(coverage.unapplied_kept_datums, vec![hash(1)]);
                assert_eq!(coverage.unapplied_kept_konts, vec![vec![hash(2)]]);
            }
        }
    }

    proptest::proptest! {
        #![proptest_config(proptest::test_runner::Config::with_cases(32))]

        #[test]
        fn coverage_checks_every_serialized_occurrence(
            payloads in proptest::collection::vec(
                proptest::collection::vec(0u8..4, 0..5), 1..12),
            remove_from_removed in proptest::prelude::any::<bool>(),
        ) {
            let diff = ChannelChange { added: payloads.clone(), removed: payloads };
            let kept = StateChange {
                datums_changes: BTreeMap::from([(hash(1), diff.clone())]),
                kont_changes: BTreeMap::from([(vec![hash(2)], diff)]),
                ..StateChange::default()
            };
            let mut combined = StateChange::combine(&kept, &kept);
            for diff in combined.datums_changes.values_mut().chain(combined.kont_changes.values_mut()) {
                diff.added.reverse();
                diff.removed.reverse();
            }
            proptest::prop_assert!(kept_effect_coverage([&kept, &kept].into_iter(), &combined).is_empty());
            for diff in combined.datums_changes.values_mut().chain(combined.kont_changes.values_mut()) {
                if remove_from_removed { diff.removed.pop(); } else { diff.added.pop(); }
            }
            let coverage = kept_effect_coverage([&kept, &kept].into_iter(), &combined);
            proptest::prop_assert_eq!(coverage.unapplied_kept_datums, vec![hash(1)]);
            proptest::prop_assert_eq!(coverage.unapplied_kept_konts, vec![vec![hash(2)]]);
        }
    }

    #[test]
    fn disjoint_kept_changes_are_all_present() {
        let a = StateChange {
            datums_changes: BTreeMap::from([(hash(1), change(&[7], &[]))]),
            ..StateChange::default()
        };
        let b = StateChange {
            datums_changes: BTreeMap::from([(hash(2), change(&[], &[8]))]),
            ..StateChange::default()
        };
        let combined = StateChange::combine(&a, &b);
        assert!(kept_effect_coverage([&a, &b].into_iter(), &combined).is_empty());
    }

    #[test]
    fn a_dropped_channel_is_named() {
        let a = StateChange {
            datums_changes: BTreeMap::from([(hash(1), change(&[7], &[]))]),
            ..StateChange::default()
        };
        let b = StateChange {
            datums_changes: BTreeMap::from([(hash(2), change(&[8], &[]))]),
            ..StateChange::default()
        };
        let mut combined = StateChange::combine(&a, &b);
        combined.datums_changes.remove(&hash(1));
        let coverage = kept_effect_coverage([&a, &b].into_iter(), &combined);
        assert_eq!(
            coverage.unapplied_kept_datums,
            vec![hash(1)],
            "a combine that drops a kept chain's channel is the I2 tuple-space violation"
        );
    }

    #[test]
    fn a_dropped_entry_is_named() {
        let a = StateChange {
            kont_changes: BTreeMap::from([(vec![hash(1)], change(&[7], &[]))]),
            ..StateChange::default()
        };
        let mut combined = StateChange::combine(&a, &StateChange::empty());
        combined
            .kont_changes
            .get_mut(&vec![hash(1)])
            .expect("the channel is present")
            .added
            .clear();
        let coverage = kept_effect_coverage([&a].into_iter(), &combined);
        assert_eq!(coverage.unapplied_kept_konts, vec![vec![hash(1)]]);
    }

    #[test]
    fn the_report_names_a_final_scope_deploy_and_the_tuple_space_violation() {
        let mut report = MergeReport {
            final_scope_rejected_chains: 1,
            final_scope_rejected_deploys: vec![vec![0xab; 32]],
            ..MergeReport::default()
        };
        assert!(!report.is_quiet());
        assert!(report
            .describe()
            .contains("deploy(s) rode on a final-scope rejected chain"));
        report.unapplied_kept_datums = vec![hash(9)];
        assert!(!report.is_quiet());
        assert!(report.describe().contains("I2 VIOLATED (tuple space)"));
    }
}

#[cfg(test)]
mod rc1_guard_tests {
    use super::*;
    use rchain_shared::refined::{BlockHeight, SeqNum};

    fn msg(id: u8, parents: &[u8], seen: &[u8]) -> Message<BlockHash, Validator> {
        let hash = |b: u8| BlockHash::new([b; 32]);
        Message {
            id: hash(id),
            height: BlockHeight::zero(),
            sender: Validator::new([id; 65]),
            sender_seq: SeqNum::zero(),
            bonds_map: BTreeMap::new(),
            parents: parents.iter().map(|&b| hash(b)).collect(),
            fringe: BTreeSet::new(),
            seen: Arc::new(seen.iter().map(|&b| hash(b)).collect()),
        }
    }

    fn fork_fixture() -> (
        Message<BlockHash, Validator>,
        Message<BlockHash, Validator>,
        Message<BlockHash, Validator>,
        BTreeMap<BlockHash, Message<BlockHash, Validator>>,
    ) {
        let h = msg(1, &[], &[1]); // older finalised writer
        let f = msg(2, &[1], &[1, 2]); // the final fringe
        let c = msg(3, &[], &[3]); // a branch that does not see the final fringe
        let dag = BTreeMap::from([(h.id, h.clone()), (f.id, f.clone()), (c.id, c.clone())]);
        (h, f, c, dag)
    }

    #[test]
    fn a_fringe_merge_never_names_a_fork() {
        let (h, f, c, dag) = fork_fixture();
        let (scope, _) = MergeScope::from_fringes_guarded(
            MergeMode::Fringe,
            &[c.id].into_iter().collect(),
            &[f.id].into_iter().collect(),
            &[h.id].into_iter().collect(),
            &dag,
        )
        .expect("a well-formed dag");

        assert!(
            scope.fork_blocks.is_empty(),
            "the fringe merge finalises every conflict-scope block; none can be a fork"
        );
        assert!(
            scope.conflict_scope.contains(&c.id),
            "the newly finalised block stays merged, not rejected"
        );
    }

    #[test]
    fn a_conflict_merge_still_names_a_non_descendant_fork() {
        let (h, f, c, dag) = fork_fixture();
        let (scope, _) = MergeScope::from_fringes_guarded(
            MergeMode::Conflict,
            &[c.id].into_iter().collect(),
            &[f.id].into_iter().collect(),
            &[h.id].into_iter().collect(),
            &dag,
        )
        .expect("a well-formed dag");

        assert_eq!(
            scope.fork_blocks,
            [c.id].into_iter().collect::<BTreeSet<_>>(),
            "conflict work that did not see the final fringe is still a fork"
        );
    }

    #[test]
    fn the_finalised_floor_refuses_a_rejected_finalised_host() {
        let finalised: BTreeSet<BlockHash> = [BlockHash::new([1; 32])].into_iter().collect();
        let other: BTreeSet<BlockHash> = [BlockHash::new([2; 32])].into_iter().collect();
        let scope = MergeScope {
            final_scope: finalised.clone(),
            conflict_scope: BTreeSet::new(),
            fork_blocks: BTreeSet::new(),
            ancestry: BTreeMap::new(),
        };
        let protected = scope.already_final_hosts();
        assert!(finalised_floor(&protected, &other).is_ok());

        let clash: BTreeSet<BlockHash> = [BlockHash::new([1; 32]), BlockHash::new([2; 32])]
            .into_iter()
            .collect();
        let error = finalised_floor(&protected, &clash).expect_err("the overlap is refused");
        assert!(error.contains(&BlockHash::new([1; 32]).to_hex()));
        assert!(error.contains("previously finalised deploy cannot be rejected"));
    }

    /// Issue #803: a rejection hosted in the layer this merge is finalising is permitted and belongs
    /// in the ledger; only already-final hosts are protected by the floor.
    #[test]
    fn the_floor_does_not_refuse_a_rejection_in_the_finalising_layer() {
        let scope = MergeScope {
            final_scope: [BlockHash::new([1; 32])].into_iter().collect(),
            conflict_scope: [BlockHash::new([2; 32])].into_iter().collect(),
            fork_blocks: BTreeSet::new(),
            ancestry: BTreeMap::new(),
        };
        assert!(scope.final_scope.is_disjoint(&scope.conflict_scope));
        let rejected_in_layer: BTreeSet<BlockHash> =
            [BlockHash::new([2; 32])].into_iter().collect();
        finalised_floor(&scope.already_final_hosts(), &rejected_in_layer)
            .expect("the finalising layer is resolved, not refused");
    }

    fn chain_with(host: u8, deploy_id: Vec<u8>, effects: bool) -> Arc<DeployChainIndex> {
        Arc::new(DeployChainIndex {
            host_block: Blake2b256Hash::from_bytes([host; 32]),
            deploys_with_cost: BTreeSet::from([DeployIdWithCost {
                id: deploy_id,
                cost: 0,
            }]),
            pre_state_hash: Blake2b256Hash::from_bytes([0u8; 32]),
            post_state_hash: Blake2b256Hash::from_bytes([0u8; 32]),
            event_log_index: EventLogIndex::empty(),
            state_changes: StateChange::empty(),
            cost_moves: BTreeMap::new(),
            executor: String::new(),
            native_effects: if effects {
                vec![NativeStoreAction::Put {
                    prefix: rchain_rspace::native_store::PREFIX_POS,
                    key: Blake2b256Hash::from_bytes([host; 32]),
                    value: vec![1],
                }]
            } else {
                Vec::new()
            },
            first_deploy_ordinal: 0,
            native_ordinals: BTreeMap::new(),
        })
    }

    /// **The RC-2 duplicate.** The same user deploy id is in a kept chain and a rejected chain; the
    /// merge kept a copy, so the rejection is a dedup, not a lost write. The floor must not fire.
    #[test]
    fn a_duplicate_rejection_is_not_a_loss() {
        let kept = BTreeSet::from([chain_with(1, vec![7], true)]);
        let rejected = BTreeSet::from([chain_with(2, vec![7], true)]);
        assert!(rejected_user_loss_hosts(&rejected, &kept).is_empty());
    }

    /// The negative half: a unique user deploy that is not in the kept set and carries an effect is
    /// a genuine loss; the floor's input must name its host.
    #[test]
    fn a_unique_user_rejection_is_a_loss() {
        let kept = BTreeSet::from([chain_with(1, vec![7], true)]);
        let rejected = BTreeSet::from([chain_with(2, vec![8], true)]);
        assert_eq!(
            rejected_user_loss_hosts(&rejected, &kept),
            BTreeSet::from([BlockHash::new([2; 32])])
        );
    }

    /// The autopropose dummy: a rejected effect-free deploy cannot lose a write.
    #[test]
    fn an_effect_free_rejection_is_not_a_loss() {
        let kept = BTreeSet::from([chain_with(1, vec![7], true)]);
        let rejected = BTreeSet::from([chain_with(2, vec![9], false)]);
        assert!(rejected_user_loss_hosts(&rejected, &kept).is_empty());
    }

    /// A system chain (33-byte `blockHash ++ prefix`) is not a user deploy (C344).
    #[test]
    fn a_system_rejection_is_not_a_loss() {
        let kept = BTreeSet::from([chain_with(1, vec![7], true)]);
        let mut system_id = vec![2u8; 32];
        system_id.push(2);
        let rejected = BTreeSet::from([chain_with(2, system_id, true)]);
        assert!(rejected_user_loss_hosts(&rejected, &kept).is_empty());
    }
}
