//! **D-3: a wiped non-primary shard joins from the bootstrap's certificate.**
//!
//! The checkpoint certificate, not the fringe, is what pins a shard identity in the sync protocol
//! (`Checkpoint.shard_id`). A multi-shard node that loses its child shard must therefore fetch the
//! **child's** certificate, verify it against the child's genesis bonds, and sync the fringe anchored
//! at that certificate.
//!
//! This test is the reproduction for the gap recorded at
//! `docs/src/formal/cross-shard-transactions.md` (per-shard bootstrap deferred). **Observed
//! pre-fix (2026-12-03):** setup refuses before any sync is attempted —
//!
//! ```text
//! shard '/root' has no local chain and LFS sync is not shard-aware; start the node with
//! --standalone (genesis master) or give this shard existing state
//! ```
//!
//! The refusal is at `node/src/runtime/node_runtime.rs:2183`; see
//! `spec/audit/runbooks/d3-per-shard-bootstrap-20261203.md`. Behind it, the checkpoint surfaces
//! resolve to the primary (`node/src/api/shard_routing.rs`), so both must be fixed. It is ignored
//! until the shard-aware checkpoint route and the relaxed guard land.
//!
//! Run it directly:
//!
//! ```text
//! cargo test -p rchain-node --test shard_join -- --ignored --nocapture
//! ```

mod common;

use std::time::Duration;

use rchain_casper::protocol::client::{DeployRuntime, GrpcDeployService};
use rchain_comm::peer_node::{NodeIdentifier, PeerNode};
use rchain_crypto::private_key::PrivateKey;
use rchain_node::runtime::node_environment;
use rchain_shared::base16;
use rchain_shared::refined::Port;
use serde_json::Value;

use common::{free_ports, gateway_conf, temp_dir, test_runtime, VALIDATOR_PRIV_HEX};

const CHILD: &str = "/root/child";

/// The child shard's height as the node reports it on `GET /api/v1/shards`.
async fn shard_height(client: &reqwest::Client, base: &str, shard: &str) -> Option<i64> {
    let value: Value = client
        .get(format!("{base}/api/v1/shards"))
        .send()
        .await
        .ok()?
        .json()
        .await
        .ok()?;
    value["shards"]
        .as_array()?
        .iter()
        .find(|row| row["shardId"].as_str() == Some(shard))?
        .get("latestBlockNumber")?
        .as_i64()
}

async fn wait_for_shard_height(
    client: &reqwest::Client,
    base: &str,
    shard: &str,
    at_least: i64,
    timeout: Duration,
) -> i64 {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        if let Some(height) = shard_height(client, base, shard).await {
            if height >= at_least {
                return height;
            }
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "{shard} never reached height {at_least} on {base}"
        );
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
}

/// **A second, empty member of both shards joins the bootstrap.** The joiner has the same shard
/// descriptors (so the same genesis identities), no validator key, and a checkpoint source pointing
/// at the bootstrap's client port. The root lane is expected to work today; the child lane is the
/// assertion this test exists for.
#[test]
#[ignore = "D-3 reproduction: a multi-shard non-standalone shard with no local chain is refused before sync; enable after the shard-aware fix"]
fn a_wiped_child_shard_joins_from_the_bootstraps_child_certificate() {
    test_runtime().block_on(async {
        let dir_a = temp_dir("shard-join-a");
        let dir_b = temp_dir("shard-join-b");
        // A and B each need http, admin-http, grpc-internal, protocol, grpc-external, discovery.
        let ports = free_ports(12);
        let a_ports = &ports[0..6];
        let b_ports = &ports[6..12];

        let mut conf_a = gateway_conf(&dir_a, a_ports, VALIDATOR_PRIV_HEX);
        conf_a.api_server.port_grpc_external = a_ports[4] as i32;
        conf_a.peers_discovery.port = a_ports[5] as i32;

        // **The bootstrap's identity before it starts.** `node_environment::create` is idempotent:
        // it generates the TLS pair on the first call and the node's own setup re-reads it, so the
        // joiner can be configured with the id the bootstrap will actually present.
        let a_id: NodeIdentifier =
            node_environment::create(&conf_a).expect("bootstrap node environment");

        let mut conf_b = gateway_conf(&dir_b, b_ports, VALIDATOR_PRIV_HEX);
        conf_b.standalone = false;
        conf_b.dev_mode = false;
        conf_b.propose_on_deploy = false;
        conf_b.casper.validator_private_key = None;
        conf_b.casper.checkpoint_source = Some(format!("http://127.0.0.1:{}", a_ports[0]));
        conf_b.protocol_client.bootstrap = vec![PeerNode::from(
            a_id,
            "127.0.0.1".to_string(),
            Port::new(a_ports[3]),
            Port::new(a_ports[5]),
        )];
        conf_b.api_server.port_grpc_external = b_ports[4] as i32;
        conf_b.peers_discovery.port = b_ports[5] as i32;

        let a_http = format!("http://127.0.0.1:{}", a_ports[0]);
        let b_http = format!("http://127.0.0.1:{}", b_ports[0]);
        let client = reqwest::Client::new();
        let key = PrivateKey::new(base16::decode(VALIDATOR_PRIV_HEX).expect("validator key"));

        let (a, b) = common::start_pair_after(
            (&conf_a, a_ports[2], a_ports[0]),
            || async {
                // Both shards reach genesis, then a deploy advances the child so its checkpoint is
                // more than the genesis fringe.
                wait_for_shard_height(&client, &a_http, CHILD, 1, Duration::from_secs(60)).await;
                let deploy = GrpcDeployService::connect("127.0.0.1", a_ports[4] as i32, 16 << 20)
                    .await
                    .expect("deploy gRPC");
                let rho = dir_a.join("child.rho");
                std::fs::write(&rho, "@\"child-height\"!(1)\n").expect("write child deploy");
                DeployRuntime::deploy_file_program(
                    &deploy,
                    1_000_000,
                    1,
                    -1,
                    &key,
                    rho.to_str().expect("rho path"),
                    CHILD,
                    // No explicit pin: the child shard's deploy service reports its own genesis
                    // identity, and this deploy is signed for exactly that shard.
                    None,
                )
                .await
                .expect("child deploy accepted");
                wait_for_shard_height(&client, &a_http, CHILD, 2, Duration::from_secs(60)).await;
            },
            (&conf_b, b_ports[2], b_ports[0]),
        )
        .await;

        // The root lane is the working half; the child lane is the reproduction.
        wait_for_shard_height(&client, &b_http, "/root", 1, Duration::from_secs(120)).await;
        let child =
            wait_for_shard_height(&client, &b_http, CHILD, 2, Duration::from_secs(120)).await;
        assert!(
            child >= 2,
            "the wiped child shard must catch up from the bootstrap's child certificate"
        );

        let _ = a;
        b.shutdown().await;
        let _ = std::fs::remove_dir_all(&dir_a);
        let _ = std::fs::remove_dir_all(&dir_b);
    });
}
