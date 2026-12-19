//! The OCapN membrane's attenuation, bounds, revocation and failure isolation (A5 slice 2, #713).
//!
//! The listener tests cover the bridge's happy path and its per-capability share. This file covers
//! the controls added on top:
//!
//! * the **published** ERTP object exposes exactly its two documented arms, and a denied method is
//!   refused before a deploy is submitted;
//! * a **returned** object keeps its contract's own arms — the attenuation claim is about the
//!   published surface, not a guessed per-kind map that would fail closed on a legitimate arm;
//! * an operator **revocation** stops new calls on a facet while finalized chain state stays
//!   readable, and revoking the whole bridge stops every facet;
//! * native deploys work with **every CapTP listener disabled**, which is D5's "native applications
//!   remain usable with all gateways off".
//!
//! The numeric budget tests live beside the implementation in `node/src/api/ocapn.rs`; they need no
//! node and must stay deterministic.

mod common;

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use rchain_casper::protocol::client::{
    build_par, DeployRuntime, DeployService, GrpcDeployService, GrpcProposeService, Name,
    ProposeService,
};
use rchain_crypto::private_key::PrivateKey;
use rchain_models::casper::protocol::deploy_service::{BlocksQuery, DataAtNameQuery};
use rchain_node::api::ocapn::ERTP_SWISS;
use rchain_ocapn::bootstrap::Bootstrap;
use rchain_ocapn::captp::{Deliver, Desc};
use rchain_ocapn::conn::{Identity, Session};
use rchain_ocapn::locator::PeerLocator;
use rchain_ocapn::netlayer::Netlayer;
use rchain_ocapn::syrup::Value;
use rchain_ocapn::tcp_testing_only::TcpTestingOnly;
use rchain_shared::base16;

use common::{deploy_conf, free_ports, temp_dir, test_runtime, VALIDATOR_PRIV_HEX};

/// The timeout for a refusal. A refused delivery is answered immediately; an admitted one becomes a
/// deploy's reply, which can take up to the bridge's 30 s `CHAIN_REPLY_TIMEOUT`. Five seconds is
/// therefore both a useful wait and the observable that **no deploy was submitted**.
const REFUSAL_TIMEOUT: Duration = Duration::from_secs(5);

/// **The per-capability share is one deploy per second**, so a second call on the same capability
/// inside that second is refused by the share rather than by the thing under test. On a fast runner
/// a deploy and its block can complete inside the refill window, so same-capability repeats wait it
/// out explicitly rather than relying on block latency.
async fn wait_for_capability_share() {
    tokio::time::sleep(Duration::from_millis(1_100)).await;
}

async fn wait_for_ocapn(port: u16) {
    for _ in 0..300 {
        if tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .is_ok()
        {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("the OCapN listener on 127.0.0.1:{port} never came up");
}

async fn wait_for_genesis(base: &str) {
    let client = reqwest::Client::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    loop {
        if let Ok(resp) = client.get(format!("{base}/api/blocks")).send().await {
            if resp.status().is_success() {
                if let Ok(serde_json::Value::Array(blocks)) = resp.json::<serde_json::Value>().await
                {
                    if !blocks.is_empty() {
                        return;
                    }
                }
            }
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "genesis never appeared: {base}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

fn locator(port: u16) -> PeerLocator {
    PeerLocator {
        designator: "rnode".to_string(),
        transport: "tcp-testing-only".to_string(),
        hints: BTreeMap::from([
            ("host".to_string(), "127.0.0.1".to_string()),
            ("port".to_string(), port.to_string()),
        ]),
    }
}

async fn dial_node(port: u16) -> Session {
    let dialer = TcpTestingOnly::bind("127.0.0.1:0")
        .await
        .expect("bind the dialing side");
    let connection = dialer
        .new_outgoing_connection(&locator(port))
        .await
        .expect("dial the node");
    let identity = Identity::fresh(locator(0)).expect("a session key");
    Session::dial(connection, &identity, Arc::new(Bootstrap::default()))
        .await
        .expect("the node should complete the handshake")
}

async fn fetch(client: &mut Session, swiss: &[u8]) -> Desc {
    let request = Deliver {
        to: Desc::Export(0u64.into()),
        args: vec![Value::Symbol("fetch".into()), Value::Bytes(swiss.to_vec())],
        answer_pos: None,
        resolve_me_desc: Some(Desc::ImportObject(0u64.into())),
    };
    client
        .send_message(&request.to_syrup())
        .await
        .expect("send the fetch");
    let reply = client
        .recv_message()
        .await
        .expect("read the fetch reply")
        .expect("a reply");
    let delivered = Deliver::from_syrup(&reply).expect("a delivery");
    assert_eq!(
        delivered.args[0],
        Value::Symbol("fulfill".into()),
        "the fetch was refused: {delivered:?}"
    );
    match Desc::from_syrup(&delivered.args[1]).expect("a descriptor") {
        Desc::ImportObject(position) => Desc::Export(position),
        other => panic!("expected a descriptor for the object, got {other:?}"),
    }
}

/// Read one reply, in either shape a break can arrive in — wrapped in a delivery, or as the bare
/// `[<break> reason]` record. The listener tests learned this the hard way.
async fn read_reply(client: &mut Session) -> (String, Value) {
    let reply = client
        .recv_message()
        .await
        .expect("read the reply")
        .expect("a reply, not a closed connection");
    let (label, detail) = match Deliver::from_syrup(&reply) {
        Ok(delivered) => (
            delivered.args.first().cloned(),
            delivered.args.get(1).cloned(),
        ),
        Err(_) => match &reply {
            Value::Record(fields) => (fields.first().cloned(), fields.get(1).cloned()),
            other => panic!("neither a delivery nor a record: {other:?}"),
        },
    };
    match label {
        Some(Value::Symbol(label)) => (label, detail.expect("a reply detail")),
        other => panic!("the reply has no symbol label: {other:?}"),
    }
}

async fn deliver_and_expect_break(
    client: &mut Session,
    capability: &Desc,
    args: Vec<Value>,
) -> String {
    let call = Deliver {
        to: capability.clone(),
        args,
        answer_pos: None,
        resolve_me_desc: Some(Desc::ImportObject(1u64.into())),
    };
    client
        .send_message(&call.to_syrup())
        .await
        .expect("send the call");
    let (label, detail) = tokio::time::timeout(REFUSAL_TIMEOUT, read_reply(client))
        .await
        .expect(
            "the refusal must arrive promptly; a submitted deploy would wait up to 30 s for its reply",
        );
    assert_eq!(
        label, "break",
        "expected a refusal, got a fulfilment: {detail:?}"
    );
    format!("{detail:?}")
}

async fn deliver_and_read(client: &mut Session, capability: &Desc, args: Vec<Value>) -> Value {
    let call = Deliver {
        to: capability.clone(),
        args,
        answer_pos: None,
        resolve_me_desc: Some(Desc::ImportObject(1u64.into())),
    };
    client
        .send_message(&call.to_syrup())
        .await
        .expect("send the call");
    let (label, detail) = read_reply(client).await;
    assert_eq!(label, "fulfill", "the call was refused: {detail:?}");
    detail
}

async fn call_many(client: &mut Session, capability: &Desc, method: &str) -> Vec<Desc> {
    let args = vec![Value::Symbol(method.to_string())];
    let reply = deliver_and_read(client, capability, args).await;
    match &reply {
        Value::List(descriptors) => descriptors
            .iter()
            .map(|d| match Desc::from_syrup(d).expect("a descriptor") {
                Desc::ImportObject(position) => Desc::Export(position),
                other => panic!("expected a descriptor, got {other:?}"),
            })
            .collect(),
        other => panic!("`{method}` answered {other:?}, not descriptors"),
    }
}

async fn call(client: &mut Session, capability: &Desc, method: &str, extra: &[Value]) -> Desc {
    let mut args = vec![Value::Symbol(method.to_string())];
    args.extend_from_slice(extra);
    let reply = deliver_and_read(client, capability, args).await;
    match &reply {
        Value::Record(_) => match Desc::from_syrup(&reply).expect("a descriptor") {
            Desc::ImportObject(position) => Desc::Export(position),
            other => panic!("`{method}` answered {other:?}, not a descriptor"),
        },
        other => panic!("`{method}` answered {other:?}, not one descriptor"),
    }
}

async fn call_value(client: &mut Session, capability: &Desc, method: &str) -> Value {
    let args = vec![Value::Symbol(method.to_string())];
    deliver_and_read(client, capability, args).await
}

fn assert_empty_nat_balance(reply: &Value) {
    fn tagged_tuple(value: &Value) -> &[Value] {
        let Value::Record(parts) = value else {
            panic!("expected a tagged tuple, got {value:?}");
        };
        let [Value::Symbol(label), Value::Symbol(tag), Value::List(fields)] = parts.as_slice()
        else {
            panic!("expected a tagged tuple, got {value:?}");
        };
        assert_eq!(label, "desc:tagged");
        assert_eq!(tag, "rho:tuple");
        fields
    }

    let [Value::Bool(true), amount] = tagged_tuple(reply) else {
        panic!("expected a successful purse balance, got {reply:?}");
    };
    let [brand, value] = tagged_tuple(amount) else {
        panic!("expected a branded amount, got {amount:?}");
    };
    assert!(
        matches!(Desc::from_syrup(brand), Ok(Desc::ImportObject(_))),
        "the brand must be a capability descriptor: {brand:?}"
    );
    assert_eq!(
        value,
        &Value::Int(0.into()),
        "the fresh purse must be empty"
    );
}

/// The chain's current `latestBlockNumber`, the observable for "was a deploy submitted?".
async fn height(base: &str) -> i64 {
    reqwest::Client::new()
        .get(format!("{base}/api/status"))
        .send()
        .await
        .expect("status request")
        .json::<serde_json::Value>()
        .await
        .expect("status json")
        .get("latestBlockNumber")
        .and_then(|n| n.as_i64())
        .unwrap_or(-1)
}

async fn revoke(admin_base: &str, body: serde_json::Value) {
    let response = reqwest::Client::new()
        .post(format!("{admin_base}/api/v1/ocapn/revoke"))
        .json(&body)
        .send()
        .await
        .expect("the revocation request");
    assert!(
        response.status().is_success(),
        "the revocation was refused: {}",
        response.status()
    );
}

/// Configure a standalone node with the OCapN listener on `ports[5]` and propose-on-deploy, so a
/// bridged deploy lands without a separate proposer. Returns after genesis.
fn membrane_conf(
    dir: &std::path::Path,
    ports: &[u16],
) -> rchain_node::configuration::model::NodeConf {
    let mut conf = deploy_conf(dir, ports);
    conf.api_server.ocapn_listen = Some(format!("127.0.0.1:{}", ports[5]));
    // The bridge signs with the node's deployer key and needs a block to carry the deploy.
    conf.dev_mode = true;
    conf.dev.deployer_private_key = Some(VALIDATOR_PRIV_HEX.to_string());
    conf.propose_on_deploy = true;
    conf
}

/// **The published ERTP object exposes exactly its two documented arms**, and a denied method is
/// refused before any deploy: the refusal arrives promptly, names the capability and the allowed set,
/// and the chain's height does not move.
#[test]
fn a_denied_method_is_refused_before_a_deploy_and_names_the_allowlist() {
    let dir = temp_dir("ocapn-membrane-attenuation");
    let ports = free_ports(6);
    let conf = membrane_conf(&dir, &ports);

    test_runtime().block_on(async {
        let node = common::start(&conf, ports[2], ports[0]).await;
        let base = format!("http://127.0.0.1:{}", ports[0]);
        wait_for_ocapn(ports[5]).await;
        wait_for_genesis(&base).await;

        let mut client = dial_node(ports[5]).await;
        let ertp = fetch(&mut client, ERTP_SWISS).await;
        let before = height(&base).await;

        let reason = deliver_and_expect_break(
            &mut client,
            &ertp,
            vec![Value::Symbol("transfer".to_string())],
        )
        .await;
        assert!(
            reason.contains("rho:rchain:ertp") && reason.contains("makeIssuerKit"),
            "the refusal names the capability and the allowed set: {reason}"
        );
        assert!(
            !reason.contains("transfer"),
            "and does not echo the peer's denied method: {reason}"
        );

        // The same rule for a method that would close its Rholang literal: the allowlist refuses it
        // before the builder, so the signable-term path is never reached.
        let reason = deliver_and_expect_break(
            &mut client,
            &ertp,
            vec![Value::Symbol("getRevIssuer\" | Nil".to_string())],
        )
        .await;
        assert!(
            reason.contains("makeIssuerKit"),
            "a quote-bearing method is still just a denied method: {reason}"
        );

        // No deploy was submitted, so nothing proposed: give a stray block every chance to appear.
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!(
            height(&base).await,
            before,
            "a denied method must not submit a deploy or move the chain"
        );

        drop(client);
        node.shutdown().await;
    });
    let _ = std::fs::remove_dir_all(&dir);
}

/// **A returned object keeps its contract's own arms.** The published surface is attenuated; the
/// issuer the node returns is a different capability, and its `getAmountMath` and `makeEmptyPurse`
/// arms still work. The claim is deliberately not "every returned object is mapped to a static
/// allowlist" — that map would drift with ERTP and fail closed on a legitimate arm.
#[test]
fn a_returned_issuer_answers_its_own_arms() {
    let dir = temp_dir("ocapn-membrane-returned");
    let ports = free_ports(6);
    let conf = membrane_conf(&dir, &ports);

    test_runtime().block_on(async {
        let node = common::start(&conf, ports[2], ports[0]).await;
        let base = format!("http://127.0.0.1:{}", ports[0]);
        wait_for_ocapn(ports[5]).await;
        wait_for_genesis(&base).await;

        let mut client = dial_node(ports[5]).await;
        let ertp = fetch(&mut client, ERTP_SWISS).await;
        let kit = call_many(&mut client, &ertp, "makeIssuerKit").await;
        assert_eq!(
            kit.len(),
            3,
            "a kit is a brand, a mint and an issuer: {kit:?}"
        );
        let issuer = kit[2].clone();

        let amount_math = call(&mut client, &issuer, "getAmountMath", &[]).await;
        assert!(
            matches!(&amount_math, Desc::Export(_)),
            "an issuer returns its amountMath: {amount_math:?}"
        );
        wait_for_capability_share().await;
        let purse = call(&mut client, &issuer, "makeEmptyPurse", &[]).await;
        let amount = call_value(&mut client, &purse, "getCurrentAmount").await;
        assert_empty_nat_balance(&amount);

        drop(client);
        node.shutdown().await;
    });
    let _ = std::fs::remove_dir_all(&dir);
}

/// **A revoked facet refuses new calls; finalized state and already-returned capabilities stay
/// readable.** Revoking the published ERTP name stops the top-level call but not a purse the peer was
/// already handed; revoking all stops that too. The chain's existing blocks remain readable.
#[test]
fn a_revoked_facet_refuses_new_operations_while_finalized_state_stays_readable() {
    let dir = temp_dir("ocapn-membrane-revocation");
    let ports = free_ports(6);
    let conf = membrane_conf(&dir, &ports);

    test_runtime().block_on(async {
        let node = common::start(&conf, ports[2], ports[0]).await;
        let base = format!("http://127.0.0.1:{}", ports[0]);
        let admin = format!("http://127.0.0.1:{}", ports[1]);
        wait_for_ocapn(ports[5]).await;
        wait_for_genesis(&base).await;

        let mut client = dial_node(ports[5]).await;
        let ertp = fetch(&mut client, ERTP_SWISS).await;
        let kit = call_many(&mut client, &ertp, "makeIssuerKit").await;
        let issuer = kit[2].clone();
        let purse = call(&mut client, &issuer, "makeEmptyPurse", &[]).await;
        // The kit and purse creations spent the session burst. Then confirm the purse answers
        // before the revocation, so the capability really is held.
        wait_for_capability_share().await;
        let amount = call_value(&mut client, &purse, "getCurrentAmount").await;
        assert_empty_nat_balance(&amount);

        revoke(
            &admin,
            serde_json::json!({ "capability": "rho:rchain:ertp" }),
        )
        .await;

        let before = height(&base).await;
        let reason = deliver_and_expect_break(
            &mut client,
            &ertp,
            vec![Value::Symbol("makeIssuerKit".to_string())],
        )
        .await;
        assert!(
            reason.contains("revoked") && reason.contains("rho:rchain:ertp"),
            "the refusal names the revocation and the facet: {reason}"
        );
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!(
            height(&base).await,
            before,
            "a revoked facet must not submit a deploy"
        );

        // A purse the peer already holds is a different facet; revoking the published name does not
        // reach back into it, and the chain it lives on is untouched. This is its second call, so
        // wait out its capability share first.
        wait_for_capability_share().await;
        let amount = call_value(&mut client, &purse, "getCurrentAmount").await;
        assert_empty_nat_balance(&amount);

        // Revoke everything: now the purse is refused too.
        revoke(&admin, serde_json::json!({ "all": true })).await;
        let reason = deliver_and_expect_break(
            &mut client,
            &purse,
            vec![Value::Symbol("getCurrentAmount".to_string())],
        )
        .await;
        assert!(
            reason.contains("revoked"),
            "revoke-all refuses every facet: {reason}"
        );

        // **Finalized state stays readable**: the blocks route still answers and names a block.
        let blocks: serde_json::Value = reqwest::Client::new()
            .get(format!("{base}/api/blocks"))
            .send()
            .await
            .expect("blocks request")
            .json()
            .await
            .expect("blocks json");
        assert!(
            blocks.as_array().is_some_and(|blocks| !blocks.is_empty()),
            "revocation must not hide finalized blocks: {blocks:?}"
        );

        // And the listing reports the whole-bridge revocation.
        let listed: serde_json::Value = reqwest::Client::new()
            .get(format!("{admin}/api/v1/ocapn/revocations"))
            .send()
            .await
            .expect("revocations request")
            .json()
            .await
            .expect("revocations json");
        assert_eq!(listed["all"], serde_json::json!(true), "{listed:?}");

        drop(client);
        node.shutdown().await;
    });
    let _ = std::fs::remove_dir_all(&dir);
}

/// **Native deploys work with every CapTP listener disabled** (D5's failure-isolation clause). The
/// node binds no OCapN transport and the dial route is off; an ordinary signed deploy still lands in
/// a block and its datum is readable.
#[test]
fn native_deploys_succeed_with_every_captp_listener_disabled() {
    let dir = temp_dir("ocapn-membrane-native-path");
    let ports = free_ports(5); // [http, admin-http, grpc-internal, protocol, grpc-external]
    let conf = deploy_conf(&dir, &ports);
    assert!(conf.api_server.ocapn_listen.is_none());
    assert!(conf.api_server.ocapn_listen_unix.is_none());
    assert!(conf.api_server.ocapn_listen_noise.is_none());
    assert!(conf.api_server.ocapn_listen_websocket.is_none());
    assert!(!conf.api_server.enable_ocapn_dial);

    test_runtime().block_on(async {
        let node = common::start(&conf, ports[2], ports[0]).await;
        let base = format!("http://127.0.0.1:{}", ports[0]);
        wait_for_genesis(&base).await;

        let rho = dir.join("hello.rho");
        std::fs::write(&rho, "@\"hello\"!(\"world\")\n").expect("write rho source");
        let deploy = GrpcDeployService::connect("127.0.0.1", ports[4] as i32, 16 * 1024 * 1024)
            .await
            .expect("deploy gRPC");
        DeployRuntime::deploy_file_program(
            &deploy,
            1_000_000,
            1,
            -1,
            &PrivateKey::new(base16::decode(VALIDATOR_PRIV_HEX).expect("decode key")),
            rho.to_str().expect("rho path"),
            "/root",
            None,
        )
        .await
        .expect("deploy accepted");

        let propose = GrpcProposeService::connect("127.0.0.1", ports[2] as i32, 16 * 1024 * 1024)
            .await
            .expect("propose gRPC");
        propose
            .propose(false)
            .await
            .expect("propose produced a block");

        let blocks = deploy
            .get_blocks(&BlocksQuery { depth: 5 })
            .await
            .expect("blocks");
        assert!(
            blocks.contains("block 1"),
            "the deploy's block is missing:\n{blocks}"
        );

        let query = build_par(&Name::PubName("\"hello\"".to_string())).expect("query name");
        let data = deploy
            .listen_for_data_at_name(&DataAtNameQuery {
                depth: 5,
                name: query,
            })
            .await
            .expect("datum read");
        let world = build_par(&Name::PubName("\"world\"".to_string())).expect("world datum");
        assert!(
            data.iter().any(|d| d.post_block_data.contains(&world)),
            "the deployed send is not observable: {data:?}"
        );

        node.shutdown().await;
    });
    let _ = std::fs::remove_dir_all(&dir);
}
