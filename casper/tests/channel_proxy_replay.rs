//! **D2's replay witness for packaged native channels** (issue #711, parent #688).
//!
//! The reference gate is an ordinary Rholang contract. This test installs it in one block,
//! grants a caller in a second, and runs the caller's `send` / `peek` / `receive` / `receipt`
//! in a third, then replays each block from its recorded inputs. Play and replay must agree on
//! the post-state hash, and the recorded terms must name only chain-native channels — the
//! honest "no external I/O during deterministic reduction" claim, since the reducer itself is
//! not a sandbox.
//!
//! **What this is not.** It is not `remoteCap!(msg)` syntax in the interpreter, not an
//! automatic local continuation, and not a network. It exercises the client's own term
//! builders against the gate, and the subscription/join cases remain unsupported.

mod common;

use std::collections::BTreeMap;

use rchain_casper::genesis::contracts::Vault;
use rchain_casper::protocol::channel_proxy::{
    grant_term, operation_id_for_par, parse_install_reply, parse_payload_literal, peek_term,
    receipt_term, receive_term, render_par, revoke_term, send_term, ChannelPackage, Grant,
    OperationKind,
};
use rchain_casper::rholang::{SystemDeployRuntimeResult, UserDeployRuntimeResult};
use rchain_casper::runtime_manager::RuntimeManager;
use rchain_crypto::hash::blake2b512_random::Blake2b512Random;
use rchain_crypto::private_key::PrivateKey;
use rchain_crypto::public_key::PublicKey;
use rchain_crypto::signatures::secp256k1::Secp256k1;
use rchain_crypto::signatures::signatures_alg::SignaturesAlg;
use rchain_models::block::state_hash::StateHash;
use rchain_models::block_hash::BlockHash;
use rchain_models::casper::protocol::casper_message::{
    DeployData, ProcessedDeploy, ProcessedSystemDeploy, SignedDeployData,
};
use rchain_models::rholang::RhoType::{RhoDeployId, RhoNil};
use rchain_rholang::native_state::PosGenesis;
use rchain_rholang::system_processes::BlockData;
use rchain_rholang::util::rev_address::RevAddress;
use rchain_shared::refined::NonNegI64;

use common::fringe_state;

const OWNER_SEED: u8 = 41;
const CALLER_SEED: u8 = 42;

fn key(seed: u8) -> PrivateKey {
    PrivateKey::new(vec![seed; 32])
}

fn pubkey(seed: u8) -> Vec<u8> {
    Secp256k1
        .to_public(&key(seed))
        .expect("a fixed 32-byte scalar is a valid secp256k1 key")
        .bytes()
        .to_vec()
}

/// A deploy with a real deployer key and a **unique** signature byte pair, because the
/// reducer derives `rho:rchain:deployId` from `sig` and the reply channel must name one
/// deploy.
fn deploy_as(term: &str, seed: u8, sig_byte: u8) -> SignedDeployData {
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
        deployer: pubkey(seed),
        sig: vec![sig_byte; 64],
        sig_algorithm: "secp256k1".to_string(),
    }
}

fn vault_for(seed: u8) -> Vault {
    Vault {
        rev_address: RevAddress::from_public_key(&PublicKey::new(pubkey(seed)))
            .expect("a valid rev address"),
        initial_balance: NonNegI64::try_from(1_000_000_000).unwrap(),
    }
}

fn reply_channel(sig_byte: u8) -> rchain_models::ast::Par {
    RhoDeployId::apply(vec![sig_byte; 64])
}

fn processed(results: Vec<UserDeployRuntimeResult>) -> Vec<ProcessedDeploy> {
    results.into_iter().map(|r| r.deploy).collect()
}

fn processed_sys(results: Vec<SystemDeployRuntimeResult>) -> Vec<ProcessedSystemDeploy> {
    results.into_iter().map(|r| r.deploy).collect()
}

fn assert_succeeded(results: &[UserDeployRuntimeResult], what: &str) {
    for (i, result) in results.iter().enumerate() {
        assert!(
            result.eval_result.succeeded(),
            "{what} deploy #{i} failed: {:?}",
            result.eval_result.errors
        );
    }
}

async fn reply_at(
    rm: &RuntimeManager,
    post: &rchain_crypto::hash::blake2b256_hash::Blake2b256Hash,
    sig_byte: u8,
) -> String {
    let data = rm
        .get_data(&StateHash::new(*post.as_bytes()), &reply_channel(sig_byte))
        .await
        .expect("the deploy's reply channel is readable");
    assert_eq!(data.len(), 1, "one reply is expected on deploy {sig_byte}");
    render_par(&data[0]).expect("the reply renders")
}

/// The node's 32 MiB stack: parsing and normalizing the gate recurses deeper than the default
/// test stack allows.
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
fn play_and_replay_agree_for_channel_gate_terms() {
    with_big_stack(async {
        let rm = common::build_runtime_manager().await;
        let genesis_rand = Blake2b512Random::from_init(&[0u8; 32]);
        let (_pre, genesis, _) = rm
            .compute_genesis(
                &[],
                &genesis_rand,
                BlockData::empty(),
                &PosGenesis::default(),
                &[vault_for(OWNER_SEED), vault_for(CALLER_SEED)],
            )
            .await
            .expect("compute_genesis");

        // Block 1: install the reference gate as the owner.
        let install_term = include_str!("../../examples/channel-proxy/OwnerGate.rho");
        let install_rand = Blake2b512Random::from_init(&[1u8; 32]);
        let (post1, results1, sys1) = rm
            .compute_state(
                &genesis,
                &[deploy_as(install_term, OWNER_SEED, 1)],
                &[],
                &install_rand,
                BlockData::empty(),
                &fringe_state(1),
            )
            .await
            .expect("play install block");
        assert_succeeded(&results1, "install");
        let processed1 = processed(results1);
        let sys1 = processed_sys(sys1);

        let (uri, owner) = parse_install_reply(
            &rm.get_data(&StateHash::new(*post1.as_bytes()), &reply_channel(1))
                .await
                .expect("install reply")
                .into_iter()
                .next()
                .expect("the install deploy replied"),
        )
        .expect("the install reply is (uri, ownerPk)");
        assert_eq!(owner, pubkey(OWNER_SEED), "the installer is the owner");
        assert!(
            uri.starts_with("rho:id:"),
            "the gate published a registry URI: {uri}"
        );

        let (replay1, _) = rm
            .replay_compute_state(
                &genesis,
                &processed1,
                &sys1,
                &install_rand,
                BlockData::empty(),
                &fringe_state(1),
                &BTreeMap::new(),
                true,
                &PosGenesis::default(),
                &[],
            )
            .await
            .expect("replay install block");
        assert_eq!(post1, replay1, "install block replays to the same state");

        let package = ChannelPackage::v1(
            BlockHash::new([7u8; 32]).to_hex(),
            "root",
            "http://127.0.0.1:40401",
            uri,
            "d2",
            Grant::ALL,
        );

        // Block 2: the owner grants the caller every right.
        let grant_rand = Blake2b512Random::from_init(&[2u8; 32]);
        let grant = grant_term(&package, &pubkey(CALLER_SEED), Grant::ALL).expect("grant term");
        let (post2, results2, sys2) = rm
            .compute_state(
                &post1,
                &[deploy_as(&grant, OWNER_SEED, 2)],
                &[],
                &grant_rand,
                BlockData::empty(),
                &fringe_state(2),
            )
            .await
            .expect("play grant block");
        assert_succeeded(&results2, "grant");
        assert_eq!(
            reply_at(&rm, &post2, 2).await,
            "\"granted\"",
            "the owner grant is acknowledged"
        );
        let processed2 = processed(results2);
        let sys2 = processed_sys(sys2);

        let (replay2, _) = rm
            .replay_compute_state(
                &post1,
                &processed2,
                &sys2,
                &grant_rand,
                BlockData::empty(),
                &fringe_state(2),
                &BTreeMap::new(),
                true,
                &PosGenesis::default(),
                &[],
            )
            .await
            .expect("replay grant block");
        assert_eq!(post2, replay2, "grant block replays to the same state");

        // Block 3: the caller sends, peeks (non-consuming), receives (consuming), and reads its
        // receipt. The operation IDs are recorded inputs; a retry re-derives the same bytes.
        let payload = parse_payload_literal("\"hello\"").expect("payload literal");
        let caller = pubkey(CALLER_SEED);
        let send_id = operation_id_for_par(&package, &caller, 1, OperationKind::Send, &payload)
            .expect("send operation id");
        let nil = RhoNil::apply();
        let peek_id = operation_id_for_par(&package, &caller, 2, OperationKind::Peek, &nil)
            .expect("peek operation id");
        let receive_id = operation_id_for_par(&package, &caller, 3, OperationKind::Receive, &nil)
            .expect("receive operation id");
        let pending_receive_id =
            operation_id_for_par(&package, &caller, 4, OperationKind::Receive, &nil)
                .expect("pending receive operation id");

        let send = send_term(&package, send_id, &payload).expect("send term");
        let peek = peek_term(&package, peek_id).expect("peek term");
        let receive = receive_term(&package, receive_id).expect("receive term");
        let receipt = receipt_term(&package, send_id).expect("receipt term");
        let pending_receive =
            receive_term(&package, pending_receive_id).expect("pending receive term");

        let call_rand = Blake2b512Random::from_init(&[3u8; 32]);
        let (post3, results3, sys3) = rm
            .compute_state(
                &post2,
                &[
                    deploy_as(&send, CALLER_SEED, 3),
                    deploy_as(&peek, CALLER_SEED, 4),
                    deploy_as(&receive, CALLER_SEED, 5),
                    deploy_as(&receipt, CALLER_SEED, 6),
                    deploy_as(&pending_receive, CALLER_SEED, 7),
                ],
                &[],
                &call_rand,
                BlockData::empty(),
                &fringe_state(3),
            )
            .await
            .expect("play call block");
        assert_succeeded(&results3, "call");

        assert_eq!(reply_at(&rm, &post3, 3).await, "\"sent\"", "send is stored");
        assert_eq!(
            reply_at(&rm, &post3, 4).await,
            "\"hello\"",
            "peek returns the head without consuming it"
        );
        assert_eq!(
            reply_at(&rm, &post3, 5).await,
            "\"hello\"",
            "receive consumes exactly the head"
        );
        assert_eq!(
            reply_at(&rm, &post3, 6).await,
            "\"sent\"",
            "the receipt is the effect's stored result"
        );
        assert_eq!(
            reply_at(&rm, &post3, 7).await,
            "\"pending\"",
            "a receive on an empty queue is a durable pending intent"
        );

        let processed3 = processed(results3);
        let sys3 = processed_sys(sys3);
        let (replay3, _) = rm
            .replay_compute_state(
                &post2,
                &processed3,
                &sys3,
                &call_rand,
                BlockData::empty(),
                &fringe_state(3),
                &BTreeMap::new(),
                true,
                &PosGenesis::default(),
                &[],
            )
            .await
            .expect("replay call block");
        assert_eq!(post3, replay3, "call block replays to the same state");

        // Block 4: the owner revokes the caller. The pending receive must be pruned and its
        // receipt rewritten to the refused outcome.
        let revoke_rand = Blake2b512Random::from_init(&[4u8; 32]);
        let revoke = revoke_term(&package, &caller).expect("revoke term");
        let (post4, results4, sys4) = rm
            .compute_state(
                &post3,
                &[deploy_as(&revoke, OWNER_SEED, 8)],
                &[],
                &revoke_rand,
                BlockData::empty(),
                &fringe_state(4),
            )
            .await
            .expect("play revoke block");
        assert_succeeded(&results4, "revoke");
        assert_eq!(
            reply_at(&rm, &post4, 8).await,
            "\"revoked\"",
            "the owner revoke is acknowledged"
        );
        let processed4 = processed(results4);
        let sys4 = processed_sys(sys4);
        let (replay4, _) = rm
            .replay_compute_state(
                &post3,
                &processed4,
                &sys4,
                &revoke_rand,
                BlockData::empty(),
                &fringe_state(4),
                &BTreeMap::new(),
                true,
                &PosGenesis::default(),
                &[],
            )
            .await
            .expect("replay revoke block");
        assert_eq!(post4, replay4, "revoke block replays to the same state");

        // Block 5: the revoked caller reads the pruned receipt and is refused a new send.
        let after_rand = Blake2b512Random::from_init(&[5u8; 32]);
        let revoked_receipt =
            receipt_term(&package, pending_receive_id).expect("revoked receipt term");
        let refused_send_id =
            operation_id_for_par(&package, &caller, 5, OperationKind::Send, &payload)
                .expect("refused send operation id");
        let refused_send =
            send_term(&package, refused_send_id, &payload).expect("refused send term");
        let (post5, results5, sys5) = rm
            .compute_state(
                &post4,
                &[
                    deploy_as(&revoked_receipt, CALLER_SEED, 9),
                    deploy_as(&refused_send, CALLER_SEED, 10),
                ],
                &[],
                &after_rand,
                BlockData::empty(),
                &fringe_state(5),
            )
            .await
            .expect("play after-revoke block");
        assert_succeeded(&results5, "after revoke");
        let revoked_reply = reply_at(&rm, &post5, 9).await;
        assert!(
            revoked_reply.contains("revoked") && revoked_reply.contains("error"),
            "the pruned pending receipt says revoked: {revoked_reply}"
        );
        let refused_reply = reply_at(&rm, &post5, 10).await;
        assert!(
            refused_reply.contains("send not granted") && refused_reply.contains("error"),
            "a revoked caller's send is refused: {refused_reply}"
        );
        let processed5 = processed(results5);
        let sys5 = processed_sys(sys5);
        let (replay5, _) = rm
            .replay_compute_state(
                &post4,
                &processed5,
                &sys5,
                &after_rand,
                BlockData::empty(),
                &fringe_state(5),
                &BTreeMap::new(),
                true,
                &PosGenesis::default(),
                &[],
            )
            .await
            .expect("replay after-revoke block");
        assert_eq!(
            post5, replay5,
            "after-revoke block replays to the same state"
        );

        // The recorded terms name only chain-native channels: no network client participated in
        // the reduction, and the operation IDs are present in the recorded deploys.
        for deploy in &processed3 {
            let term = &deploy.deploy.data.term;
            for forbidden in ["http://", "https://", "ws://", "rnode://"] {
                assert!(
                    !term.contains(forbidden),
                    "a channel term names {forbidden}: {term}"
                );
            }
        }
        let recorded = processed3
            .iter()
            .map(|d| d.deploy.data.term.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(recorded.contains(&send_id.to_hex()));
        assert!(recorded.contains(&peek_id.to_hex()));
        assert!(recorded.contains(&receive_id.to_hex()));

        // The caller-side inputs are reproducible from the record.
        let rederived = operation_id_for_par(&package, &caller, 1, OperationKind::Send, &payload)
            .expect("re-derive");
        assert_eq!(rederived, send_id);
    });
}
