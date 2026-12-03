//! **D-3: a wiped non-primary shard joins from the bootstrap's certificate.**
//!
//! The checkpoint certificate, not the fringe, is what pins a shard identity in the sync protocol
//! (`Checkpoint.shard_id`). A multi-shard node that loses its child shard must therefore fetch the
//! **child's** certificate, verify it against the child's genesis bonds, and sync the fringe anchored
//! at that certificate.
//!
//! The reproduction is the review record: before the fix, setup refused before any sync was
//! attempted —
//!
//! ```text
//! shard '/root' has no local chain and LFS sync is not shard-aware; start the node with
//! --standalone (genesis master) or give this shard existing state
//! ```
//!
//! The guard is now relaxed when a checkpoint source or bootstrap seed exists, and the checkpoint
//! surfaces are shard-aware (`?shardId=`).
//!
//! **The topology is two nodes, with the certificate made deterministic by the bond set.**
//! * **A** — genesis master, member of `/root` and `/root/child`, and the **sole** bonded validator
//!   (100 of 100 on each shard). Because `autopropose` is on and a dev dummy deployer key is set, A
//!   produces and finalizes on its own (the configuration
//!   `deploy_lifespan::a_lone_validator_with_autopropose_produces_and_finalises` pins), each lane's
//!   collector signs a 100-of-100 certificate, and the shard-aware route serves it. There is no
//!   second attestation to race.
//! * **B** — the wiped, unbonded joiner under test: the same shard descriptors (the same genesis
//!   identities and one-bond trust anchor), no validator key, A as the protocol seed and the
//!   checkpoint source.
//!
//! A second bonded validator was the earlier shape; with two 100-stake bonds neither lane reliably
//! collected both attestations on a live tip, so the certificate was a liveness race rather than an
//! assertion. The single-validator configuration is what the finality rules (Law 14a, Law 104)
//! already say is quorate.
//!
//! Run it directly:
//!
//! ```text
//! cargo test -p rchain-node --test shard_join -- --nocapture
//! ```

mod common;

use std::sync::Arc;
use std::time::Duration;

use rchain_comm::peer_node::{NodeIdentifier, PeerNode};
use rchain_models::casper::protocol::casper_message::ChainDomain;
use rchain_node::runtime::node_environment;
use rchain_shared::refined::Port;
use serde_json::Value;

use common::{
    free_ports, gateway_conf, gateway_joiner_conf, temp_dir, test_runtime, VALIDATOR_PRIV_HEX,
};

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
    log: Option<&common::RecordingLog>,
) -> i64 {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        if let Some(height) = shard_height(client, base, shard).await {
            if height >= at_least {
                return height;
            }
        }
        if tokio::time::Instant::now() >= deadline {
            let tail = log.map(|log| {
                log.messages()
                    .into_iter()
                    .rev()
                    .take(40)
                    .collect::<Vec<_>>()
            });
            panic!("{shard} never reached height {at_least} on {base}; log tail: {tail:?}");
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
}

/// Poll the bootstrap's **shard-aware** checkpoint route until it serves a certificate, returning
/// the anchor height the certificate names. If it never arrives, the failure names the bootstrap's
/// own refusal rather than leaving the joiner's sync to time out.
async fn wait_for_certificate(
    client: &reqwest::Client,
    base: &str,
    shard: &str,
    timeout: Duration,
    log: Option<&common::RecordingLog>,
) -> i64 {
    let url = format!("{base}/api/v1/checkpoint?shardId={shard}");
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        let last = match client.get(&url).send().await {
            Ok(response) if response.status().is_success() => {
                let certificate: Value = response.json().await.unwrap_or(Value::Null);
                return certificate["checkpoint"]["anchorHeight"]
                    .as_i64()
                    .expect("the served certificate names its anchor height");
            }
            Ok(response) => format!(
                "status {}: {}",
                response.status(),
                response.text().await.unwrap_or_default()
            ),
            Err(error) => error.to_string(),
        };
        if tokio::time::Instant::now() >= deadline {
            let tail: Vec<String> = log
                .map(|log| {
                    log.messages()
                        .into_iter()
                        .filter(|m| {
                            m.contains("finaliz")
                                || m.contains("attest")
                                || m.contains("fringe")
                                || m.contains("checkpoint")
                                || m.contains("catch")
                                || m.contains("window")
                                || m.contains("validat")
                        })
                        .rev()
                        .take(60)
                        .collect()
                })
                .unwrap_or_default();
            panic!("the bootstrap never served a certificate for {shard}: {last}; log: {tail:?}");
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

/// **A shard's genesis identity**, as the node reports it on `GET /api/v1/shards` (D-1's public
/// surface). A deploy for a non-primary shard must be signed in *that* shard's domain; the joiner
/// must also report the same identity it restored.
async fn wait_for_shard_genesis(
    client: &reqwest::Client,
    base: &str,
    shard: &str,
    timeout: Duration,
) -> ChainDomain {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        let mut domain = None;
        if let Ok(response) = client.get(format!("{base}/api/v1/shards")).send().await {
            if let Ok(value) = response.json::<Value>().await {
                if let Some(hex) = value["shards"]
                    .as_array()
                    .and_then(|rows| {
                        rows.iter()
                            .find(|row| row["shardId"].as_str() == Some(shard))
                    })
                    .and_then(|row| row.get("genesisHash"))
                    .and_then(|hash| hash.as_str())
                    .filter(|hex| !hex.is_empty())
                {
                    domain = ChainDomain::from_hex(hex).ok();
                }
            }
        }
        if let Some(domain) = domain {
            return domain;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "{shard} never reported a genesis identity on {base}"
        );
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
}

/// What the master's routes reported before the joiner started. Captured by the staged readiness
/// closure (which runs while the heavyweight node lock is held) and read by the assertions.
#[derive(Clone, Copy, Debug)]
struct Served {
    root_anchor: i64,
    child_anchor: i64,
    root_genesis: ChainDomain,
    child_genesis: ChainDomain,
}

/// **A wiped, unbonded member of both shards joins from the certificates a sole validator finalized.**
#[test]
fn a_wiped_child_shard_joins_from_the_bootstraps_child_certificate() {
    test_runtime().block_on(async {
        let dir_a = temp_dir("shard-join-a");
        let dir_b = temp_dir("shard-join-b");
        // Each node needs http, admin-http, grpc-internal, protocol, grpc-external, discovery.
        let ports = free_ports(12);
        let a_ports = &ports[0..6];
        let b_ports = &ports[6..12];

        // **A is the sole bonded validator, and that is what makes the certificate deterministic.**
        // `gateway_conf` bonds A's key at 100 on both shards; `autopropose` + a dev dummy deployer
        // key keeps both lanes producing and finalizing on their own (Law 14a's strict supermajority
        // is 100 of 100), so each lane's collector adopts a quorate certificate.
        let mut conf_a = gateway_conf(&dir_a, a_ports, VALIDATOR_PRIV_HEX);
        conf_a.api_server.port_grpc_external = a_ports[4] as i32;
        conf_a.peers_discovery.port = a_ports[5] as i32;
        conf_a.autopropose = true;
        conf_a.dev.deployer_private_key = Some(VALIDATOR_PRIV_HEX.to_string());

        // **The bootstrap's identity before it starts.** `node_environment::create` is idempotent:
        // it generates the TLS pair on the first call and the node's own setup re-reads it, so the
        // joiner can be configured with the id the bootstrap will actually present.
        let a_id: NodeIdentifier =
            node_environment::create(&conf_a).expect("bootstrap node environment");
        let a_http = format!("http://127.0.0.1:{}", a_ports[0]);
        let bootstrap = PeerNode::from(
            a_id,
            "127.0.0.1".to_string(),
            Port::new(a_ports[3]),
            Port::new(a_ports[5]),
        );

        // **B has the same descriptors as A** (one bond, the same wallets) so its certificate trust
        // anchor is A's genesis; it holds no key and starts with an empty data directory.
        let conf_b = gateway_joiner_conf(
            &dir_b,
            b_ports,
            None,
            VALIDATOR_PRIV_HEX,
            &bootstrap,
            &a_http,
        );

        let b_http = format!("http://127.0.0.1:{}", b_ports[0]);
        let client = reqwest::Client::new();
        let client_first = client.clone();
        let a_http_first = a_http.clone();
        let captured: Arc<tokio::sync::Mutex<Option<Served>>> =
            Arc::new(tokio::sync::Mutex::new(None));
        let captured_ready = Arc::clone(&captured);

        let (a, b) = common::start_pair_after(
            (&conf_a, a_ports[2], a_ports[0]),
            move |log| async move {
                // Both lanes must have produced and finalized before a joiner can restore from the
                // certificate; height 1 is the first non-genesis block (the deploy-free autopropose
                // blocks carry the dummy deploy).
                wait_for_shard_height(
                    &client_first,
                    &a_http_first,
                    "/root",
                    1,
                    Duration::from_secs(120),
                    Some(log.as_ref()),
                )
                .await;
                wait_for_shard_height(
                    &client_first,
                    &a_http_first,
                    CHILD,
                    1,
                    Duration::from_secs(120),
                    Some(log.as_ref()),
                )
                .await;
                let root_anchor = wait_for_certificate(
                    &client_first,
                    &a_http_first,
                    "/root",
                    Duration::from_secs(120),
                    Some(log.as_ref()),
                )
                .await;
                let child_anchor = wait_for_certificate(
                    &client_first,
                    &a_http_first,
                    CHILD,
                    Duration::from_secs(120),
                    Some(log.as_ref()),
                )
                .await;
                let root_genesis = wait_for_shard_genesis(
                    &client_first,
                    &a_http_first,
                    "/root",
                    Duration::from_secs(60),
                )
                .await;
                let child_genesis = wait_for_shard_genesis(
                    &client_first,
                    &a_http_first,
                    CHILD,
                    Duration::from_secs(60),
                )
                .await;
                *captured_ready.lock().await = Some(Served {
                    root_anchor,
                    child_anchor,
                    root_genesis,
                    child_genesis,
                });
            },
            (&conf_b, b_ports[2], b_ports[0]),
        )
        .await;

        let served = captured
            .lock()
            .await
            .expect("the master's served state was captured");
        assert!(
            served.root_anchor >= 1 && served.child_anchor >= 1,
            "the certificate must anchor a real fringe, not genesis: {served:?}"
        );

        // **The root lane is the working half; the child lane is the assertion.** A genesis-only
        // sync can never move a lane past genesis, so reaching the certificate's anchor on the
        // child lane is exactly the certificate-anchored restore this test exists for.
        wait_for_shard_height(
            &client,
            &b_http,
            "/root",
            1,
            Duration::from_secs(180),
            Some(b.log.as_ref()),
        )
        .await;
        let child = wait_for_shard_height(
            &client,
            &b_http,
            CHILD,
            served.child_anchor,
            Duration::from_secs(180),
            Some(b.log.as_ref()),
        )
        .await;
        assert!(
            child >= served.child_anchor,
            "the wiped child shard restored to {child}, short of the certificate anchor {}",
            served.child_anchor
        );

        // The joiner restored the same chain identities the bootstrap serves.
        let root_genesis_after =
            wait_for_shard_genesis(&client, &b_http, "/root", Duration::from_secs(60)).await;
        let child_genesis_after =
            wait_for_shard_genesis(&client, &b_http, CHILD, Duration::from_secs(60)).await;
        assert_eq!(
            root_genesis_after, served.root_genesis,
            "the joiner's root lane must restore the bootstrap's genesis identity"
        );
        assert_eq!(
            child_genesis_after, served.child_genesis,
            "the joiner's child lane must restore the bootstrap's genesis identity"
        );

        let _ = a;
        b.shutdown().await;
        let _ = std::fs::remove_dir_all(&dir_a);
        let _ = std::fs::remove_dir_all(&dir_b);
    });
}
