//! Generalized 2PC over a gated read/write participant (A4, #688/#721).
//!
//! The participant is `examples/transactional-gate/TransactionalGate.rho`: an ordinary deployed
//! Rholang contract holding `(version, value, reservation, receipts)`. The coordinator submits the
//! same ordinary signed deploys it submits for an escrow leg; the contract verifies the caller's
//! intent signature at prepare and the coordinator's decision signature at commit.
//!
//! These tests drive the contract directly, so a wrong signature or a conflicting prepare has a
//! named reply rather than only a coordinator timeout. The gateway-level suite
//! (`gateway_generalized.rs`) drives the same terms through `GatewayTxn`.

mod common;

use rchain_casper::construct_deploy;
use rchain_casper::gateway::invoke::{
    intent_digest, intent_preimage, invoke_abort_term, invoke_commit_term, invoke_prepare_term,
    invoke_read_term,
};
use rchain_casper::gateway::ledger::LegRecord;
use rchain_crypto::hash::blake2b512_random::Blake2b512Random;
use rchain_crypto::private_key::PrivateKey;
use rchain_crypto::public_key::PublicKey;
use rchain_crypto::signatures::secp256k1::Secp256k1;
use rchain_models::block_hash::BlockHash;
use rchain_models::casper::protocol::casper_message::{ChainDomain, DeployDomain};
use rchain_models::normalizer_env::NormalizerEnv;
use rchain_models::rholang::RhoType::{RhoDeployId, RhoNumber, RhoString, RhoTupleN, RhoUri};
use rchain_models::sorted::SortedProc;
use rchain_rholang::runtime::RhoRuntime;
use rchain_shared::refined::ShardId;

use common::build_runtime_manager;

const SHARD: &str = "/root";

fn shard() -> ShardId {
    ShardId::try_from(SHARD.to_string()).expect("a shard id")
}

fn domain() -> DeployDomain {
    DeployDomain::Chain(ChainDomain::from_genesis_hash(&BlockHash::new([7u8; 32])))
}

/// Install the gate on a fresh runtime and return its registry URI.
async fn install_gate(rt: &RhoRuntime) -> String {
    let source = include_str!("../../examples/transactional-gate/TransactionalGate.rho");
    let seed = Blake2b512Random::from_init(&[1u8; 32]);
    // The install reports its URI on the deploy id as well as the fixed name; give the evaluation a
    // real deploy environment so `rho:rchain:deployId` resolves.
    let deploy = rchain_casper::shard_invoke::signed_invoke(
        source,
        &construct_deploy::default_sec(),
        0,
        10_000_000,
        1,
        0,
        SHARD,
        domain(),
    )
    .expect("install deploy");
    let result = rt
        .evaluate_with_env(source, &NormalizerEnv::new(&deploy).to_env(), &seed)
        .await
        .expect("install the gate");
    assert!(
        result.errors.is_empty(),
        "the gate install must reduce without errors: {:?}",
        result.errors
    );
    let name = SortedProc::new(RhoString::apply("txn-gate:uri".to_string()));
    let data = rt.get_data_par(&name).await.expect("read the gate URI");
    let first = data.first().expect("the install reported a URI");
    RhoUri::unapply(first)
        .unwrap_or_else(|| panic!("expected a URI string, got {first:?}"))
        .to_string()
}

/// Evaluate `term` as a signed deploy and read its reply channel (`rho:rchain:deployId`).
async fn call(
    rt: &RhoRuntime,
    term: &str,
    key: &PrivateKey,
    marker: u8,
) -> Vec<rchain_models::ast::Par> {
    let deploy =
        rchain_casper::shard_invoke::signed_invoke(term, key, 0, 1_000_000, 1, 0, SHARD, domain())
            .expect("a signed phase deploy");
    let seed = Blake2b512Random::from_init(&[marker; 32]);
    let result = rt
        .evaluate_with_env(term, &NormalizerEnv::new(&deploy).to_env(), &seed)
        .await
        .expect("the call reduces");
    assert!(
        result.errors.is_empty(),
        "the call must reduce without errors: {:?}",
        result.errors
    );
    let reply = SortedProc::new(RhoDeployId::apply(deploy.sig.clone()));
    rt.get_data_par(&reply).await.expect("read the call reply")
}

fn reply_string(reply: &[rchain_models::ast::Par]) -> String {
    let first = reply.first().expect("the gate replied");
    RhoString::unapply(first)
        .unwrap_or_else(|| panic!("expected a string reply, got {first:?}"))
        .to_string()
}

fn reply_tuple(reply: &[rchain_models::ast::Par]) -> Vec<rchain_models::ast::Par> {
    let first = reply.first().expect("the gate replied");
    RhoTupleN::unapply(first)
        .unwrap_or_else(|| panic!("expected a tuple reply, got {first:?}"))
        .to_vec()
}

/// Run an async body on a worker with the node's 32 MiB stack: parsing and normalizing the gate
/// recurses deeper than the default test stack allows.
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

fn reply_number(par: &rchain_models::ast::Par) -> i64 {
    RhoNumber::unapply(par).unwrap_or_else(|| panic!("expected a number, got {par:?}"))
}

/// The caller's signed intent. The signature covers the digest, which covers the txn id, target,
/// resource, version, delta and caller key — never the signature itself.
struct Intent {
    txn_id: Vec<u8>,
    target: String,
    resource: String,
    expected_version: i64,
    delta: i64,
    caller: PublicKey,
    preimage: Vec<u8>,
    digest: [u8; 32],
    signature: Vec<u8>,
}

impl Intent {
    fn new(
        txn_id: &[u8],
        target: &str,
        resource: &str,
        expected_version: i64,
        delta: i64,
        caller_key: &PrivateKey,
        caller: &PublicKey,
    ) -> Intent {
        let mut leg = LegRecord::Invoke {
            shard_id: shard(),
            target: target.to_string(),
            resource: resource.to_string(),
            expected_version,
            delta,
            caller: caller.bytes().to_vec(),
            caller_sig: Vec::new(),
        };
        let preimage = intent_preimage(txn_id, &leg);
        let digest = intent_digest(txn_id, &leg);
        let signature =
            Secp256k1::sign_bytes(&digest, caller_key.bytes()).expect("sign the caller intent");
        if let LegRecord::Invoke { caller_sig, .. } = &mut leg {
            *caller_sig = signature.clone();
        }
        Intent {
            txn_id: txn_id.to_vec(),
            target: target.to_string(),
            resource: resource.to_string(),
            expected_version,
            delta,
            caller: caller.clone(),
            preimage,
            digest,
            signature,
        }
    }

    fn prepare_term(&self) -> String {
        invoke_prepare_term(
            &self.target,
            &self.txn_id,
            &self.resource,
            self.expected_version,
            self.delta,
            &self.preimage,
            self.caller.bytes(),
            &self.signature,
        )
        .expect("renderable prepare")
    }

    fn commit_term(&self, coordinator_key: &PrivateKey) -> String {
        let signature = Secp256k1::sign_bytes(&self.digest, coordinator_key.bytes())
            .expect("sign the coordinator decision");
        invoke_commit_term(&self.target, &self.txn_id, &self.digest, &signature)
            .expect("renderable commit")
    }

    fn abort_term(&self) -> String {
        invoke_abort_term(&self.target, &self.txn_id).expect("renderable abort")
    }
}

#[test]
fn a_caller_signed_intent_prepares_commits_and_applies_once() {
    with_big_stack(async {
        let rm = build_runtime_manager().await;
        let rt = rm.runtime();
        let target = install_gate(rt).await;
        let (coordinator_key, _coordinator_pub) = construct_deploy::default_key_pair().unwrap();
        let caller_key = construct_deploy::default_sec2();
        let caller_pub = construct_deploy::default_pub2().unwrap();
        let intent = Intent::new(
            b"gen-commit",
            &target,
            "counter",
            0,
            7,
            &caller_key,
            &caller_pub,
        );

        let ready = call(rt, &intent.prepare_term(), &coordinator_key, 2).await;
        assert_eq!(reply_string(&ready), "ready");

        let committed = call(
            rt,
            &intent.commit_term(&coordinator_key),
            &coordinator_key,
            3,
        )
        .await;
        assert_eq!(reply_string(&committed), "committed");

        // The value moved once and the version advanced once.
        let read = call(
            rt,
            &invoke_read_term(&target, "counter").expect("readable"),
            &coordinator_key,
            4,
        )
        .await;
        let parts = reply_tuple(&read);
        assert_eq!(reply_number(&parts[0]), 1);
        assert_eq!(reply_number(&parts[1]), 7);

        // A repeated commit is the stored receipt, not a second apply.
        let repeated = call(
            rt,
            &intent.commit_term(&coordinator_key),
            &coordinator_key,
            5,
        )
        .await;
        assert_eq!(reply_string(&repeated), "committed");
        let read = call(
            rt,
            &invoke_read_term(&target, "counter").expect("readable"),
            &coordinator_key,
            6,
        )
        .await;
        let parts = reply_tuple(&read);
        assert_eq!(reply_number(&parts[0]), 1);
        assert_eq!(reply_number(&parts[1]), 7);
    });
}

#[test]
fn a_stale_version_is_refused_and_an_abort_releases_the_reservation() {
    with_big_stack(async {
        let rm = build_runtime_manager().await;
        let rt = rm.runtime();
        let target = install_gate(rt).await;
        let (coordinator_key, _) = construct_deploy::default_key_pair().unwrap();
        let caller_key = construct_deploy::default_sec2();
        let caller_pub = construct_deploy::default_pub2().unwrap();

        let first = Intent::new(
            b"gen-first",
            &target,
            "counter",
            0,
            5,
            &caller_key,
            &caller_pub,
        );
        assert_eq!(
            reply_string(&call(rt, &first.prepare_term(), &coordinator_key, 2).await),
            "ready"
        );
        assert_eq!(
            reply_string(&call(rt, &first.abort_term(), &coordinator_key, 3).await),
            "aborted"
        );

        // The abort released the gate: a **new** transaction at the same version can prepare and
        // commit. (The aborted txn id itself is terminal: its receipt answers "aborted" forever.)
        let second = Intent::new(
            b"gen-second",
            &target,
            "counter",
            0,
            5,
            &caller_key,
            &caller_pub,
        );
        assert_eq!(
            reply_string(&call(rt, &second.prepare_term(), &coordinator_key, 4).await),
            "ready"
        );
        assert_eq!(
            reply_string(
                &call(
                    rt,
                    &second.commit_term(&coordinator_key),
                    &coordinator_key,
                    5
                )
                .await
            ),
            "committed"
        );

        // A prepare that read version 0 is now stale.
        let stale = Intent::new(
            b"gen-stale",
            &target,
            "counter",
            0,
            5,
            &caller_key,
            &caller_pub,
        );
        let reply = call(rt, &stale.prepare_term(), &coordinator_key, 6).await;
        let parts = reply_tuple(&reply);
        assert_eq!(RhoString::unapply(&parts[0]), Some("abort"));
        assert_eq!(RhoString::unapply(&parts[1]), Some("stale version"));
    });
}

#[test]
fn a_conflicting_reservation_is_refused() {
    with_big_stack(async {
        let rm = build_runtime_manager().await;
        let rt = rm.runtime();
        let target = install_gate(rt).await;
        let (coordinator_key, _) = construct_deploy::default_key_pair().unwrap();
        let caller_key = construct_deploy::default_sec2();
        let caller_pub = construct_deploy::default_pub2().unwrap();

        let first = Intent::new(b"gen-a", &target, "counter", 0, 5, &caller_key, &caller_pub);
        let second = Intent::new(b"gen-b", &target, "counter", 0, 9, &caller_key, &caller_pub);
        assert_eq!(
            reply_string(&call(rt, &first.prepare_term(), &coordinator_key, 2).await),
            "ready"
        );
        let reply = call(rt, &second.prepare_term(), &coordinator_key, 3).await;
        let parts = reply_tuple(&reply);
        assert_eq!(RhoString::unapply(&parts[0]), Some("abort"));
        assert_eq!(
            RhoString::unapply(&parts[1]),
            Some("resource already reserved")
        );

        // The first transaction still commits; the loser never applied.
        assert_eq!(
            reply_string(
                &call(
                    rt,
                    &first.commit_term(&coordinator_key),
                    &coordinator_key,
                    4
                )
                .await
            ),
            "committed"
        );
        let read = call(
            rt,
            &invoke_read_term(&target, "counter").expect("readable"),
            &coordinator_key,
            5,
        )
        .await;
        let parts = reply_tuple(&read);
        assert_eq!(reply_number(&parts[0]), 1);
        assert_eq!(reply_number(&parts[1]), 5);
    });
}

#[test]
fn an_unauthorized_caller_or_coordinator_changes_nothing() {
    with_big_stack(async {
        let rm = build_runtime_manager().await;
        let rt = rm.runtime();
        let target = install_gate(rt).await;
        let (coordinator_key, _) = construct_deploy::default_key_pair().unwrap();
        let caller_key = construct_deploy::default_sec2();
        let caller_pub = construct_deploy::default_pub2().unwrap();

        let intent = Intent::new(
            b"gen-auth",
            &target,
            "counter",
            0,
            5,
            &caller_key,
            &caller_pub,
        );

        // A caller signature over a different intent is refused at prepare.
        let wrong = intent_preimage(
            b"gen-other",
            &LegRecord::Invoke {
                shard_id: shard(),
                target: target.clone(),
                resource: "counter".to_string(),
                expected_version: 0,
                delta: 5,
                caller: caller_pub.bytes().to_vec(),
                caller_sig: Vec::new(),
            },
        );
        let wrong_digest = rchain_crypto::hash::blake2b256::hash(&wrong);
        let wrong_digest: [u8; 32] = wrong_digest.try_into().unwrap();
        let wrong_sig = Secp256k1::sign_bytes(&wrong_digest, caller_key.bytes()).unwrap();
        let bad_term = invoke_prepare_term(
            &target,
            &intent.txn_id,
            "counter",
            0,
            5,
            &intent.preimage,
            caller_pub.bytes(),
            &wrong_sig,
        )
        .expect("renderable");
        let reply = call(rt, &bad_term, &coordinator_key, 2).await;
        let parts = reply_tuple(&reply);
        assert_eq!(RhoString::unapply(&parts[0]), Some("abort"));
        assert_eq!(
            RhoString::unapply(&parts[1]),
            Some("caller signature does not authorize the intent")
        );

        // The valid intent prepares; a commit signed by another key is refused.
        assert_eq!(
            reply_string(&call(rt, &intent.prepare_term(), &coordinator_key, 3).await),
            "ready"
        );
        let foreign = construct_deploy::default_sec2();
        let foreign_commit = intent.commit_term(&foreign);
        let reply = call(rt, &foreign_commit, &foreign, 4).await;
        let parts = reply_tuple(&reply);
        assert_eq!(RhoString::unapply(&parts[0]), Some("error"));
        assert!(
            RhoString::unapply(&parts[1])
                .is_some_and(|r| r.contains("not the reserved coordinator")),
            "{reply:?}"
        );

        // A commit from the right key but with a signature over a different digest is refused.
        let wrong_decision = Secp256k1::sign_bytes(&[0u8; 32], coordinator_key.bytes()).unwrap();
        let bad_commit =
            invoke_commit_term(&target, &intent.txn_id, &intent.digest, &wrong_decision)
                .expect("renderable");
        let reply = call(rt, &bad_commit, &coordinator_key, 5).await;
        let parts = reply_tuple(&reply);
        assert_eq!(RhoString::unapply(&parts[0]), Some("error"));
        assert!(
            RhoString::unapply(&parts[1])
                .is_some_and(|r| r.contains("coordinator signature does not authorize")),
            "{reply:?}"
        );

        // Nothing applied.
        let read = call(
            rt,
            &invoke_read_term(&target, "counter").expect("readable"),
            &coordinator_key,
            6,
        )
        .await;
        let parts = reply_tuple(&read);
        assert_eq!(reply_number(&parts[0]), 0);
        assert_eq!(reply_number(&parts[1]), 0);
    });
}
