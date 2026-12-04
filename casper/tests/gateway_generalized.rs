//! `GatewayTxn` driving generalized invoke legs through real shard runtimes (A4, #688/#721).
//!
//! The participant contract and its signatures are pinned directly by `generalized_txn.rs`; this
//! suite pins the coordinator half: the invoke leg reaches the right shard, a conflicting
//! transaction loses, a commit that failed after the decision is re-driven on restart, and a
//! timed-out prepare is compensated.

mod common;

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use rchain_casper::api::block_api::BlockApi;
use rchain_casper::construct_deploy;
use rchain_casper::gateway::invoke::{intent_digest, invoke_read_term};
use rchain_casper::gateway::ledger::{CoordState, LegRecord, TxnLedger};
use rchain_casper::gateway::{GatewayLeg, GatewayTxn, LocalShard, LocalShardDeployService};
use rchain_crypto::hash::blake2b512_random::Blake2b512Random;
use rchain_crypto::private_key::PrivateKey;
use rchain_crypto::public_key::PublicKey;
use rchain_crypto::signatures::secp256k1::Secp256k1;
use rchain_models::block_hash::BlockHash;
use rchain_models::casper::protocol::casper_message::{ChainDomain, DeployDomain};
use rchain_models::rholang::RhoType::{RhoDeployId, RhoNumber, RhoTupleN, RhoUri};
use rchain_models::sorted::SortedProc;
use rchain_shared::refined::ShardId;
use rchain_shared::store_manager::InMemoryStoreManager;

use common::{build_runtime_manager, shard, ShardFaults, TestShardApi};

const RESOURCE: &str = "counter";

fn domain() -> DeployDomain {
    DeployDomain::Chain(ChainDomain::from_genesis_hash(&BlockHash::new([7u8; 32])))
}

async fn install_gate(api: &TestShardApi) -> String {
    let rt = api.runtime();
    let source = include_str!("../../examples/transactional-gate/TransactionalGate.rho");
    let seed = Blake2b512Random::from_init(&[1u8; 32]);
    let deploy = rchain_casper::shard_invoke::signed_invoke(
        source,
        &construct_deploy::default_sec(),
        0,
        10_000_000,
        1,
        0,
        "/root",
        domain(),
    )
    .expect("install deploy");
    let result = rt
        .runtime()
        .evaluate_with_env(
            source,
            &rchain_models::normalizer_env::NormalizerEnv::new(&deploy).to_env(),
            &seed,
        )
        .await
        .expect("install");
    assert!(result.errors.is_empty(), "{:?}", result.errors);
    let name = SortedProc::new(rchain_models::rholang::RhoType::RhoString::apply(
        "txn-gate:uri".to_string(),
    ));
    let data = rt.runtime().get_data_par(&name).await.expect("uri");
    RhoUri::unapply(data.first().expect("a uri"))
        .expect("a uri string")
        .to_string()
}

struct Pair {
    gateway: GatewayTxn,
    ledger: Arc<TxnLedger>,
    api_a: Arc<TestShardApi>,
    api_b: Arc<TestShardApi>,
    rm_b: Arc<rchain_casper::runtime_manager::RuntimeManager>,
    target_a: String,
    target_b: String,
    key: PrivateKey,
    pub_key: PublicKey,
}

async fn pair(faults_a: ShardFaults, faults_b: ShardFaults) -> Pair {
    let rm_a = Arc::new(build_runtime_manager().await);
    let rm_b = Arc::new(build_runtime_manager().await);
    let api_a = Arc::new(TestShardApi::with_faults("/root", rm_a.clone(), faults_a));
    let api_b = Arc::new(TestShardApi::with_faults(
        "/root/child",
        rm_b.clone(),
        faults_b,
    ));
    let target_a = install_gate(&api_a).await;
    let target_b = install_gate(&api_b).await;

    let mut shards = BTreeMap::new();
    shards.insert(
        shard("/root"),
        LocalShard {
            shard_id: shard("/root"),
            block_api: api_a.clone(),
            max_listen_depth: 50,
        },
    );
    shards.insert(
        shard("/root/child"),
        LocalShard {
            shard_id: shard("/root/child"),
            block_api: api_b.clone(),
            max_listen_depth: 50,
        },
    );
    let (key, pub_key) = construct_deploy::default_key_pair().unwrap();
    let manager = Arc::new(InMemoryStoreManager::default());
    let ledger = Arc::new(TxnLedger::open(manager.as_ref()).await.expect("ledger"));
    let gateway = GatewayTxn::new(
        Arc::new(LocalShardDeployService::new(shards)),
        ledger.clone(),
        key.clone(),
        pub_key.clone(),
        Duration::from_secs(5),
    );
    Pair {
        gateway,
        ledger,
        api_a,
        api_b,
        rm_b,
        target_a,
        target_b,
        key,
        pub_key,
    }
}

impl Pair {
    /// A restarted coordinator over the same ledger and participant state.
    fn restart(&self, api_b: Arc<TestShardApi>) -> GatewayTxn {
        let mut shards = BTreeMap::new();
        shards.insert(
            shard("/root"),
            LocalShard {
                shard_id: shard("/root"),
                block_api: self.api_a.clone(),
                max_listen_depth: 50,
            },
        );
        shards.insert(
            shard("/root/child"),
            LocalShard {
                shard_id: shard("/root/child"),
                block_api: api_b,
                max_listen_depth: 50,
            },
        );
        GatewayTxn::new(
            Arc::new(LocalShardDeployService::new(shards)),
            self.ledger.clone(),
            self.key.clone(),
            self.pub_key.clone(),
            Duration::from_secs(5),
        )
    }
}

fn invoke_leg(
    shard_id: &str,
    target: &str,
    txn_id: &[u8],
    expected_version: i64,
    delta: i64,
    caller_key: &PrivateKey,
    caller: &PublicKey,
) -> GatewayLeg {
    let mut record = LegRecord::Invoke {
        shard_id: ShardId::try_from(shard_id.to_string()).unwrap(),
        target: target.to_string(),
        resource: RESOURCE.to_string(),
        expected_version,
        delta,
        caller: caller.bytes().to_vec(),
        caller_sig: Vec::new(),
    };
    let digest = intent_digest(txn_id, &record);
    let signature = Secp256k1::sign_bytes(&digest, caller_key.bytes()).expect("sign intent");
    if let LegRecord::Invoke { caller_sig, .. } = &mut record {
        *caller_sig = signature;
    }
    match record {
        LegRecord::Invoke {
            shard_id,
            target,
            resource,
            expected_version,
            delta,
            caller,
            caller_sig,
        } => GatewayLeg::Invoke {
            shard_id,
            target,
            resource,
            expected_version,
            delta,
            caller,
            caller_sig,
        },
        LegRecord::Escrow { .. } => unreachable!(),
    }
}

async fn read_gate(api: &TestShardApi, target: &str) -> (i64, i64) {
    let term = invoke_read_term(target, RESOURCE).expect("readable");
    let deploy = rchain_casper::shard_invoke::signed_invoke(
        &term,
        &construct_deploy::default_sec(),
        0,
        1_000_000,
        1,
        api.height(),
        "/root",
        domain(),
    )
    .expect("read deploy");
    api.deploy(&deploy).await.expect("read deploy accepted");
    let name = RhoDeployId::apply(deploy.sig.clone());
    let (data, _) = api
        .get_listening_name_data_response(50, &name)
        .await
        .expect("read reply");
    let first = data
        .first()
        .and_then(|d| d.post_block_data.first())
        .expect("a reply");
    let parts = RhoTupleN::unapply(first).expect("a (version, value) tuple");
    (
        RhoNumber::unapply(&parts[0]).expect("version"),
        RhoNumber::unapply(&parts[1]).expect("value"),
    )
}

/// The node's 32 MiB stack: parsing and normalizing the gate recurses deeper than the default test
/// stack allows.
fn with_big_stack<F>(body: F)
where
    F: std::future::Future<Output = ()> + Send + 'static,
{
    const STACK: usize = 32 * 1024 * 1024;
    std::thread::Builder::new()
        .stack_size(STACK)
        .spawn(|| {
            tokio::runtime::Builder::new_multi_thread()
                .thread_stack_size(STACK)
                .enable_all()
                .build()
                .expect("a tokio runtime")
                .block_on(body)
        })
        .expect("spawn the test thread")
        .join()
        .expect("the test thread panicked");
}

#[test]
fn the_gateway_commits_a_two_shard_generalized_transaction() {
    with_big_stack(async {
        let pair = pair(ShardFaults::default(), ShardFaults::default()).await;
        let caller_key = construct_deploy::default_sec2();
        let caller = construct_deploy::default_pub2().unwrap();
        let txn = b"gw-generalized-commit";
        let legs = vec![
            invoke_leg("/root", &pair.target_a, txn, 0, 5, &caller_key, &caller),
            invoke_leg(
                "/root/child",
                &pair.target_b,
                txn,
                0,
                7,
                &caller_key,
                &caller,
            ),
        ];
        let record = pair.gateway.run(txn, &legs).await.expect("run");
        assert_eq!(record.state, CoordState::Committed, "{record:?}");
        assert!(record
            .votes
            .iter()
            .all(|(_, vote)| *vote == rchain_casper::gateway::Vote::Ready));
        assert_eq!(read_gate(&pair.api_a, &pair.target_a).await, (1, 5));
        assert_eq!(read_gate(&pair.api_b, &pair.target_b).await, (1, 7));
    });
}

#[test]
fn a_conflicting_generalized_transaction_cannot_both_commit() {
    with_big_stack(async {
        let pair = Arc::new(pair(ShardFaults::default(), ShardFaults::default()).await);
        let caller_key = construct_deploy::default_sec2();
        let caller = construct_deploy::default_pub2().unwrap();
        let legs = |txn: &[u8], delta: i64| {
            vec![
                invoke_leg("/root", &pair.target_a, txn, 0, delta, &caller_key, &caller),
                invoke_leg(
                    "/root/child",
                    &pair.target_b,
                    txn,
                    0,
                    delta,
                    &caller_key,
                    &caller,
                ),
            ]
        };
        let first = legs(b"gw-conflict-a", 5);
        let second = legs(b"gw-conflict-b", 7);
        let (a, b) = tokio::join!(
            pair.gateway.run(b"gw-conflict-a", &first),
            pair.gateway.run(b"gw-conflict-b", &second)
        );
        let a = a.expect("first");
        let b = b.expect("second");
        let committed = [a.state, b.state]
            .iter()
            .filter(|s| **s == CoordState::Committed)
            .count();
        assert_eq!(committed, 1, "exactly one wins: {a:?} / {b:?}");
        // One of the two deltas applied, not both.
        let (_, value_a) = read_gate(&pair.api_a, &pair.target_a).await;
        let (_, value_b) = read_gate(&pair.api_b, &pair.target_b).await;
        assert!(
            (value_a, value_b) == (5, 5) || (value_a, value_b) == (7, 7),
            "one transaction's effect, on both shards: ({value_a}, {value_b})"
        );
        assert_eq!(value_a, value_b);
    });
}

#[test]
fn a_commit_that_failed_after_the_decision_is_redriven_once_on_restart() {
    with_big_stack(async {
        let pair = pair(
            ShardFaults::default(),
            ShardFaults {
                deploy_error_matching: Some("commit".to_string()),
                ..ShardFaults::default()
            },
        )
        .await;
        let caller_key = construct_deploy::default_sec2();
        let caller = construct_deploy::default_pub2().unwrap();
        let txn = b"gw-generalized-restart";
        let legs = vec![
            invoke_leg("/root", &pair.target_a, txn, 0, 5, &caller_key, &caller),
            invoke_leg(
                "/root/child",
                &pair.target_b,
                txn,
                0,
                7,
                &caller_key,
                &caller,
            ),
        ];
        let decided = pair.gateway.run(txn, &legs).await.expect("run");
        assert_eq!(decided.state, CoordState::Committed);
        assert!(!decided.is_complete(), "leg B's commit was rejected");

        // A restarted gateway over the same ledger and participant state, with B healthy.
        let healthy_b = Arc::new(TestShardApi::new("/root/child", pair.rm_b.clone()));
        let restarted = pair.restart(healthy_b.clone());
        let recovered = restarted.recover_in_flight().await.expect("recovery");
        assert_eq!(recovered.len(), 1);
        assert!(recovered[0].is_complete(), "{:?}", recovered[0].phase_two);
        assert_eq!(read_gate(&pair.api_b, &pair.target_b).await, (1, 7));
    });
}

#[test]
fn a_timed_out_generalized_prepare_is_compensated() {
    with_big_stack(async {
        let pair = pair(
            ShardFaults::default(),
            ShardFaults {
                empty_listen: true,
                ..ShardFaults::default()
            },
        )
        .await;
        let caller_key = construct_deploy::default_sec2();
        let caller = construct_deploy::default_pub2().unwrap();
        let txn = b"gw-generalized-timeout";
        let legs = vec![
            invoke_leg("/root", &pair.target_a, txn, 0, 5, &caller_key, &caller),
            invoke_leg(
                "/root/child",
                &pair.target_b,
                txn,
                0,
                7,
                &caller_key,
                &caller,
            ),
        ];
        let record = pair.gateway.run(txn, &legs).await.expect("run");
        assert_eq!(record.state, CoordState::Aborted, "{record:?}");
        // The prepare that executed but never replied was compensated: the gate is back at version 0,
        // value 0. Read through a healthy API over the same runtime — the fault is on replies, and the
        // read needs one.
        let healthy_b = Arc::new(TestShardApi::new("/root/child", pair.rm_b.clone()));
        assert_eq!(read_gate(&healthy_b, &pair.target_b).await, (0, 0));

        // The abort's phase two never heard a reply either; the restarted gateway completes it, then
        // the released gate serves a new transaction.
        let restarted = pair.restart(healthy_b.clone());
        let recovered = restarted.recover_in_flight().await.expect("recovery");
        assert_eq!(recovered.len(), 1);
        let fresh = vec![invoke_leg(
            "/root/child",
            &pair.target_b,
            b"gw-after-timeout",
            0,
            3,
            &caller_key,
            &caller,
        )];
        let record = restarted
            .run(b"gw-after-timeout", &fresh)
            .await
            .expect("run");
        assert_eq!(record.state, CoordState::Committed, "{record:?}");
        assert_eq!(read_gate(&healthy_b, &pair.target_b).await, (1, 3));
    });
}
