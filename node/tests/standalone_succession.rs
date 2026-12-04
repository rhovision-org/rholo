//! **Standalone durability across a restart** (A10 / D8, #712).
//!
//! The first slice of A10: a standalone node that has created its own genesis and finalised blocks
//! must restart from its own store, keep the same genesis identity and not lose finalised work.
//! This is the durability half of D8; observer replication and promotion to standalone follow on
//! #712.

mod common;

use std::time::Duration;

use serde_json::Value;

/// `/api/status`, as JSON.
async fn status(base: &str) -> Value {
    reqwest::Client::new()
        .get(format!("{base}/api/status"))
        .send()
        .await
        .expect("GET /api/status")
        .json()
        .await
        .expect("status json")
}

/// The primary shard's genesis identity, once the replay has fixed it.
async fn genesis_hash(base: &str) -> String {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    loop {
        let v: Value = reqwest::Client::new()
            .get(format!("{base}/api/v1/shards"))
            .send()
            .await
            .expect("GET /api/v1/shards")
            .json()
            .await
            .expect("shards json");
        let hash = v["shards"]
            .as_array()
            .expect("the shards array")
            .iter()
            .find(|s| s["primary"].as_bool() == Some(true))
            .and_then(|s| s["genesisHash"].as_str())
            .unwrap_or_default()
            .to_string();
        if !hash.is_empty() {
            return hash;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the primary shard never reported its genesis at {base}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// The finalised height, or `-1` before the first certificate.
async fn finalized_height(base: &str) -> i64 {
    let v: Value = reqwest::Client::new()
        .get(format!("{base}/api/last-finalized-block"))
        .send()
        .await
        .expect("GET /api/last-finalized-block")
        .json()
        .await
        .expect("last-finalized json");
    v["blockInfo"]["blockNumber"].as_i64().unwrap_or(-1)
}

/// **Restarting a standalone node reopens its own chain, not a second genesis.**
///
/// The node creates genesis on first boot into an empty DAG. A restart with the same data directory
/// must take the populated-DAG path, keep the genesis hash, and still finalise. Autopropose is on so
/// the first run has blocks and a finalised anchor before the restart; the second run grows past
/// that anchor.
#[test]
fn a_standalone_node_restarts_from_its_own_store() {
    common::test_runtime().block_on(async {
        let dir = common::temp_dir("standalone-succession");
        let ports = common::free_ports(4);
        let mut conf = common::standalone_conf(&dir, &ports, Some(common::VALIDATOR_PRIV_HEX));
        conf.autopropose = true;

        let mut node = common::start(&conf, ports[2], ports[0]).await;
        let base = format!("http://127.0.0.1:{}", ports[0]);
        common::wait_for_http(&mut node, &base).await;
        common::wait_for_height(&base, 2, Duration::from_secs(60)).await;

        let first = status(&base).await;
        let genesis = genesis_hash(&base).await;
        let first_height = first["latestBlockNumber"].as_i64().unwrap_or(0);
        let first_finalized = finalized_height(&base).await;
        assert!(
            first_height >= 2,
            "the first run produced blocks before the restart: {first_height}"
        );

        // The graceful stop waits for every listener to drain, so the restart opens a store no
        // writer still holds.
        node.shutdown().await;

        let restart_ports = common::free_ports(4);
        let mut restarted =
            common::standalone_conf(&dir, &restart_ports, Some(common::VALIDATOR_PRIV_HEX));
        restarted.autopropose = true;
        let mut node = common::start(&restarted, restart_ports[2], restart_ports[0]).await;
        let restarted_base = format!("http://127.0.0.1:{}", restart_ports[0]);
        common::wait_for_http(&mut node, &restarted_base).await;

        let second = status(&restarted_base).await;
        assert_eq!(
            genesis_hash(&restarted_base).await,
            genesis,
            "the restart kept the first genesis identity"
        );
        let second_height = second["latestBlockNumber"].as_i64().unwrap_or(0);
        assert!(
            second_height >= first_height,
            "the restart did not lose chain height: before {first_height}, after {second_height}"
        );
        let second_finalized = finalized_height(&restarted_base).await;
        assert!(
            second_finalized >= first_finalized,
            "the restart did not lose the finalised anchor: before {first_finalized}, after \
             {second_finalized}"
        );

        node.shutdown().await;
    });
}
