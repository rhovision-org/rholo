//! **Law 130b's block-path witness** (issue #765, PR #767).
//!
//! The unit and runtime-pair tests exercise `PreserveWaiting` directly, but
//! `JOIN_CLEANUP_INTRODUCED_IN` is `None`, so without a forced policy the block path never reaches
//! the corrected rule. This test drives one block through proposal/play (`compute_state`),
//! validation/replay (`replay_compute_state`) and reporting (`rho_reporter`), with a forced
//! `PreserveWaiting` policy on the manager and the same policy on the reporting space. The
//! control below runs the same block at a height that stays `Legacy` under the default schedule.

mod common;

use std::collections::{BTreeMap, BTreeSet};

use rchain_casper::block_random_seed::BlockRandomSeed;
use rchain_casper::genesis::contracts::Vault;
use rchain_casper::reporting::{rho_reporter, ReportingCasper};
use rchain_casper::runtime_manager::JoinCleanupPolicy;
use rchain_casper::system_deploy::SystemDeploy;
use rchain_crypto::hash::blake2b512_random::Blake2b512Random;
use rchain_crypto::public_key::PublicKey;
use rchain_models::block::state_hash::StateHash;
use rchain_models::block_hash::BlockHash;
use rchain_models::casper::protocol::casper_message::{
    BlockMessage, DeployData, ProcessedDeploy, ProcessedSystemDeploy, RholangState,
    SignedDeployData,
};
use rchain_models::sorted::SortedProc;
use rchain_models::validator::Validator;
use rchain_rholang::native_state::PosGenesis;
use rchain_rholang::reporting_runtime::create_reporting_rspace_with_cleanup;
use rchain_rholang::system_processes::BlockData;
use rchain_rholang::util::rev_address::RevAddress;
use rchain_rspace::rspace::JoinCleanupMode;
use rchain_shared::refined::{BlockHeight, NonNegI64};

fn fringe_state(seed: u8) -> rchain_crypto::hash::blake2b256_hash::Blake2b256Hash {
    rchain_crypto::hash::blake2b256_hash::Blake2b256Hash::create(&[seed])
}

fn seeded_vault() -> Vault {
    Vault {
        rev_address: RevAddress::from_public_key(&PublicKey::new(vec![0u8; 65]))
            .expect("valid rev address"),
        initial_balance: NonNegI64::try_from(1_000_000_000).unwrap(),
    }
}

fn deploy(term: &str) -> SignedDeployData {
    SignedDeployData {
        data: DeployData {
            attachments: Vec::new(),
            term: term.to_string(),
            timestamp: 0,
            phlo_price: 1,
            phlo_limit: 5_000_000,
            valid_after_block_number: 0,
            shard_id: "root".to_string(),
        },
        deployer: vec![0u8; 65],
        sig: Vec::new(),
        sig_algorithm: "secp256k1".to_string(),
    }
}

fn block_shell(height: i64) -> BlockMessage {
    BlockMessage {
        version: 1,
        shard_id: "root".to_string(),
        block_hash: BlockHash::new([0x33; 32]),
        block_number: height.try_into().expect("height"),
        sender: Validator::new([0u8; 65]),
        seq_num: 1.try_into().expect("seq 1"),
        pre_state_hash: StateHash::new([0u8; 32]),
        post_state_hash: StateHash::new([0u8; 32]),
        justifications: vec![BlockHash::new([0x44; 32])],
        bonds: BTreeMap::new(),
        rejected_deploys: BTreeSet::new(),
        rejected_blocks: BTreeSet::new(),
        rejected_senders: BTreeSet::new(),
        state: RholangState::default(),
        sig_algorithm: "secp256k1".to_string(),
        sig: Vec::new(),
        timestamp: 0,
    }
}

fn channel_par(channel: &str) -> rchain_models::ast::Par {
    rchain_models::par_ops::from_expr(rchain_models::ast::Expr::GString(channel.to_string()))
}

fn processed_user(
    results: Vec<rchain_casper::rholang::UserDeployRuntimeResult>,
) -> Vec<ProcessedDeploy> {
    results.into_iter().map(|r| r.deploy).collect()
}

fn processed_sys(
    results: Vec<rchain_casper::rholang::SystemDeployRuntimeResult>,
) -> Vec<ProcessedSystemDeploy> {
    results.into_iter().map(|r| r.deploy).collect()
}

const N765_TERM: &str = r#"new ex in {
  for (@a <<- ex) { @"jc-reader-a"!(a) } |
  for (@b <<- ex) { @"jc-reader-b"!(b) } |
  new n in { ex!(*n) }
}"#;

/// Run the #765 term as one block under `policy`. Returns whether each reader channel holds data
/// and the play/replay root agreement.
async fn run_n765_block(policy: JoinCleanupPolicy) -> (bool, bool, bool) {
    let (rm, _store) = common::build_runtime_manager_and_store_with_mode(
        rchain_rholang::scheduler::EffectMode::Sequential,
    )
    .await;
    let rm = rm.with_join_cleanup_policy(policy);
    let genesis_rand = Blake2b512Random::from_init(&[0u8; 32]);
    let (_pre, genesis_post, _) = rm
        .compute_genesis(
            &[],
            &genesis_rand,
            BlockData::empty(),
            &PosGenesis::default(),
            &[seeded_vault()],
        )
        .await
        .expect("compute_genesis");

    let mut block = block_shell(1);
    block.pre_state_hash = StateHash::new(*genesis_post.as_bytes());
    let block_rand =
        BlockRandomSeed::random_generator_from_block(&block).expect("valid block seed");
    let block_data = BlockData::from_block(&block);
    let system = SystemDeploy::close_block(1, fringe_state(1), BTreeMap::new(), block_rand.clone());
    let (post, user_results, sys_results) = rm
        .compute_state(
            &genesis_post,
            &[deploy(N765_TERM)],
            &[system],
            &block_rand,
            block_data.clone(),
            &fringe_state(1),
        )
        .await
        .expect("compute_state");
    assert!(
        user_results.iter().all(|r| r.eval_result.succeeded()),
        "the #765 deploy must succeed: {:?}",
        user_results
            .iter()
            .map(|r| r.eval_result.errors.clone())
            .collect::<Vec<_>>()
    );
    let processed_deploys = processed_user(user_results);
    let processed_sys = processed_sys(sys_results);

    let post_hash = StateHash::new(*post.as_bytes());
    let reader_a = !rm
        .get_data(&post_hash, &channel_par("jc-reader-a"))
        .await
        .expect("read jc-reader-a")
        .is_empty();
    let reader_b = !rm
        .get_data(&post_hash, &channel_par("jc-reader-b"))
        .await
        .expect("read jc-reader-b")
        .is_empty();

    let (replayed_post, _) = rm
        .replay_compute_state(
            &genesis_post,
            &processed_deploys,
            &processed_sys,
            &block_rand,
            block_data,
            &fringe_state(1),
            &BTreeMap::new(),
            true,
            &PosGenesis::default(),
            &[],
        )
        .await
        .expect("replay_compute_state");
    assert_eq!(
        post, replayed_post,
        "play and replay must reach the same post-state under {policy:?}"
    );

    block.post_state_hash = post_hash;
    block.state = RholangState {
        deploys: processed_deploys,
        system_deploys: processed_sys,
    };
    (reader_a, reader_b, true)
}

#[tokio::test]
async fn block_path_serves_both_peeks_under_preserve_waiting() {
    let (rm, store_manager) = common::build_runtime_manager_and_store_with_mode(
        rchain_rholang::scheduler::EffectMode::Sequential,
    )
    .await;
    let policy = JoinCleanupPolicy::Force(JoinCleanupMode::PreserveWaiting);
    let rm = rm.with_join_cleanup_policy(policy);
    let genesis_rand = Blake2b512Random::from_init(&[0u8; 32]);
    let (_pre, genesis_post, _) = rm
        .compute_genesis(
            &[],
            &genesis_rand,
            BlockData::empty(),
            &PosGenesis::default(),
            &[seeded_vault()],
        )
        .await
        .expect("compute_genesis");

    let mut block = block_shell(1);
    block.pre_state_hash = StateHash::new(*genesis_post.as_bytes());
    let block_rand =
        BlockRandomSeed::random_generator_from_block(&block).expect("valid block seed");
    let block_data = BlockData::from_block(&block);
    let system = SystemDeploy::close_block(1, fringe_state(1), BTreeMap::new(), block_rand.clone());
    let (post, user_results, sys_results) = rm
        .compute_state(
            &genesis_post,
            &[deploy(N765_TERM)],
            &[system],
            &block_rand,
            block_data.clone(),
            &fringe_state(1),
        )
        .await
        .expect("compute_state");
    assert!(
        user_results.iter().all(|r| r.eval_result.succeeded()),
        "the #765 deploy must succeed: {:?}",
        user_results
            .iter()
            .map(|r| r.eval_result.errors.clone())
            .collect::<Vec<_>>()
    );
    let processed_deploys = processed_user(user_results);
    let processed_sys = processed_sys(sys_results);
    let post_hash = StateHash::new(*post.as_bytes());

    for reader in ["jc-reader-a", "jc-reader-b"] {
        let data = rm
            .get_data(&post_hash, &channel_par(reader))
            .await
            .expect("read reader channel");
        assert_eq!(
            data.len(),
            1,
            "{reader} must receive exactly once under PreserveWaiting: {data:?}"
        );
    }

    let (replayed_post, _) = rm
        .replay_compute_state(
            &genesis_post,
            &processed_deploys,
            &processed_sys,
            &block_rand,
            block_data,
            &fringe_state(1),
            &BTreeMap::new(),
            true,
            &PosGenesis::default(),
            &[],
        )
        .await
        .expect("replay_compute_state");
    assert_eq!(post, replayed_post, "play and replay state roots agree");

    block.post_state_hash = post_hash;
    block.state = RholangState {
        deploys: processed_deploys,
        system_deploys: processed_sys,
    };

    let reporter = rho_reporter(
        {
            let store_manager = store_manager.clone();
            move |height: BlockHeight| {
                let store_manager = store_manager.clone();
                async move {
                    create_reporting_rspace_with_cleanup(&*store_manager, policy.mode_at(height))
                        .await
                }
            }
        },
        SortedProc::default(),
        |_block| async move { Ok((fringe_state(1), BTreeMap::new(), BTreeSet::new())) },
    );
    let report = reporter
        .trace(block.clone())
        .await
        .expect("the reporter replays the PreserveWaiting block");
    assert_eq!(
        report.post_state_hash, block.post_state_hash,
        "reporting replay reaches the block's post-state"
    );
    assert_eq!(report.deploy_report_result.len(), 1);
    assert!(
        report
            .deploy_report_result
            .iter()
            .any(|d| d.events.iter().any(|batch| !batch.is_empty())),
        "reporting collected the deploy's events"
    );
}

/// **Below activation the default schedule stays `Legacy`:** the same block at height 1 still
/// wakes only one of the two peeks. This is the negative control for the forced-policy test.
#[tokio::test]
async fn block_path_stays_legacy_below_activation() {
    assert_eq!(
        JoinCleanupPolicy::Schedule.mode_at(BlockHeight::try_from(1).unwrap()),
        JoinCleanupMode::Legacy,
        "the shipped schedule has no activation row yet"
    );
    let (reader_a, reader_b, replayed) = run_n765_block(JoinCleanupPolicy::Schedule).await;
    assert!(replayed, "replay reaches the same root");
    assert!(
        reader_a ^ reader_b,
        "the legacy rule serves one peek and strands the other (a={reader_a}, b={reader_b})"
    );
}
