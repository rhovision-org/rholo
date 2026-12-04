//! The admin route driving a generalized invoke transaction on a real two-shard node.
//!
//! The participant is `examples/transactional-gate/TransactionalGate.rho`, installed on each shard
//! as an ordinary signed deploy. The caller signs the intent; the node's gateway signs the phase
//! deploys and the commit decision. This is the end-to-end surface, not the contract unit test.

mod common;

use std::time::Duration;

use rchain_casper::construct_deploy;
use rchain_casper::gateway::invoke::intent_digest;
use rchain_casper::gateway::ledger::LegRecord;
use rchain_casper::protocol::client::{DeployService, GrpcDeployService};
use rchain_casper::shard_invoke::{await_reply, signed_invoke, ShardOutcome};
use rchain_crypto::private_key::PrivateKey;
use rchain_crypto::signatures::secp256k1::Secp256k1;
use rchain_models::block_hash::BlockHash;
use rchain_models::casper::protocol::casper_message::{ChainDomain, DeployDomain};
use rchain_models::rholang::RhoType::RhoUri;
use rchain_shared::base16;
use rchain_shared::refined::ShardId;
use serde_json::{json, Value};

use common::{
    free_ports, gateway_conf, poll_json, start, temp_dir, wait_for_shards_ready, VALIDATOR_PRIV_HEX,
};

const RESOURCE: &str = "counter";

fn shard(name: &str) -> ShardId {
    ShardId::try_from(name.to_string()).expect("a shard id")
}

fn private_key(hex: &str) -> PrivateKey {
    PrivateKey::new(base16::decode(hex).expect("a private key"))
}

/// A member shard's current height, used as `valid_after` so a test deploy is not born expired.
async fn shard_height(client: &reqwest::Client, base: &str, shard_name: &str) -> i64 {
    let shards = poll_json(client, &format!("{base}/api/v1/shards"), "shards").await;
    shards["shards"]
        .as_array()
        .expect("a shard array")
        .iter()
        .find(|s| s["shardId"] == shard_name)
        .and_then(|s| s["latestBlockNumber"].as_i64())
        .unwrap_or_else(|| panic!("{shard_name} has a height"))
}

/// The deploy domain of a member shard, from the genesis identity the shard list publishes.
fn domain_for(shards: &Value, shard_name: &str) -> DeployDomain {
    let entry = shards["shards"]
        .as_array()
        .expect("a shard array")
        .iter()
        .find(|s| s["shardId"] == shard_name)
        .unwrap_or_else(|| panic!("{shard_name} is in the shard list"));
    let hash = entry["genesisHash"]
        .as_str()
        .expect("each shard publishes its genesis hash");
    let bytes: [u8; 32] = base16::decode(hash)
        .expect("a hex genesis hash")
        .try_into()
        .expect("a 32-byte genesis hash");
    DeployDomain::Chain(ChainDomain::from_genesis_hash(&BlockHash::new(bytes)))
}

/// A caller-signed intent for one invoke leg.
fn intent(
    shard_name: &str,
    target: &str,
    txn_id: &[u8],
    expected_version: i64,
    delta: i64,
    caller_key: &PrivateKey,
    caller: &rchain_crypto::public_key::PublicKey,
) -> (String, String) {
    let mut leg = LegRecord::Invoke {
        shard_id: shard(shard_name),
        target: target.to_string(),
        resource: RESOURCE.to_string(),
        expected_version,
        delta,
        caller: caller.bytes().to_vec(),
        caller_sig: Vec::new(),
    };
    let digest = intent_digest(txn_id, &leg);
    let signature = Secp256k1::sign_bytes(&digest, caller_key.bytes()).expect("sign intent");
    if let LegRecord::Invoke { caller_sig, .. } = &mut leg {
        *caller_sig = signature.clone();
    }
    (base16::encode(caller.bytes()), base16::encode(&signature))
}

async fn install_gate(
    deploy: &GrpcDeployService,
    shard_name: &str,
    domain: DeployDomain,
    valid_after: i64,
) -> String {
    let source = include_str!("../../examples/transactional-gate/TransactionalGate.rho");
    let key = private_key(VALIDATOR_PRIV_HEX);
    let signed = signed_invoke(
        source,
        &key,
        0,
        10_000_000,
        1,
        valid_after,
        shard_name,
        domain,
    )
    .expect("install deploy");
    deploy.deploy(&signed).await.expect("install accepted");
    // The install reports its URI on its own deploy id, so this waits for **that shard's**
    // inclusion rather than for a fixed channel any shard could answer.
    let outcome = await_reply(
        deploy,
        &signed.sig,
        Duration::from_millis(250),
        Duration::from_secs(60),
    )
    .await;
    let ShardOutcome::Value(uri) = outcome else {
        panic!("the gate install on {shard_name} reported no URI: {outcome:?}");
    };
    RhoUri::unapply(&uri)
        .expect("the install reports a URI")
        .to_string()
}

#[test]
fn the_admin_route_coordinates_a_generalized_transaction() {
    common::test_runtime().block_on(async {
        let dir = temp_dir("generalized-txn");
        let ports = free_ports(5);
        let http_port = ports[0];
        let mut conf = gateway_conf(&dir, &ports, VALIDATOR_PRIV_HEX);
        // The external deploy service is the one a client uses; the internal gRPC port is the
        // sync lane. Give it its own free port.
        conf.api_server.port_grpc_external = ports[4] as i32;
        let node = start(&conf, ports[2], http_port).await;
        let base = format!("http://127.0.0.1:{http_port}");
        let admin = format!("http://127.0.0.1:{}", node.admin_port);
        let client = reqwest::Client::new();
        wait_for_shards_ready(&client, &base).await;

        let shards = poll_json(&client, &format!("{base}/api/v1/shards"), "shards").await;
        let root_domain = domain_for(&shards, "/root");
        let deploy = GrpcDeployService::connect("127.0.0.1", ports[4] as i32, 16 << 20)
            .await
            .expect("connect");
        // The external gRPC listener reads replies from the *primary* shard, so this route test uses
        // one leg on `/root`. The two-shard coordinator path is covered by
        // `casper/tests/gateway_generalized.rs`, which has a per-shard reply router.
        let root_height = shard_height(&client, &base, "/root").await;
        let root_uri = install_gate(&deploy, "/root", root_domain.clone(), root_height).await;

        let caller_key = construct_deploy::default_sec2();
        let caller = construct_deploy::default_pub2().unwrap();
        let txn_id = b"gen-admin";
        let (root_caller, root_sig) =
            intent("/root", &root_uri, txn_id, 0, 5, &caller_key, &caller);
        let body = json!({
            "txnId": base16::encode(txn_id),
            "legs": [
                {
                    "shardId": "/root", "kind": "invoke", "target": root_uri,
                    "resource": RESOURCE, "expectedVersion": 0, "delta": 5,
                    "caller": root_caller, "callerSignature": root_sig
                }
            ]
        });
        let resp = client
            .post(format!("{admin}/api/v1/txn"))
            .json(&body)
            .send()
            .await
            .expect("POST /api/v1/txn");
        assert_eq!(resp.status(), 200);
        let record: Value = resp.json().await.expect("record json");
        assert_eq!(record["state"], "committed", "{record}");
        assert_eq!(record["votes"].as_array().unwrap().len(), 1);

        // The committed record is the route's receipt. The gate's applied state is asserted by the
        // per-shard suites (`casper/tests/gateway_generalized.rs` and `generalized_txn.rs`), which
        // have a per-shard reply router; the external gRPC listener reads only the primary shard and
        // is not a general per-shard read surface.

        // A re-submitted terminal transaction returns the same receipt.
        let again: Value = client
            .post(format!("{admin}/api/v1/txn"))
            .json(&body)
            .send()
            .await
            .expect("re-run")
            .json()
            .await
            .expect("record json");
        assert_eq!(again, record);

        node.shutdown().await;
        let _ = std::fs::remove_dir_all(&dir);
    });
}
