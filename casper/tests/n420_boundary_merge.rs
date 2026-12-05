//! **#420's discriminator, on the deployed revision `71c6a513d`**: does a merge of a boundary
//! round — three empty blocks and one carrying a deploy, all four running `CloseBlock` — reproduce a
//! state that is a function of its parents?
//!
//! The live evidence (issue #420) is that block 841's pre-state `baad68f4…` is none of its four
//! parents' post-states (`0572bb0a…` ×3, `2ad1ac84…`), all four parents are finalized, and the parent
//! state `dfff86d2…` and all four post-states carry `Root.keys` that the child state does not.
//!
//! The #280 record (`spec/audit/evidence/n280-merge-loses-a-write-results.md`, C248) says the one
//! boundary shape its fix does **not** reach is exactly this fixture: "a boundary that carried a
//! deploy against its empty siblings, which needs an epoch-running fixture". This test is that
//! fixture, built out of the runtime's own `compute_state` and the production merge entry point.
//!
//! **What this asserts, and what it deliberately does not.** It asserts the composition property a
//! child state owes its parents and its base: the merged state carries a user cell that was in the
//! base state, and the merge reports its boundary rejections. It does not assert that the live
//! `Root` loss is reproduced — a simple tuple-space cell is not the r-cash contract's linear
//! `rootState` RMW. A red assertion here is the defect; a green one narrows it to the contract layer,
//! which is the next fixture.

mod common;

use std::collections::BTreeMap;
use std::collections::BTreeSet;

use rchain_casper::merging::{
    BlockIndex, ChainRejectionReason, ChainVerdict, MergeScope, RejectionsMap,
};
use rchain_casper::runtime_manager::RuntimeManager;
use rchain_casper::system_deploy::SystemDeploy;
use rchain_crypto::hash::blake2b256_hash::Blake2b256Hash;
use rchain_crypto::hash::blake2b512_random::Blake2b512Random;
use rchain_crypto::public_key::PublicKey;
use rchain_models::block::state_hash::StateHash;
use rchain_models::block_hash::BlockHash;
use rchain_models::casper::protocol::casper_message::{DeployData, SignedDeployData};
use rchain_models::validator::Validator;
use rchain_rholang::merging::SidecarRecord;
use rchain_rholang::native_state::{pos_liveness_anchor_key, NativeSystemState, PosParams};
use rchain_rholang::scheduler::EffectMode;
use rchain_rholang::system_processes::BlockData;
use rchain_rholang::util::rev_address::RevAddress;
use rchain_rspace::merger::event_log_index::NumberChannelsDiff;
use rchain_shared::refined::NonNegI64;

use common::build_runtime_manager_with_mode;

/// The deployer: `[1u8; 65]` parses as a valid uncompressed secp256k1 point, which `pre_charge`
/// requires.
const DEPLOYER: [u8; 65] = [1u8; 65];
/// The four boundary producers. Distinct senders are what make the four blocks four blocks; each is
/// also the executor `pay_executor` pays.
const VALIDATORS: [[u8; 65]; 4] = [[3u8; 65], [4u8; 65], [5u8; 65], [6u8; 65]];
/// The boundary round. `epoch_length = 10`, so 840 is the live boundary and 10 is the fixture's.
const BOUNDARY: i64 = 10;

/// Drain every value on `@"s"` — the count a contract peek cannot give.
const DRAIN: &str = r#"new drain in {
    contract drain(@unit) = { for (@x <- @"s") { @"out"!(x) | drain!(Nil) } }
    | drain!(Nil)
}"#;

fn fixed_rand() -> Blake2b512Random {
    Blake2b512Random::from_init(&[0u8; 32])
}

fn deploy(sig: u8, term: &str) -> SignedDeployData {
    SignedDeployData {
        data: DeployData {
            attachments: Vec::new(),
            term: term.to_string(),
            timestamp: 0,
            phlo_price: 1,
            phlo_limit: 90_000,
            valid_after_block_number: 0,
            shard_id: "root".to_string(),
        },
        deployer: DEPLOYER.to_vec(),
        sig: vec![sig; 65],
        sig_algorithm: "secp256k1".to_string(),
    }
}

/// The state a block starts from: a funded deployer (so `pre_charge` passes).
async fn seed(rm: &RuntimeManager) -> Blake2b256Hash {
    let native = NativeSystemState::new(rm.runtime().native_store());
    let pk = PublicKey::new(DEPLOYER.to_vec());
    let addr = RevAddress::from_public_key(&pk)
        .expect("the test key is a valid address")
        .to_base58();
    native.set_vault_balance(
        &addr,
        NonNegI64::try_from(1_000_000_000).expect("a test balance"),
    );
    native.set_trusted(&BTreeSet::from([Validator::new(DEPLOYER)]));
    rm.runtime()
        .create_checkpoint()
        .await
        .expect("seeding checkpoint")
        .root
}

struct Played {
    hash: BlockHash,
    post: Blake2b256Hash,
    index: BlockIndex,
}

/// Play one block through the proposer's own entry point and build the index the merge reads from
/// what the run recorded — the same construction as
/// `deploy_native_write.rs::a_merged_block_reproduces_its_own_post_state`.
async fn play(
    rm: &RuntimeManager,
    hash_byte: u8,
    sender: [u8; 65],
    pre: Blake2b256Hash,
    term: Option<&str>,
    system: &[SystemDeploy],
) -> Played {
    let block_data = BlockData {
        block_number: rchain_shared::refined::BlockHeight::try_from(BOUNDARY).expect("boundary"),
        sender: PublicKey::new(sender.to_vec()),
        seq_num: rchain_shared::refined::SeqNum::try_from(0).expect("seq"),
        timestamp: 0,
    };
    let terms: Vec<SignedDeployData> = term.map(|t| deploy(0xAA, t)).into_iter().collect();
    let (post, user, sys_results) = rm
        .compute_state(&pre, &terms, system, &fixed_rand(), block_data, &pre)
        .await
        .expect("compute_state");

    let usr: Vec<_> = user.iter().map(|u| u.deploy.clone()).collect();
    let sys: Vec<_> = sys_results.iter().map(|s| s.deploy.clone()).collect();
    let mergeable: Vec<NumberChannelsDiff> = user
        .iter()
        .map(|u| u.mergeable.clone())
        .chain(sys_results.iter().map(|s| s.mergeable.clone()))
        .collect();
    let sidecar = match rm
        .load_native_changes(post.as_bytes(), sender.as_ref(), 0)
        .await
        .expect("sidecar read")
        .expect("the block's sidecar")
    {
        SidecarRecord::Attributed(e) => e,
        other => panic!("a played block's sidecar must be attributed; got {other:?}"),
    };
    let executor = RevAddress::from_public_key(&PublicKey::new(sender.to_vec()))
        .expect("executor")
        .to_base58();
    let index = BlockIndex::apply(
        BlockHash::new([hash_byte; 32]),
        &usr,
        &sys,
        pre,
        post,
        rm.get_history_repo(),
        &mergeable,
        sidecar,
        executor,
    )
    .await
    .expect("block index");

    Played {
        hash: BlockHash::new([hash_byte; 32]),
        post,
        index,
    }
}

fn reply_has(reply: &rchain_casper::runtime_manager::CapturedReply, token: &str) -> bool {
    format!("{:?}", reply.data).contains(token)
}

/// Merge one block as the whole final scope, reading the caller's rejection map.
async fn merge_final_scope(
    rm: &RuntimeManager,
    base: Blake2b256Hash,
    block: &Played,
    rejections: &RejectionsMap,
) -> rchain_casper::merging::MergeOutcome {
    let indexes: BTreeMap<BlockHash, std::sync::Arc<BlockIndex>> =
        BTreeMap::from([(block.hash, std::sync::Arc::new(block.index.clone()))]);
    let lookup = move |h: BlockHash| {
        let found = indexes.get(&h).cloned();
        async move { found.ok_or_else(|| format!("no index for {h:?}")) }
    };
    let scope = MergeScope {
        fork_blocks: BTreeSet::new(),
        final_scope: BTreeSet::from([block.hash]),
        conflict_scope: BTreeSet::new(),
        ancestry: BTreeMap::new(),
    };
    MergeScope::merge(
        &scope,
        base,
        rejections,
        rm.get_history_repo(),
        &lookup,
        |_| 0,
    )
    .await
    .expect("the finalised block merges")
}

/// Merge one block onto its pre-state — the single-block scope the round-trip property is about.
async fn merge_single_block(
    rm: &RuntimeManager,
    base: Blake2b256Hash,
    block: &Played,
) -> rchain_casper::merging::MergeOutcome {
    let indexes: BTreeMap<BlockHash, std::sync::Arc<BlockIndex>> =
        BTreeMap::from([(block.hash, std::sync::Arc::new(block.index.clone()))]);
    let lookup = move |h: BlockHash| {
        let found = indexes.get(&h).cloned();
        async move { found.ok_or_else(|| format!("no index for {h:?}")) }
    };
    let scope = MergeScope {
        fork_blocks: BTreeSet::new(),
        final_scope: BTreeSet::new(),
        conflict_scope: BTreeSet::from([block.hash]),
        ancestry: BTreeMap::new(),
    };
    MergeScope::merge(
        &scope,
        base,
        &RejectionsMap::new(),
        rm.get_history_repo(),
        &lookup,
        |_| 0,
    )
    .await
    .expect("the single-block merge")
}

/// **The falsifier.** A pre-boundary block writes `@"c"!("kept")`; the boundary round has four
/// blocks on that same pre-state, three empty and one carrying `@"d"!("new")`, all running
/// `CloseBlock`; the merge of the four is the child's pre-state. The child must contain `@"c"`.
#[tokio::test]
async fn a_boundary_round_merge_keeps_the_base_states_user_write() {
    let rm = build_runtime_manager_with_mode(EffectMode::Sequential).await;
    let start = seed(&rm).await;

    // The pre-boundary write. No system deploy: this is an ordinary block, not a boundary.
    let pre = play(
        &rm,
        0x11,
        VALIDATORS[0],
        start,
        Some(r#"@"c"!("kept")"#),
        &[],
    )
    .await;
    let kept = rm
        .play_exploratory_deploy(
            r#"for (@x <<- @"c") { @"out"!(x) }"#,
            &StateHash::new(*pre.post.as_bytes()),
        )
        .await
        .expect("the control read runs");
    assert!(
        reply_has(&kept, "kept"),
        "control: the pre-state carries the cell the boundary merge must preserve"
    );

    // The boundary round: three empty siblings and one carrying a deploy, all on `pre.post`.
    let mut blocks = Vec::new();
    for (i, sender) in VALIDATORS.iter().enumerate() {
        let term = (i == 3).then_some(r#"@"d"!("new")"#);
        let close = SystemDeploy::close_block(
            BOUNDARY,
            pre.post,
            BTreeMap::new(),
            fixed_rand().split_byte(9),
        );
        blocks.push(play(&rm, 0x20 + i as u8, *sender, pre.post, term, &[close]).await);
    }

    let indexes: BTreeMap<BlockHash, std::sync::Arc<BlockIndex>> = blocks
        .iter()
        .map(|b| (b.hash, std::sync::Arc::new(b.index.clone())))
        .collect();
    let lookup = move |h: BlockHash| {
        let found = indexes.get(&h).cloned();
        async move { found.ok_or_else(|| format!("no index for {h:?}")) }
    };
    let scope = MergeScope {
        fork_blocks: BTreeSet::new(),
        final_scope: BTreeSet::new(),
        conflict_scope: blocks.iter().map(|b| b.hash).collect(),
        ancestry: BTreeMap::new(),
    };
    let outcome = MergeScope::merge(
        &scope,
        pre.post,
        &RejectionsMap::new(),
        rm.get_history_repo(),
        &lookup,
        |_| 0,
    )
    .await
    .expect("the boundary round merges");

    let merged = rm
        .play_exploratory_deploy(
            r#"for (@x <<- @"c") { @"out"!(x) }"#,
            &StateHash::new(*outcome.state.as_bytes()),
        )
        .await
        .expect("the merged-state read runs");
    let merged_new = rm
        .play_exploratory_deploy(
            r#"for (@x <<- @"d") { @"out"!(x) }"#,
            &StateHash::new(*outcome.state.as_bytes()),
        )
        .await
        .expect("the merged-state read runs");

    // **The base-state property**: the datum every parent executed on must survive the merge.
    assert!(
        reply_has(&merged, "kept"),
        "the boundary merge lost a user write that was in the base state every parent executed on"
    );

    // **The merge accounting, not the block-level `rejectedDeploys` field** — the distinction
    // Aria drew: the field is the conflict-scope set, not the final-scope ledger. The conflict scope
    // is four blocks; the deploy block contributes a user chain and a system chain, so the chain
    // count is at least four.
    let kept_new = reply_has(&merged_new, "new");
    let r = &outcome.report;
    println!(
        "merge: equals_parent={:?} deploy_write_present={kept_new} \
         conflict/kept/rejected={}/{}/{} final_scope_rejected={} rejections_without_conflict={} \
         unapplied_kept_writes={} dropped_native_slots={}",
        blocks.iter().position(|b| b.post == outcome.state),
        r.conflict_chains,
        r.kept_chains,
        r.rejected_chains,
        r.final_scope_rejected_chains,
        r.rejections_without_a_conflict.len(),
        r.unapplied_kept_writes.len(),
        r.dropped_native_slots.len(),
    );
    assert_eq!(
        r.kept_chains + r.rejected_chains,
        r.conflict_chains,
        "every conflict-scope chain is either kept or rejected"
    );
    assert!(
        r.conflict_chains >= 4,
        "four blocks contribute at least one chain each"
    );
    assert_eq!(
        r.final_scope_rejected_chains, 0,
        "the fixture puts all four blocks in the conflict scope; the final-scope ledger is the control"
    );
    assert!(
        r.rejections_without_a_conflict.is_empty(),
        "{:?}",
        r.rejections_without_a_conflict
    );
    assert!(
        r.unapplied_kept_writes.is_empty(),
        "{:?}",
        r.unapplied_kept_writes
    );
    // **I2's tuple-space half (M5-06)** on the boundary fixture: every kept chain's datum/kont
    // channel and entry survives the combine. This is where the incident's lost write lived.
    assert!(
        r.unapplied_kept_datums.is_empty(),
        "kept datum channels absent from the combined change: {:?}",
        r.unapplied_kept_datums
    );
    assert!(
        r.unapplied_kept_konts.is_empty(),
        "kept continuation channels absent from the combined change: {:?}",
        r.unapplied_kept_konts
    );
    // **M5-04:** a final-scope rejection names the deploy it carried, not only the chain count.
    if r.final_scope_rejected_chains > 0 {
        assert!(
            !r.final_scope_rejected_deploys.is_empty(),
            "{} final-scope rejected chain(s) named no deploys",
            r.final_scope_rejected_chains
        );
    }
    if !kept_new {
        assert!(
            r.rejected_chains > 0,
            "the deploy block's write is absent and the report names no rejection"
        );
    }
}

/// **C344, at the merge boundary.** A finalised close chain is a system deploy, not a rejected user
/// deploy. The retained devnet log names the liveness-anchor slot (`04/688c6e…`) among the native
/// slots that "went unwritten" on merges whose final scope rejected chains named by 33-byte
/// `blockHash ++ 02` ids. This test arms the liveness prelude and plays a boundary block that writes
/// the anchor, then feeds the merge a rejection map still naming that close chain (the pre-fix
/// derivation shape). The assertion is the merge's **decision**: the system chain is accepted, so it
/// cannot be a reason for a later conflict-scope close chain to be rejected. (The final scope is the
/// base state by design; the end-to-end survival is the devnet drill's assertion.)
#[tokio::test]
async fn a_final_scope_system_deploy_chain_is_not_rejected() {
    use rchain_rspace::native_store::InMemNativeStore;

    let rm = build_runtime_manager_with_mode(EffectMode::Sequential).await;
    let native = NativeSystemState::new(rm.runtime().native_store());
    let pk = PublicKey::new(DEPLOYER.to_vec());
    let addr = RevAddress::from_public_key(&pk)
        .expect("the test key is a valid address")
        .to_base58();
    native.set_vault_balance(
        &addr,
        NonNegI64::try_from(1_000_000_000).expect("a test balance"),
    );
    native.set_trusted(&BTreeSet::from([Validator::new(DEPLOYER)]));
    let params = PosParams {
        epoch_length: BOUNDARY,
        quarantine_length: 60,
        liveness_absence_threshold: 1,
        liveness_jail_after_boundaries: 2,
        liveness_jail_epochs: 10,
        liveness_vote_window: 6,
        liveness_slash_severity: 1,
        ..Default::default()
    };
    native.set_params(&params);
    let bonds: BTreeMap<Validator, NonNegI64> = VALIDATORS
        .iter()
        .map(|v| (Validator::new(*v), NonNegI64::try_from(100).expect("stake")))
        .collect();
    native.set_bonds(&bonds);
    native.set_active(&bonds);
    let start = rm
        .runtime()
        .create_checkpoint()
        .await
        .expect("seeding checkpoint")
        .root;

    let participation: BTreeMap<Validator, rchain_shared::refined::BlockHeight> = VALIDATORS
        .iter()
        .map(|v| {
            (
                Validator::new(*v),
                rchain_shared::refined::BlockHeight::try_from(1).expect("height"),
            )
        })
        .collect();
    let close =
        SystemDeploy::close_block(BOUNDARY, start, participation, fixed_rand().split_byte(9));
    let block = play(&rm, 0x41, VALIDATORS[0], start, None, &[close]).await;

    let at_post = NativeSystemState::new(std::sync::Arc::new(InMemNativeStore::new(
        rm.get_history_repo().get_native_reader(block.post).await,
    )));
    assert!(
        at_post.liveness_anchor().await.expect("anchor read").is_some(),
        "control: the boundary block's own post-state must carry the anchor the merge is asked to keep"
    );

    // The pre-fix derivation's shape: a finaliser's `rejected_deploys` names the close chain by its
    // 33-byte system id. The merge must refuse to reject a system-deploy chain even when handed one.
    let mut close_id = block.hash.as_bytes().to_vec();
    close_id.push(2);
    let rejections: RejectionsMap = BTreeMap::from([(block.hash, BTreeSet::from([close_id]))]);
    let indexes: BTreeMap<BlockHash, std::sync::Arc<BlockIndex>> =
        BTreeMap::from([(block.hash, std::sync::Arc::new(block.index.clone()))]);
    let lookup = move |h: BlockHash| {
        let found = indexes.get(&h).cloned();
        async move { found.ok_or_else(|| format!("no index for {h:?}")) }
    };
    let scope = MergeScope {
        fork_blocks: BTreeSet::new(),
        final_scope: BTreeSet::from([block.hash]),
        conflict_scope: BTreeSet::new(),
        ancestry: BTreeMap::new(),
    };
    let outcome = MergeScope::merge(
        &scope,
        start,
        &rejections,
        rm.get_history_repo(),
        &lookup,
        |_| 0,
    )
    .await
    .expect("the finalised close block merges");

    assert_eq!(
        outcome.report.final_scope_rejected_chains, 0,
        "a CloseBlock system deploy is not a user deploy and must not be a final-scope rejection"
    );
    let anchor_key = pos_liveness_anchor_key();
    assert!(
        !outcome
            .report
            .dropped_native_slots
            .iter()
            .any(|(_, slot)| slot.1 == anchor_key),
        "the liveness anchor is a native slot the merge must not drop"
    );
}

/// **M5-04's user-deploy half.** The merge reads the caller's rejection map and treats absence as
/// "not rejected"; the system-deploy test beside this one is the inverse control. This is the
/// falsifier that a user deploy named in the map *is* rejected and that the report names it — the
/// producer derives that map from `block.rejected_deploys`, and the producer-side test is separate.
#[tokio::test]
async fn a_final_scope_user_deploy_named_in_the_rejection_map_is_rejected() {
    let rm = build_runtime_manager_with_mode(EffectMode::Sequential).await;
    let start = seed(&rm).await;
    let block = play(&rm, 0x42, VALIDATORS[0], start, Some(DRAIN), &[]).await;
    let id = block
        .index
        .deploy_chains
        .iter()
        .flat_map(|chain| chain.deploys_with_cost.iter())
        .map(|deploy| deploy.id.clone())
        .next()
        .expect("the block carries one user deploy");

    // Control: absence in the map is "not rejected".
    let control = merge_final_scope(&rm, start, &block, &RejectionsMap::new()).await;
    assert_eq!(
        control.report.final_scope_rejected_chains, 0,
        "the control block is finalised and nothing names it"
    );
    assert!(control.report.final_scope_rejected_deploys.is_empty());

    // Falsifier: the same chain, named by the map, is a final-scope rejection.
    let rejections: RejectionsMap = BTreeMap::from([(block.hash, BTreeSet::from([id.clone()]))]);
    let outcome = merge_final_scope(&rm, start, &block, &rejections).await;
    assert_eq!(
        outcome.report.final_scope_rejected_chains, 1,
        "a user id in the rejection map must name the chain it rode on"
    );
    assert_eq!(
        outcome.report.final_scope_rejected_deploys,
        vec![id.clone()],
        "the report names the deploy, not only the chain"
    );

    // **M5-03, the final-scope path.** The per-chain ledger classifies the chain `finalRejected`
    // with the finalisation decision as its reason — the same priority as the Lean `classify`.
    let final_rejected: Vec<_> = outcome
        .report
        .per_chain_fates
        .iter()
        .filter(|fate| fate.verdict == ChainVerdict::FinalRejected)
        .collect();
    assert_eq!(
        final_rejected.len(),
        outcome.report.final_scope_rejected_chains,
        "every final-scope rejected chain needs one finalRejected fate"
    );
    assert_eq!(
        final_rejected[0].reason,
        Some(ChainRejectionReason::FinalScopeDecision)
    );
    assert!(
        final_rejected[0].deploy_ids.contains(&id),
        "the fate names the deploy the decision rejected"
    );
}

/// **M5-06's independent readback.** `kept_effect_coverage` compares the per-chain changes to the
/// combined change — the same fold that builds the state — so it cannot see a trie application that
/// drops a channel. This test merges one deploy block and re-opens the **produced state**, asserting
/// every kept datum the chain names is actually readable from its channel. The untouched-channel
/// control keeps the read from being vacuous.
#[tokio::test]
async fn kept_effects_are_readable_from_the_produced_state() {
    let rm = build_runtime_manager_with_mode(EffectMode::Sequential).await;
    let start = seed(&rm).await;
    let block = play(&rm, 0x43, VALIDATORS[0], start, Some(r#"@"s"!(1)"#), &[]).await;
    let chain = block
        .index
        .deploy_chains
        .first()
        .expect("the block carries one chain");
    let expected: Vec<(Blake2b256Hash, Vec<Vec<u8>>)> = chain
        .state_changes
        .datums_changes
        .iter()
        .filter(|(_, diff)| !diff.added.is_empty())
        .map(|(channel, diff)| (*channel, diff.added.clone()))
        .collect();
    assert!(
        !expected.is_empty(),
        "control: the deploy writes at least one datum, or the readback is vacuous"
    );

    let outcome = merge_single_block(&rm, start, &block).await;
    assert!(
        outcome.report.unapplied_kept_datums.is_empty(),
        "{:?}",
        outcome.report.unapplied_kept_datums
    );
    let reader = rm
        .get_history_repo()
        .get_history_reader(outcome.state)
        .await
        .reader_binary();
    for (channel, added) in expected {
        let data = reader.get_data(channel).await.expect("a readable channel");
        let raw: BTreeSet<Vec<u8>> = data.into_iter().map(|datum| datum.raw).collect();
        for payload in added {
            assert!(
                raw.contains(&payload),
                "a kept datum is absent from the state the merge produced"
            );
        }
    }
    let untouched = Blake2b256Hash::from_byte_array(&[0xEE; 32]);
    assert!(
        reader
            .get_data(untouched)
            .await
            .expect("a readable channel")
            .is_empty(),
        "control: a channel the block never wrote stays empty"
    );
}

/// The same readback principle on a deploy that writes **two** channels. The expectation is
/// derived from the produced chain in both tests, so neither is tied to one deploy id or one
/// channel name; the second shape is what rules out a readback that only happens to work when a
/// merge touches a single datum.
#[tokio::test]
async fn kept_effects_are_readable_for_a_two_channel_deploy() {
    let rm = build_runtime_manager_with_mode(EffectMode::Sequential).await;
    let start = seed(&rm).await;
    let block = play(
        &rm,
        0x44,
        VALIDATORS[0],
        start,
        Some(r#"@"left"!(1) | @"right"!(2)"#),
        &[],
    )
    .await;
    let chain = block
        .index
        .deploy_chains
        .first()
        .expect("the block carries one chain");
    let expected: Vec<(Blake2b256Hash, Vec<Vec<u8>>)> = chain
        .state_changes
        .datums_changes
        .iter()
        .filter(|(_, diff)| !diff.added.is_empty())
        .map(|(channel, diff)| (*channel, diff.added.clone()))
        .collect();
    assert!(
        expected.len() >= 2,
        "control: the deploy writes at least two channels, or the shape is not exercised"
    );

    let outcome = merge_single_block(&rm, start, &block).await;
    assert!(
        outcome.report.unapplied_kept_datums.is_empty(),
        "{:?}",
        outcome.report.unapplied_kept_datums
    );
    let reader = rm
        .get_history_repo()
        .get_history_reader(outcome.state)
        .await
        .reader_binary();
    for (channel, added) in expected {
        let data = reader.get_data(channel).await.expect("a readable channel");
        let raw: BTreeSet<Vec<u8>> = data.into_iter().map(|datum| datum.raw).collect();
        for payload in added {
            assert!(
                raw.contains(&payload),
                "a kept datum is absent from the state the merge produced"
            );
        }
    }
}

/// **Does a deploy's three parallel register-shaped RMWs serialize under the deployed scheduler?**
///
/// The live `kernel` deploy (block 825) issues three `Root.register` calls in parallel, each a
/// `for (@s <- rootState) { rootState!(s.set(…)) }` consume-and-replace, and the state after that
/// block carries only one of the three keys. This runs the same shape against a plain map cell and
/// asks what the channel holds afterwards:
///
/// - **one value with all three keys** — the registers serialized; the live split is not the
///   contract's shape and the origin is elsewhere;
/// - **one value with one key** — two registers blocked and were never applied: the unchecked-reply
///   failure an installer that does not read every ack cannot see;
/// - **several values** — the channel is a bag and `keys`/`get` bind one version.
///
/// The deployed default is `dfs` (`defaults.conf: effect-scheduler = dfs`), so `Sequential` is the
/// mode that has to explain the live state; `RelaxedValidated` is the other block-path mode.
#[tokio::test]
async fn parallel_register_shaped_rmws_leave_a_countable_channel() {
    for mode in [EffectMode::Sequential, EffectMode::RelaxedValidated] {
        let rm = build_runtime_manager_with_mode(mode).await;
        let start = seed(&rm).await;
        let base = play(
            &rm,
            0x31,
            VALIDATORS[0],
            start,
            Some(r#"@"s"!({"a": 1})"#),
            &[],
        )
        .await;
        let rw = play(
            &rm,
            0x32,
            VALIDATORS[1],
            base.post,
            Some(
                r#"for (@m <- @"s") { @"s"!(m.set("b", 2)) } |
                   for (@m <- @"s") { @"s"!(m.set("c", 3)) } |
                   for (@m <- @"s") { @"s"!(m.set("d", 4)) }"#,
            ),
            &[],
        )
        .await;
        let drain = rm
            .play_exploratory_deploy(
                r#"new drain in {
                     contract drain(@unit) = { for (@x <- @"s") { @"out"!(x) | drain!(Nil) } }
                     | drain!(Nil)
                   }"#,
                &StateHash::new(*rw.post.as_bytes()),
            )
            .await
            .expect("the drain runs");
        println!(
            "parallel-RMW mode={mode:?} values={} data={:?}",
            drain.data.len(),
            format!("{:?}", drain.data)
        );
        assert!(
            !drain.data.is_empty(),
            "the drain found no value on the channel ({mode:?})"
        );
    }
}

/// **The minimal root cause, now the regression.** A block whose deploy does a linear
/// consume-and-replace on a channel (`for (@x <- @"s") { @"s"!("b") }`) commits **one** value on
/// `@"s"`. Before the fix, merging that block onto its pre-state — a single-block merge, no boundary,
/// no siblings — duplicated the produced value: the merged state had **two** copies of `"b"` and
/// equalled neither parent. That is the mechanism behind #420's Root key sets: the Root contract is
/// exactly this shape, so after any merge its state cell was a two-value bag, and `keys`/`get`
/// (persistent peeks) bound one of the two. The fix diffs each affected channel once; this test was
/// red on `71c6a513d` and is the regression now.
///
/// The existing round-trip guard (`a_merged_block_reproduces_its_own_post_state`) uses a **native**
/// write (`trust`), so it cannot see this. This is the tuple-space counterpart.
#[tokio::test]
async fn merging_a_tuple_space_rmw_block_duplicates_its_produce() {
    let rm = build_runtime_manager_with_mode(EffectMode::Sequential).await;
    let start = seed(&rm).await;
    let base = play(&rm, 0x71, VALIDATORS[0], start, Some(r#"@"s"!("a")"#), &[]).await;
    let rw = play(
        &rm,
        0x72,
        VALIDATORS[1],
        base.post,
        Some(r#"for (@x <- @"s") { @"s"!("b") }"#),
        &[],
    )
    .await;

    let base_count = rm
        .play_exploratory_deploy(DRAIN, &StateHash::new(*base.post.as_bytes()))
        .await
        .expect("drain the base")
        .data
        .len();
    let block_count = rm
        .play_exploratory_deploy(DRAIN, &StateHash::new(*rw.post.as_bytes()))
        .await
        .expect("drain the block")
        .data
        .len();

    let indexes: BTreeMap<BlockHash, std::sync::Arc<BlockIndex>> =
        BTreeMap::from([(rw.hash, std::sync::Arc::new(rw.index.clone()))]);
    let lookup = move |h: BlockHash| {
        let found = indexes.get(&h).cloned();
        async move { found.ok_or_else(|| format!("no index for {h:?}")) }
    };
    let scope = MergeScope {
        fork_blocks: BTreeSet::new(),
        final_scope: BTreeSet::new(),
        conflict_scope: BTreeSet::from([rw.hash]),
        ancestry: BTreeMap::new(),
    };
    let outcome = MergeScope::merge(
        &scope,
        base.post,
        &RejectionsMap::new(),
        rm.get_history_repo(),
        &lookup,
        |_| 0,
    )
    .await
    .expect("the single-block merge");
    let merged_reply = rm
        .play_exploratory_deploy(DRAIN, &StateHash::new(*outcome.state.as_bytes()))
        .await
        .expect("drain the merged state");
    let merged_count = merged_reply.data.len();

    use rchain_rspace::merger::event_log_merging_logic::produces_affected;
    for chain in &rw.index.deploy_chains {
        let idx = &chain.event_log_index;
        let affected = produces_affected(idx);
        println!(
            "produce sets: linear={:?} consumed={:?} affected={:?}",
            idx.produces_linear
                .iter()
                .map(|p| (p.channels_hash.to_hex(), p.hash.to_hex(), p.persistent))
                .collect::<Vec<_>>(),
            idx.produces_consumed
                .iter()
                .map(|p| (p.channels_hash.to_hex(), p.hash.to_hex(), p.persistent))
                .collect::<Vec<_>>(),
            affected
                .iter()
                .map(|p| (p.channels_hash.to_hex(), p.hash.to_hex(), p.persistent))
                .collect::<Vec<_>>(),
        );
    }
    println!(
        "base values={base_count} block post values={block_count} merged values={merged_count} \
         merged_equals_block_post={} data={:?}",
        outcome.state == rw.post,
        format!("{:?}", merged_reply.data)
    );
    assert_eq!(base_count, 1, "the base block leaves one value");
    assert_eq!(block_count, 1, "the block's own post leaves one value");
    assert_eq!(
        merged_count, 1,
        "the merge duplicated the block's produced value: the block committed one value on `@\"s\"` \
         and the merge produced {merged_count}"
    );
}

/// **M5 `accepted_effects_preserved`, sequential arm.** One consume-and-replace block, merged onto
/// its pre-state, must reproduce the block's own post-state: one value carrying the replaced map.
#[tokio::test]
async fn accepted_effects_preserved_across_a_sequential_hot_cell_merge() {
    let rm = build_runtime_manager_with_mode(EffectMode::Sequential).await;
    let start = seed(&rm).await;
    let base = play(
        &rm,
        0x81,
        VALIDATORS[0],
        start,
        Some(r#"@"s"!({"a": 1})"#),
        &[],
    )
    .await;
    let rw = play(
        &rm,
        0x82,
        VALIDATORS[1],
        base.post,
        Some(r#"for (@m <- @"s") { @"s"!(m.set("b", 2)) }"#),
        &[],
    )
    .await;

    let block_reply = rm
        .play_exploratory_deploy(DRAIN, &StateHash::new(*rw.post.as_bytes()))
        .await
        .expect("drain the block");
    assert_eq!(
        block_reply.data.len(),
        1,
        "control: the block's own post carries one value"
    );

    let outcome = merge_single_block(&rm, base.post, &rw).await;
    let merged_reply = rm
        .play_exploratory_deploy(DRAIN, &StateHash::new(*outcome.state.as_bytes()))
        .await
        .expect("drain the merged state");
    println!(
        "sequential hot cell: equals_block_post={} merged_values={}",
        outcome.state == rw.post,
        merged_reply.data.len()
    );
    assert_eq!(
        outcome.state, rw.post,
        "the merge did not reproduce the block's own post-state"
    );
    assert_eq!(
        merged_reply.data, block_reply.data,
        "the merged hot cell lost or duplicated the accepted effect"
    );
    let debug = format!("{:?}", merged_reply.data);
    assert!(
        debug.contains("\"a\"") && debug.contains("\"b\""),
        "the replaced map must carry both keys: {debug}"
    );
}

/// **M5 `accepted_effects_preserved`, parallel arm.** Three register-shaped RMWs in one block
/// serialize to one map; merging that block must preserve that same single value. The existing
/// control probes both scheduler modes; the deployed default (`dfs`) is the one used here.
#[tokio::test]
async fn accepted_effects_preserved_across_parallel_register_rmws_merge() {
    let rm = build_runtime_manager_with_mode(EffectMode::Sequential).await;
    let start = seed(&rm).await;
    let base = play(
        &rm,
        0x83,
        VALIDATORS[2],
        start,
        Some(r#"@"s"!({"a": 1})"#),
        &[],
    )
    .await;
    let rw = play(
        &rm,
        0x84,
        VALIDATORS[3],
        base.post,
        Some(
            r#"for (@m <- @"s") { @"s"!(m.set("b", 2)) } |
               for (@m <- @"s") { @"s"!(m.set("c", 3)) } |
               for (@m <- @"s") { @"s"!(m.set("d", 4)) }"#,
        ),
        &[],
    )
    .await;

    let block_reply = rm
        .play_exploratory_deploy(DRAIN, &StateHash::new(*rw.post.as_bytes()))
        .await
        .expect("drain the block");
    assert_eq!(
        block_reply.data.len(),
        1,
        "control: the three registers serialize to one value in the block"
    );

    let outcome = merge_single_block(&rm, base.post, &rw).await;
    let merged_reply = rm
        .play_exploratory_deploy(DRAIN, &StateHash::new(*outcome.state.as_bytes()))
        .await
        .expect("drain the merged state");
    println!(
        "parallel hot cell: equals_block_post={} merged_values={}",
        outcome.state == rw.post,
        merged_reply.data.len()
    );
    assert_eq!(
        outcome.state, rw.post,
        "the merge did not reproduce the block's own post-state"
    );
    assert_eq!(
        merged_reply.data.len(),
        1,
        "the merge duplicated or dropped the accepted value"
    );
    assert_eq!(
        merged_reply.data, block_reply.data,
        "the merged hot cell differs from the block's own"
    );
    let debug = format!("{:?}", merged_reply.data);
    for key in ["a", "b", "c", "d"] {
        assert!(
            debug.contains(&format!("\"{key}\"")),
            "the accepted map must carry `{key}`: {debug}"
        );
    }
}

/// **Register-then-read across a burst** — #420's second investigation, reproduced as a falsifier.
///
/// The live install registered several Root keys, returned `true` for each, and some entries were
/// later absent. The question is whether a write is stable under the work that follows it: a block
/// writes a tuple of registered values, one hundred further blocks are computed from the same base
/// (each a real `compute_state`, not a read), and the write is read again **at the same post-state**.
/// Every read returns exactly the written tuple, and the base pre-state — the negative control — does
/// not carry it. A read that changes under unrelated work is the class this pins.
#[tokio::test]
async fn registered_values_survive_a_burst_and_read_the_same() {
    let rm = build_runtime_manager_with_mode(EffectMode::Sequential).await;
    let start = seed(&rm).await;
    let registration =
        r#"@"reg"!(("alpha","beta","gamma","delta","epsilon","zeta","eta","theta"))"#;
    let write = play(&rm, 0x31, VALIDATORS[0], start, Some(registration), &[]).await;
    let read = r#"for (@x <- @"reg") { @"out"!(x) }"#;

    let first = rm
        .play_exploratory_deploy(read, &StateHash::new(*write.post.as_bytes()))
        .await
        .expect("the read at the post-state")
        .data;
    let first_debug = format!("{first:?}");
    for key in ["alpha", "theta"] {
        assert!(
            first_debug.contains(&format!("\"{key}\"")),
            "the registration is visible at the post-state: {first_debug}"
        );
    }

    // The burst: one hundred blocks computed from the same base. Each is a real play of the runtime,
    // so the write is read after unrelated state work rather than from a still runtime.
    for i in 0..100u8 {
        let block = play(
            &rm,
            0x80 + i,
            VALIDATORS[usize::from(i % 4)],
            start,
            Some(r#"@"burst"!(1)"#),
            &[],
        )
        .await;
        assert_ne!(
            block.post, start,
            "the burst block must compute a new state"
        );
    }

    let again = rm
        .play_exploratory_deploy(read, &StateHash::new(*write.post.as_bytes()))
        .await
        .expect("the read after the burst")
        .data;
    assert_eq!(
        format!("{again:?}"),
        first_debug,
        "the registration reads the same after the burst"
    );

    // The negative control: the base pre-state does not carry the write.
    let base = rm
        .play_exploratory_deploy(read, &StateHash::new(*start.as_bytes()))
        .await
        .expect("the read at the base")
        .data;
    assert!(
        !format!("{base:?}").contains("alpha"),
        "the base must not carry the registration: {base:?}"
    );
}

/// **M5 `accepted_effects_preserved`, sibling-vs-sibling arm (M5-05).** Two blocks from **one
/// pre-state**, each consuming and replacing the same hot cell, merged together. This is the shape
/// the sequential/parallel arms do not cover: there the block's own post-state is the expected
/// answer; here the answer is a *merge decision*, and exactly one value may survive.
#[tokio::test]
async fn sibling_hot_cell_merges_keep_one_value_and_name_a_rejection() {
    let rm = build_runtime_manager_with_mode(EffectMode::Sequential).await;
    let start = seed(&rm).await;
    let base = play(
        &rm,
        0x91,
        VALIDATORS[0],
        start,
        Some(r#"@"s"!({"a": 1})"#),
        &[],
    )
    .await;
    let left = play(
        &rm,
        0x92,
        VALIDATORS[1],
        base.post,
        Some(r#"for (@m <- @"s") { @"s"!(m.set("left", 2)) }"#),
        &[],
    )
    .await;
    let right = play(
        &rm,
        0x93,
        VALIDATORS[2],
        base.post,
        Some(r#"for (@m <- @"s") { @"s"!(m.set("right", 3)) }"#),
        &[],
    )
    .await;

    let indexes: BTreeMap<BlockHash, std::sync::Arc<BlockIndex>> = [&left, &right]
        .into_iter()
        .map(|b| (b.hash, std::sync::Arc::new(b.index.clone())))
        .collect();
    let lookup = move |h: BlockHash| {
        let found = indexes.get(&h).cloned();
        async move { found.ok_or_else(|| format!("no index for {h:?}")) }
    };
    let scope = MergeScope {
        fork_blocks: BTreeSet::new(),
        final_scope: BTreeSet::new(),
        conflict_scope: [left.hash, right.hash].into_iter().collect(),
        ancestry: BTreeMap::new(),
    };
    let outcome = MergeScope::merge(
        &scope,
        base.post,
        &RejectionsMap::new(),
        rm.get_history_repo(),
        &lookup,
        |_| 0,
    )
    .await
    .expect("the sibling merge runs");

    let merged = rm
        .play_exploratory_deploy(
            r#"for (@m <<- @"s") { @"out"!(m) }"#,
            &StateHash::new(*outcome.state.as_bytes()),
        )
        .await
        .expect("the merged-state read runs")
        .data;
    assert_eq!(
        merged.len(),
        1,
        "two sibling replacements of one cell must leave exactly one value: {merged:?}"
    );

    let report = &outcome.report;
    assert_eq!(
        report.kept_chains + report.rejected_chains,
        report.conflict_chains,
        "every conflict-scope chain is either kept or rejected"
    );
    assert!(
        report.rejections_without_a_conflict.is_empty(),
        "I1: {:?}",
        report.rejections_without_a_conflict
    );
    assert!(
        report.unapplied_kept_writes.is_empty(),
        "I2 native: {:?}",
        report.unapplied_kept_writes
    );
    assert!(
        report.unapplied_kept_datums.is_empty() && report.unapplied_kept_konts.is_empty(),
        "I2 tuple space: datums={:?} konts={:?}",
        report.unapplied_kept_datums,
        report.unapplied_kept_konts
    );
    if report.rejected_chains > 0 {
        assert!(
            !outcome.rejected_hosts.is_empty(),
            "a rejected sibling must name the chain it carried"
        );
        // A duplicate, effect-free or system chain is not a user-deploy loss (Law 119/C344). The
        // lossy ledger names a user deploy only when a rejected chain is none of those.
        let non_lossy =
            report.duplicate_rejections + report.effect_free_rejections + report.system_rejections;
        if report.rejected_chains > non_lossy {
            assert!(
                !outcome.rejected_deploys.is_empty(),
                "a lossy rejected chain must name the deploy it carried"
            );
        }
    }

    // **M5-11: the report is not an input to the state.** Re-running the same merge produces the
    // same post-state hash; a report-only change must never move it. (The pinned-constant form over
    // the live 840/841 bytes belongs to the replay unit, M5-02.)
    let indexes_again: BTreeMap<BlockHash, std::sync::Arc<BlockIndex>> = [&left, &right]
        .into_iter()
        .map(|b| (b.hash, std::sync::Arc::new(b.index.clone())))
        .collect();
    let lookup_again = move |h: BlockHash| {
        let found = indexes_again.get(&h).cloned();
        async move { found.ok_or_else(|| format!("no index for {h:?}")) }
    };
    let again = MergeScope::merge(
        &scope,
        base.post,
        &RejectionsMap::new(),
        rm.get_history_repo(),
        &lookup_again,
        |_| 0,
    )
    .await
    .expect("the sibling merge re-runs");
    assert_eq!(
        again.state, outcome.state,
        "a report-only change moved the merged state hash"
    );
    assert_eq!(again.report, outcome.report, "the report is deterministic");
}

fn json_optional(value: Option<String>) -> String {
    value
        .map(|text| format!("\"{text}\""))
        .unwrap_or_else(|| "null".to_string())
}

/// **The M5 replacement criterion's per-chain ledger.** A four-parent boundary round (one
/// deploy-carrying block and three empty siblings, all running `CloseBlock`) must classify every
/// conflict-scope chain exactly once, name a structural reason for every rejection, and let the
/// accepted effect be read back from the produced checkpoint.
///
/// The check is not a report-only tautology: `per_chain_fates` is built from the same conflict and
/// final sets that decide the merge, and the kept-effect readback opens `outcome.state`, so a drop
/// in the trie application or a chain omitted from the ledger fails here.
///
/// With `M5_WITNESS_OUT` set, the test also writes the ledger as JSON for
/// `tools/check-m5-replacement.py`; `M5_SOURCE_SHA` / `M5_BINARY_SHA256` are copied when present.
#[tokio::test]
async fn per_chain_fates_are_total_and_single_counted() {
    let rm = build_runtime_manager_with_mode(EffectMode::Sequential).await;
    let start = seed(&rm).await;
    let pre = play(
        &rm,
        0x11,
        VALIDATORS[0],
        start,
        Some(r#"@"c"!("kept")"#),
        &[],
    )
    .await;

    let mut blocks = Vec::new();
    for (i, sender) in VALIDATORS.iter().enumerate() {
        let term = (i == 3).then_some(r#"@"d"!("new")"#);
        let close = SystemDeploy::close_block(
            BOUNDARY,
            pre.post,
            BTreeMap::new(),
            fixed_rand().split_byte(9),
        );
        blocks.push(play(&rm, 0x70 + i as u8, *sender, pre.post, term, &[close]).await);
    }

    let indexes: BTreeMap<BlockHash, std::sync::Arc<BlockIndex>> = blocks
        .iter()
        .map(|b| (b.hash, std::sync::Arc::new(b.index.clone())))
        .collect();
    let lookup = move |h: BlockHash| {
        let found = indexes.get(&h).cloned();
        async move { found.ok_or_else(|| format!("no index for {h:?}")) }
    };
    let scope = MergeScope {
        fork_blocks: BTreeSet::new(),
        final_scope: BTreeSet::new(),
        conflict_scope: blocks.iter().map(|b| b.hash).collect(),
        ancestry: BTreeMap::new(),
    };
    let outcome = MergeScope::merge(
        &scope,
        pre.post,
        &RejectionsMap::new(),
        rm.get_history_repo(),
        &lookup,
        |_| 0,
    )
    .await
    .expect("the boundary round merges");
    let report = &outcome.report;
    let fates = &report.per_chain_fates;

    // Exactly once: the chain identity is (host block, deploy ids), the same key the merge uses.
    let mut keys = BTreeSet::new();
    for fate in fates {
        assert!(
            keys.insert((fate.host_block, fate.deploy_ids.clone())),
            "a chain was classified more than once: {} {:?}",
            fate.host_block.to_hex(),
            fate.deploy_ids
        );
        match fate.verdict {
            ChainVerdict::Kept => assert!(
                fate.reason.is_none(),
                "a kept chain must not carry a rejection reason"
            ),
            ChainVerdict::Rejected | ChainVerdict::FinalRejected => {
                assert!(
                    fate.reason.is_some(),
                    "a rejected chain must name a structural reason"
                );
                assert_ne!(
                    fate.reason,
                    Some(ChainRejectionReason::Unexplained),
                    "an unexplained rejection is the defect M5 exists to catch"
                );
            }
        }
    }

    // Totality and the counters agree: this fixture has no final scope, so the conflict scope is
    // the whole considered set.
    assert_eq!(
        fates.len(),
        report.conflict_chains,
        "every conflict-scope chain needs exactly one fate"
    );
    let kept = fates
        .iter()
        .filter(|fate| fate.verdict == ChainVerdict::Kept)
        .count();
    let rejected = fates
        .iter()
        .filter(|fate| fate.verdict == ChainVerdict::Rejected)
        .count();
    assert_eq!(kept, report.kept_chains);
    assert_eq!(rejected, report.rejected_chains);
    assert_eq!(
        fates
            .iter()
            .filter(|fate| fate.verdict == ChainVerdict::FinalRejected)
            .count(),
        report.final_scope_rejected_chains
    );
    assert!(
        report.rejections_without_a_conflict.is_empty(),
        "I1: {:?}",
        report.rejections_without_a_conflict
    );
    assert!(
        report.unapplied_kept_writes.is_empty(),
        "I2: {:?}",
        report.unapplied_kept_writes
    );

    // The kept effect is read back from the produced state, not only counted.
    let merged = rm
        .play_exploratory_deploy(
            r#"for (@x <<- @"c") { @"out"!(x) }"#,
            &StateHash::new(*outcome.state.as_bytes()),
        )
        .await
        .expect("the merged-state read runs");
    assert!(
        reply_has(&merged, "kept"),
        "the merge lost the base-state effect it reported as kept"
    );

    if let Ok(path) = std::env::var("M5_WITNESS_OUT") {
        let rendered: Vec<String> = fates
            .iter()
            .map(|fate| {
                let ids: Vec<String> = fate
                    .deploy_ids
                    .iter()
                    .map(|id| format!("\"{}\"", rchain_shared::base16::encode(id)))
                    .collect();
                format!(
                    "{{\"host_block\":\"{}\",\"deploy_ids\":[{}],\"verdict\":\"{}\",\"reason\":{}}}",
                    fate.host_block.to_hex(),
                    ids.join(","),
                    fate.verdict.as_str(),
                    json_optional(fate.reason.map(|reason| reason.as_str().to_string()))
                )
            })
            .collect();
        let document = format!(
            concat!(
                "{{\"schema\":1,\"claim\":\"M5-replacement\",",
                "\"source_sha\":{},\"binary_sha256\":{},",
                "\"report\":{{\"conflict_chains\":{},\"kept_chains\":{},",
                "\"rejected_chains\":{},\"final_scope_rejected_chains\":{},",
                "\"rejections_without_a_conflict\":{},",
                "\"unapplied_kept_writes\":{},",
                "\"unapplied_kept_datums\":{},",
                "\"unapplied_kept_konts\":{}}},",
                "\"kept_effect_readable\":true,",
                "\"fates\":[{}]}}"
            ),
            json_optional(std::env::var("M5_SOURCE_SHA").ok()),
            json_optional(std::env::var("M5_BINARY_SHA256").ok()),
            report.conflict_chains,
            report.kept_chains,
            report.rejected_chains,
            report.final_scope_rejected_chains,
            report.rejections_without_a_conflict.len(),
            report.unapplied_kept_writes.len(),
            report.unapplied_kept_datums.len(),
            report.unapplied_kept_konts.len(),
            rendered.join(",")
        );
        std::fs::write(path, document).expect("the M5 witness ledger writes");
    }
}
