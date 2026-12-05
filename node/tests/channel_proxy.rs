//! **The two-network D2 subset witness for packaged native channels** (issue #711, parent #688).
//!
//! A source network supplies a distinct genesis identity; the target network owns the reference
//! gate. The caller signs every channel call in the **target** genesis domain (D-1), submits it to
//! the target's deploy service, and reads the reply on the deploy's own channel. The two tests
//! cover the acceptance rows the client subset claims:
//!
//! - a package is a local handle; client-side grants are a convenience, the on-chain grant is
//!   authoritative;
//! - a write-only key cannot read, a read-only key cannot write, peek consumes nothing and a
//!   destructive receive consumes exactly one;
//! - denied, no-grant, revoked and wrong-domain operations neither disclose nor modify the queue;
//! - duplicate intents have one effect, a lost reply is recovered by `receipt`, and a fresh client
//!   resumes from the operation ID;
//! - revocation during a pending receive prunes it and the revoked caller cannot receive a later
//!   send.
//!
//! **Not claimed:** `remoteCap!(msg)` / `for (x <- remoteCap)` interpreter syntax, an automatic
//! local continuation, a durable outbox, subscriptions/joins, child-grant delegation, or owner
//! rotation. The CLI has its own end-to-end test; these tests drive the same library calls.

mod common;

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rchain_casper::protocol::channel_proxy::{
    grant_term, operation_id_for_par, parse_install_reply, peek_term, receipt_term, receive_term,
    refusal_reason, render_par, resolve_anchor, revoke_term, send_term, sign_call, submit_call,
    ChannelPackage, Grant, OperationId, OperationKind,
};
use rchain_casper::protocol::client::{DeployService, GrpcDeployService};
use rchain_casper::shard_invoke::ShardOutcome;
use rchain_crypto::private_key::PrivateKey;
use rchain_crypto::signatures::secp256k1::Secp256k1;
use rchain_crypto::signatures::signatures_alg::SignaturesAlg;
use rchain_models::ast::Par;
use rchain_models::casper::protocol::casper_message::ChainDomain;
use rchain_models::rholang::RhoType::RhoNil;
use rchain_node::configuration::model::NodeConf;
use rchain_rholang::util::rev_address::RevAddress;
use rchain_shared::base16;
use reqwest::Client;

use common::{
    free_ports, rev_address_for, start_pair, temp_dir, test_runtime, wait_for_http,
    wait_for_settlement, TestNode, SECOND_VALIDATOR_PRIV_HEX, VALIDATOR_PRIV_HEX,
};

const SHARD: &str = "/root";
const CALLER_A_SEED: u8 = 0x51;
const CALLER_B_SEED: u8 = 0x52;
const POLL: Duration = Duration::from_millis(200);
const TIMEOUT: Duration = Duration::from_secs(60);

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn private(seed: u8) -> PrivateKey {
    PrivateKey::new(vec![seed; 32])
}

fn private_hex(seed: u8) -> String {
    base16::encode(&[seed; 32])
}

fn private_from_hex(hex: &str) -> PrivateKey {
    PrivateKey::new(base16::decode(hex).expect("a base16 private key"))
}

fn pubkey(seed: u8) -> Vec<u8> {
    Secp256k1
        .to_public(&private(seed))
        .expect("a fixed 32-byte scalar is a valid secp256k1 key")
        .bytes()
        .to_vec()
}

fn owner_pubkey() -> Vec<u8> {
    Secp256k1
        .to_public(&private_from_hex(VALIDATOR_PRIV_HEX))
        .expect("the target validator key")
        .bytes()
        .to_vec()
}

fn channel_network(
    dir: &std::path::Path,
    ports: &[u16],
    name: &str,
    validator_hex: &str,
    participants: &[String],
) -> NodeConf {
    let mut conf = common::standalone_conf(dir, ports, Some(validator_hex));
    conf.protocol_server.network_id = name.to_string();
    conf.protocol_client.network_id = name.to_string();
    conf.protocol_client.bootstrap.clear();
    conf.api_server.port_grpc_external = i32::from(ports[4]);
    conf.peers_discovery.port = i32::from(ports[5]);
    // One validator: propose on each admitted deploy, with the timer as the fallback for the
    // attestation path. `propose-on-deploy` is not sufficient on its own in this build.
    conf.autopropose = true;
    conf.propose_on_deploy = true;

    let validator = base16::decode(&common::validator_pubkey_hex(validator_hex))
        .expect("the validator public key");
    let validator = RevAddress::from_deployer_id(&validator).expect("the validator address");
    let mut wallets = format!("{},1000000000000\n", validator.to_base58());
    for participant in participants {
        wallets.push_str(&format!("{participant},1000000000000\n"));
    }
    std::fs::write(dir.join("wallets.txt"), wallets).expect("fund the channel participants");
    conf
}

async fn wait_for_genesis(service: &GrpcDeployService, base: &str) -> ChainDomain {
    let deadline = tokio::time::Instant::now() + TIMEOUT;
    loop {
        match service.chain_domain(SHARD).await {
            Ok(domain) => return domain,
            Err(error) => assert!(
                tokio::time::Instant::now() < deadline,
                "the node at {base} never advertised its genesis: {error:?}"
            ),
        }
        tokio::time::sleep(POLL).await;
    }
}

fn operation(
    package: &ChannelPackage,
    seed: u8,
    sequence: u64,
    kind: OperationKind,
    payload: &Par,
) -> OperationId {
    operation_id_for_par(package, &pubkey(seed), sequence, kind, payload)
        .expect("derive the operation id")
}

fn value(outcome: ShardOutcome) -> Par {
    match outcome {
        ShardOutcome::Value(value) => value,
        ShardOutcome::Error(error) => panic!("the channel call failed: {error}"),
    }
}

fn assert_reply(outcome: ShardOutcome, expected: &str) {
    let rendered = render_par(&value(outcome)).expect("the reply renders");
    assert_eq!(rendered, expected);
}

fn assert_refusal(outcome: ShardOutcome, expected: &str) -> String {
    let reply = value(outcome);
    let rendered = render_par(&reply).expect("the refusal renders");
    assert_eq!(
        refusal_reason(&reply).as_deref(),
        Some(expected),
        "the gate refused with {rendered}"
    );
    rendered
}

struct Fixture {
    source: TestNode,
    target: TestNode,
    source_dir: std::path::PathBuf,
    target_dir: std::path::PathBuf,
    target_api: GrpcDeployService,
    target_base: String,
    http: Client,
    source_domain: ChainDomain,
    package: ChannelPackage,
}

impl Fixture {
    async fn teardown(self) {
        let Fixture {
            source,
            target,
            source_dir,
            target_dir,
            ..
        } = self;
        source.shutdown().await;
        target.shutdown().await;
        let _ = std::fs::remove_dir_all(source_dir);
        let _ = std::fs::remove_dir_all(target_dir);
    }
}

async fn fixture() -> Fixture {
    let source_dir = temp_dir("channel-source");
    let target_dir = temp_dir("channel-target");
    let ports = free_ports(12);
    let (source_ports, target_ports) = ports.split_at(6);

    let target_participants = vec![
        rev_address_for(&private_hex(CALLER_A_SEED)),
        rev_address_for(&private_hex(CALLER_B_SEED)),
        rev_address_for(SECOND_VALIDATOR_PRIV_HEX),
    ];
    let source_conf = channel_network(
        &source_dir,
        source_ports,
        "channel-source",
        SECOND_VALIDATOR_PRIV_HEX,
        &[],
    );
    let target_conf = channel_network(
        &target_dir,
        target_ports,
        "channel-target",
        VALIDATOR_PRIV_HEX,
        &target_participants,
    );
    let (mut source, mut target) = start_pair(
        (&source_conf, source_ports[2], source_ports[0]),
        (&target_conf, target_ports[2], target_ports[0]),
    )
    .await;

    let source_base = format!("http://127.0.0.1:{}", source.http_port);
    let target_base = format!("http://127.0.0.1:{}", target.http_port);
    wait_for_http(&mut source, &source_base).await;
    wait_for_http(&mut target, &target_base).await;

    let source_api = GrpcDeployService::connect("127.0.0.1", source_ports[4].into(), 16 << 20)
        .await
        .expect("source deploy service");
    let target_api = GrpcDeployService::connect("127.0.0.1", target_ports[4].into(), 16 << 20)
        .await
        .expect("target deploy service");
    let source_domain = wait_for_genesis(&source_api, &source_base).await;
    let target_domain = wait_for_genesis(&target_api, &target_base).await;
    assert_ne!(source_domain, target_domain);

    let http = Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .expect("an HTTP client");

    let owner_key = private_from_hex(VALIDATOR_PRIV_HEX);
    let install_term = include_str!("../../examples/channel-proxy/OwnerGate.rho");
    let (deploy_id, outcome) = rchain_casper::protocol::channel_proxy::install_gate(
        &target_api,
        install_term,
        &owner_key,
        now_ms(),
        5_000_000,
        1,
        -1,
        SHARD,
        Some(target_domain),
        POLL,
        TIMEOUT,
    )
    .await
    .expect("submit the install deploy");
    let (uri, owner) = parse_install_reply(&value(outcome)).expect("the install reply");
    assert_eq!(owner, owner_pubkey(), "the installer is the owner");
    wait_for_settlement(&http, &target_base, &deploy_id).await;

    let package = ChannelPackage::v1(
        target_domain.to_hex(),
        SHARD,
        format!("http://127.0.0.1:{}", target_ports[4]),
        uri,
        "d2",
        Grant::ALL,
    );
    package.validate().expect("the installed package");

    Fixture {
        source,
        target,
        source_dir,
        target_dir,
        target_api,
        target_base,
        http,
        source_domain,
        package,
    }
}

/// The node's current height: a deploy anchored at genesis expires after 50 blocks, and this
/// witness makes several calls.
async fn anchor(fixture: &Fixture) -> i64 {
    resolve_anchor(&fixture.target_api, -1)
        .await
        .expect("the target advertises its height")
}

/// Submit a signed channel call, await its reply, and wait for the target to finalize the block.
async fn call(fixture: &Fixture, key: &PrivateKey, term: &str) -> ShardOutcome {
    let anchor = anchor(fixture).await;
    let deploy = sign_call(term, key, &fixture.package, now_ms(), 5_000_000, 1, anchor)
        .expect("sign the channel call");
    let deploy_id = deploy.sig.clone();
    let outcome = submit_call(&fixture.target_api, &deploy, POLL, TIMEOUT).await;
    if !matches!(outcome, ShardOutcome::Error(_)) {
        wait_for_settlement(&fixture.http, &fixture.target_base, &deploy_id).await;
    }
    outcome
}

async fn call_with_timestamp(
    fixture: &Fixture,
    key: &PrivateKey,
    term: &str,
    timestamp: i64,
) -> ShardOutcome {
    let anchor = anchor(fixture).await;
    let deploy = sign_call(term, key, &fixture.package, timestamp, 5_000_000, 1, anchor)
        .expect("sign the channel call");
    let deploy_id = deploy.sig.clone();
    let outcome = submit_call(&fixture.target_api, &deploy, POLL, TIMEOUT).await;
    if !matches!(outcome, ShardOutcome::Error(_)) {
        wait_for_settlement(&fixture.http, &fixture.target_base, &deploy_id).await;
    }
    outcome
}

#[test]
fn package_grants_and_protected_state() {
    test_runtime().block_on(async {
        let fixture = fixture().await;
        let owner = private_from_hex(VALIDATOR_PRIV_HEX);
        let caller_a = private(CALLER_A_SEED);
        let caller_b = private(CALLER_B_SEED);
        let source_key = private_from_hex(SECOND_VALIDATOR_PRIV_HEX);
        let hello = rchain_casper::protocol::channel_proxy::parse_payload_literal("\"hello\"")
            .expect("a payload");
        let nil = RhoNil::apply();

        // The package is a local handle: JSON round-trips, validates, and carries no key.
        let json = serde_json::to_string(&fixture.package).expect("serialize");
        let portable: ChannelPackage = serde_json::from_str(&json).expect("parse");
        assert_eq!(portable, fixture.package);
        assert!(!json.contains("private"), "the package carries no key");

        // Client-side grants are a convenience, not the authority.
        let mut send_only = fixture.package.clone();
        send_only.grant = Grant::SEND;
        let receive_id = operation(&send_only, CALLER_A_SEED, 90, OperationKind::Receive, &nil);
        assert!(
            receive_term(&send_only, receive_id).is_err(),
            "a send-only package refuses a receive term"
        );
        let mut receive_only = fixture.package.clone();
        receive_only.grant = Grant::RECEIVE;
        let send_id = operation(
            &receive_only,
            CALLER_A_SEED,
            91,
            OperationKind::Send,
            &hello,
        );
        assert!(
            send_term(&receive_only, send_id, &hello).is_err(),
            "a receive-only package refuses a send term"
        );

        // The owner grants A send-only and B receive+peek.
        let grant_a =
            grant_term(&fixture.package, &pubkey(CALLER_A_SEED), Grant::SEND).expect("grant term");
        assert_reply(call(&fixture, &owner, &grant_a).await, "\"granted\"");
        let grant_b = grant_term(
            &fixture.package,
            &pubkey(CALLER_B_SEED),
            Grant {
                send: false,
                receive: true,
                peek: true,
            },
        )
        .expect("grant term");
        assert_reply(call(&fixture, &owner, &grant_b).await, "\"granted\"");

        // A write-only caller can send...
        let hello_id = operation(
            &fixture.package,
            CALLER_A_SEED,
            1,
            OperationKind::Send,
            &hello,
        );
        let hello_term = send_term(&fixture.package, hello_id, &hello).expect("send term");
        assert_reply(call(&fixture, &caller_a, &hello_term).await, "\"sent\"");

        // ...but cannot read; B cannot write. Both refusals are the gate's, not the package's.
        let a_read_id = operation(
            &fixture.package,
            CALLER_A_SEED,
            2,
            OperationKind::Receive,
            &nil,
        );
        let a_read = receive_term(&fixture.package, a_read_id).expect("receive term");
        assert_refusal(
            call(&fixture, &caller_a, &a_read).await,
            "receive not granted",
        );

        let secret =
            rchain_casper::protocol::channel_proxy::parse_payload_literal("\"secret\"").unwrap();
        let b_write_id = operation(
            &fixture.package,
            CALLER_B_SEED,
            1,
            OperationKind::Send,
            &secret,
        );
        let b_write = send_term(&fixture.package, b_write_id, &secret).expect("send term");
        let rendered = assert_refusal(
            call(&fixture, &caller_b, &b_write).await,
            "send not granted",
        );
        assert!(
            !rendered.contains("secret"),
            "the refusal does not disclose the payload: {rendered}"
        );

        // Peek consumes nothing; a destructive receive consumes exactly one.
        let peek_id = operation(
            &fixture.package,
            CALLER_B_SEED,
            2,
            OperationKind::Peek,
            &nil,
        );
        let peek = peek_term(&fixture.package, peek_id).expect("peek term");
        assert_reply(call(&fixture, &caller_b, &peek).await, "\"hello\"");
        let peek_again = operation(
            &fixture.package,
            CALLER_B_SEED,
            3,
            OperationKind::Peek,
            &nil,
        );
        assert_reply(
            call(
                &fixture,
                &caller_b,
                &peek_term(&fixture.package, peek_again).expect("peek term"),
            )
            .await,
            "\"hello\"",
        );
        let take_id = operation(
            &fixture.package,
            CALLER_B_SEED,
            4,
            OperationKind::Receive,
            &nil,
        );
        assert_reply(
            call(
                &fixture,
                &caller_b,
                &receive_term(&fixture.package, take_id).expect("receive term"),
            )
            .await,
            "\"hello\"",
        );
        let empty = operation(
            &fixture.package,
            CALLER_B_SEED,
            5,
            OperationKind::Peek,
            &nil,
        );
        assert_reply(
            call(
                &fixture,
                &caller_b,
                &peek_term(&fixture.package, empty).expect("peek term"),
            )
            .await,
            "\"nil\"",
        );

        // A key with no grant at all is refused and the queue stays empty.
        let no_grant_id = operation(&fixture.package, 0x53, 1, OperationKind::Send, &hello);
        let no_grant = send_term(&fixture.package, no_grant_id, &hello).expect("send term");
        assert_refusal(call(&fixture, &source_key, &no_grant).await, "no grant");
        let still_empty = operation(
            &fixture.package,
            CALLER_B_SEED,
            6,
            OperationKind::Peek,
            &nil,
        );
        assert_reply(
            call(
                &fixture,
                &caller_b,
                &peek_term(&fixture.package, still_empty).expect("peek term"),
            )
            .await,
            "\"nil\"",
        );

        // A deploy signed for the source genesis is refused by the target at admission.
        let mut wrong_package = fixture.package.clone();
        wrong_package.genesis_hash = fixture.source_domain.to_hex();
        let wrong_id = operation(
            &wrong_package,
            CALLER_A_SEED,
            9,
            OperationKind::Send,
            &hello,
        );
        let wrong_term = send_term(&wrong_package, wrong_id, &hello).expect("send term");
        let wrong_anchor = anchor(&fixture).await;
        let wrong = sign_call(
            &wrong_term,
            &source_key,
            &wrong_package,
            now_ms(),
            5_000_000,
            1,
            wrong_anchor,
        )
        .expect("sign for the source domain");
        assert!(
            fixture.target_api.deploy(&wrong).await.is_err(),
            "the target refuses a deploy signed for another genesis"
        );
        let after_wrong = operation(
            &fixture.package,
            CALLER_B_SEED,
            7,
            OperationKind::Peek,
            &nil,
        );
        assert_reply(
            call(
                &fixture,
                &caller_b,
                &peek_term(&fixture.package, after_wrong).expect("peek term"),
            )
            .await,
            "\"nil\"",
        );

        fixture.teardown().await;
    });
}

#[test]
fn dedupe_recovery_and_revocation() {
    test_runtime().block_on(async {
        let fixture = fixture().await;
        let owner = private_from_hex(VALIDATOR_PRIV_HEX);
        let caller_a = private(CALLER_A_SEED);
        let caller_b = private(CALLER_B_SEED);
        let nil = RhoNil::apply();
        let one = rchain_casper::protocol::channel_proxy::parse_payload_literal("\"one\"")
            .expect("a payload");
        let two = rchain_casper::protocol::channel_proxy::parse_payload_literal("\"two\"")
            .expect("a payload");

        let grant_a =
            grant_term(&fixture.package, &pubkey(CALLER_A_SEED), Grant::ALL).expect("grant term");
        assert_reply(call(&fixture, &owner, &grant_a).await, "\"granted\"");
        let grant_b = grant_term(
            &fixture.package,
            &pubkey(CALLER_B_SEED),
            Grant {
                send: false,
                receive: true,
                peek: true,
            },
        )
        .expect("grant term");
        assert_reply(call(&fixture, &owner, &grant_b).await, "\"granted\"");

        // Two different signed deploys carrying the same operation ID have one effect.
        let dup_id = operation(
            &fixture.package,
            CALLER_A_SEED,
            1,
            OperationKind::Send,
            &one,
        );
        let dup_term = send_term(&fixture.package, dup_id, &one).expect("send term");
        let now = now_ms();
        assert_reply(
            call_with_timestamp(&fixture, &caller_a, &dup_term, now).await,
            "\"sent\"",
        );
        assert_reply(
            call_with_timestamp(&fixture, &caller_a, &dup_term, now + 1).await,
            "\"sent\"",
        );
        let peek_one = operation(
            &fixture.package,
            CALLER_B_SEED,
            1,
            OperationKind::Peek,
            &nil,
        );
        assert_reply(
            call(
                &fixture,
                &caller_b,
                &peek_term(&fixture.package, peek_one).expect("peek term"),
            )
            .await,
            "\"one\"",
        );

        // A duplicate receive returns the stored result and consumes nothing else.
        let take_one = operation(
            &fixture.package,
            CALLER_B_SEED,
            2,
            OperationKind::Receive,
            &nil,
        );
        assert_reply(
            call(
                &fixture,
                &caller_b,
                &receive_term(&fixture.package, take_one).expect("receive term"),
            )
            .await,
            "\"one\"",
        );
        assert_reply(
            call(
                &fixture,
                &caller_b,
                &receive_term(&fixture.package, take_one).expect("receive term"),
            )
            .await,
            "\"one\"",
        );

        // A lost reply is recovered from the effect's operation ID, from a fresh package value.
        let lost_id = operation(
            &fixture.package,
            CALLER_A_SEED,
            2,
            OperationKind::Send,
            &two,
        );
        let lost_term = send_term(&fixture.package, lost_id, &two).expect("send term");
        let lost_anchor = anchor(&fixture).await;
        let lost = sign_call(
            &lost_term,
            &caller_a,
            &fixture.package,
            now_ms(),
            5_000_000,
            1,
            lost_anchor,
        )
        .expect("sign");
        let lost_deploy_id = lost.sig.clone();
        fixture
            .target_api
            .deploy(&lost)
            .await
            .expect("the send is admitted; its reply is deliberately not read");
        wait_for_settlement(&fixture.http, &fixture.target_base, &lost_deploy_id).await;

        let json = serde_json::to_string(&fixture.package).expect("serialize");
        let fresh: ChannelPackage = serde_json::from_str(&json).expect("parse");
        let rederived = operation(&fresh, CALLER_A_SEED, 2, OperationKind::Send, &two);
        assert_eq!(
            rederived, lost_id,
            "the recorded inputs reproduce the operation id"
        );
        let lost_receipt = receipt_term(&fresh, lost_id).expect("receipt term");
        let receipt_anchor = anchor(&fixture).await;
        let deploy = sign_call(
            &lost_receipt,
            &caller_a,
            &fresh,
            now_ms(),
            5_000_000,
            1,
            receipt_anchor,
        )
        .expect("sign the receipt");
        let receipt_deploy_id = deploy.sig.clone();
        let outcome = submit_call(&fixture.target_api, &deploy, POLL, TIMEOUT).await;
        wait_for_settlement(&fixture.http, &fixture.target_base, &receipt_deploy_id).await;
        assert_reply(outcome, "\"sent\"");
        let still_lost = operation(&fresh, CALLER_B_SEED, 3, OperationKind::Peek, &nil);
        assert_reply(
            call(
                &fixture,
                &caller_b,
                &peek_term(&fresh, still_lost).expect("peek term"),
            )
            .await,
            "\"two\"",
        );
        let take_two = operation(
            &fixture.package,
            CALLER_B_SEED,
            4,
            OperationKind::Receive,
            &nil,
        );
        assert_reply(
            call(
                &fixture,
                &caller_b,
                &receive_term(&fixture.package, take_two).expect("receive term"),
            )
            .await,
            "\"two\"",
        );

        // A pending receive is pruned by revocation; a later send cannot reach the revoked key.
        let pending_id = operation(
            &fixture.package,
            CALLER_B_SEED,
            10,
            OperationKind::Receive,
            &nil,
        );
        assert_reply(
            call(
                &fixture,
                &caller_b,
                &receive_term(&fixture.package, pending_id).expect("receive term"),
            )
            .await,
            "\"pending\"",
        );
        let revoke = revoke_term(&fixture.package, &pubkey(CALLER_B_SEED)).expect("revoke term");
        assert_reply(call(&fixture, &owner, &revoke).await, "\"revoked\"");

        let revoked_receipt = receipt_term(&fixture.package, pending_id).expect("receipt term");
        let rendered = assert_refusal(call(&fixture, &caller_b, &revoked_receipt).await, "revoked");
        assert!(
            !rendered.contains("two"),
            "the revoked receipt does not disclose a payload: {rendered}"
        );
        let b_read_again = operation(
            &fixture.package,
            CALLER_B_SEED,
            11,
            OperationKind::Receive,
            &nil,
        );
        assert_refusal(
            call(
                &fixture,
                &caller_b,
                &receive_term(&fixture.package, b_read_again).expect("receive term"),
            )
            .await,
            "receive not granted",
        );

        // A's send is queued, not delivered to the revoked pending entry...
        let after = rchain_casper::protocol::channel_proxy::parse_payload_literal("\"after\"")
            .expect("a payload");
        let after_id = operation(
            &fixture.package,
            CALLER_A_SEED,
            4,
            OperationKind::Send,
            &after,
        );
        assert_reply(
            call(
                &fixture,
                &caller_a,
                &send_term(&fixture.package, after_id, &after).expect("send term"),
            )
            .await,
            "\"sent\"",
        );
        // ...B can no longer peek...
        let b_peek_again = operation(
            &fixture.package,
            CALLER_B_SEED,
            12,
            OperationKind::Peek,
            &nil,
        );
        assert_refusal(
            call(
                &fixture,
                &caller_b,
                &peek_term(&fixture.package, b_peek_again).expect("peek term"),
            )
            .await,
            "peek not granted",
        );
        // ...and A's own receive gets it exactly once.
        let a_take = operation(
            &fixture.package,
            CALLER_A_SEED,
            5,
            OperationKind::Receive,
            &nil,
        );
        assert_reply(
            call(
                &fixture,
                &caller_a,
                &receive_term(&fixture.package, a_take).expect("receive term"),
            )
            .await,
            "\"after\"",
        );

        fixture.teardown().await;
    });
}
