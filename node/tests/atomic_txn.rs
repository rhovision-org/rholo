//! D4's node-level receipt arms: a real two-shard gateway driven through the **admin**
//! `POST /api/v1/txn` route.
//!
//! The coordinator-level suite (`casper/tests/gateway_txn.rs`, `gateway_faults.rs`) asserts exact
//! per-shard vault balances, the durable decision, crash recovery and timeouts. This file adds the
//! two end-to-end facts those suites cannot state from inside the gateway: a terminal record survives
//! a **node restart** and is not re-executed, and an abort leaves a terminal receipt after refunding
//! the prepared leg.
//!
//! Run:
//! `cargo test -p rchain-node --test atomic_txn -- --nocapture`

mod common;

use rchain_casper::construct_deploy;
use rchain_rholang::util::rev_address::RevAddress;
use serde_json::{json, Value};

use common::{
    free_ports, gateway_conf, poll_json, start, temp_dir, wait_for_shards_ready, VALIDATOR_PRIV_HEX,
};

/// A destination `rho:txn` can decode: a literal placeholder is refused (C301).
fn destination() -> String {
    RevAddress::from_public_key(&construct_deploy::default_pub2().expect("fixed key"))
        .expect("a REV address")
        .to_base58()
}

/// **A committed transaction is a terminal receipt across a node restart.**
///
/// Run a two-leg transaction on `/root` and `/root/child`, capture the record, stop the node, and
/// restart it over the **same data directory** on fresh ports. The ledger record must come back by
/// id unchanged, a re-submitted identical request must return it untouched, and the in-flight list
/// must be empty: the restart neither forgets the decision nor replays the escrow.
#[test]
fn a_committed_transaction_is_a_terminal_receipt_across_a_node_restart() {
    common::test_runtime().block_on(async {
        let dir = temp_dir("atomic-txn-receipt");
        let ports = free_ports(4);
        let http_port = ports[0];
        let conf = gateway_conf(&dir, &ports, VALIDATOR_PRIV_HEX);
        let node = start(&conf, ports[2], http_port).await;
        let base = format!("http://127.0.0.1:{http_port}");
        let admin = format!("http://127.0.0.1:{}", node.admin_port);
        let client = reqwest::Client::new();
        wait_for_shards_ready(&client, &base).await;

        let txn_id = "a4c0ffee";
        let body = json!({
            "txnId": txn_id,
            "legs": [
                { "shardId": "/root",       "amount": 30, "to": destination() },
                { "shardId": "/root/child", "amount": 40, "to": destination() }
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
        assert_eq!(record["state"], "committed", "record: {record}");
        assert_eq!(record["txnId"], txn_id);
        assert!(
            record["recordHash"].as_str().is_some_and(|h| !h.is_empty()),
            "the receipt is content-addressed: {record}"
        );
        let before_shutdown = poll_json(
            &client,
            &format!("{admin}/api/v1/txn/{txn_id}"),
            "txn record before shutdown",
        )
        .await;
        assert_eq!(
            before_shutdown, record,
            "the node serves the committed receipt before shutdown"
        );
        node.shutdown().await;

        // Fresh ports: a just-closed listener can still hold the old one.
        let ports = free_ports(4);
        let http_port = ports[0];
        let conf = gateway_conf(&dir, &ports, VALIDATOR_PRIV_HEX);
        let node = start(&conf, ports[2], http_port).await;
        let base = format!("http://127.0.0.1:{http_port}");
        let admin = format!("http://127.0.0.1:{}", node.admin_port);
        wait_for_shards_ready(&client, &base).await;

        let fetched = poll_json(
            &client,
            &format!("{admin}/api/v1/txn/{txn_id}"),
            "txn record after restart",
        )
        .await;
        assert_eq!(
            fetched, record,
            "a terminal decision must survive a restart unchanged"
        );
        let replayed: Value = client
            .post(format!("{admin}/api/v1/txn"))
            .json(&body)
            .send()
            .await
            .expect("re-run after restart")
            .json()
            .await
            .expect("record json");
        assert_eq!(
            replayed, record,
            "re-submitting a terminal transaction returns the same receipt"
        );
        let in_flight = poll_json(
            &client,
            &format!("{admin}/api/v1/txn"),
            "in-flight list after restart",
        )
        .await;
        assert_eq!(
            in_flight["inFlight"].as_array().unwrap().len(),
            0,
            "a terminal record is not re-driven on boot: {in_flight}"
        );

        node.shutdown().await;
        let _ = std::fs::remove_dir_all(&dir);
    });
}

/// **An abort refunds the prepared leg and leaves a terminal receipt.**
///
/// The child leg asks for more REV than its vault holds, so its PREPARE aborts. The root leg was
/// already prepared and must be refunded. The gateway-level suite asserts those balances exactly;
/// this node-level arm cannot read the child shard's runtime, so it proves the refund with a
/// **follow-up transaction**: the same small two-leg request that would have failed against a still-
/// locked root escrow now commits.
#[test]
fn an_aborted_transaction_refunds_the_escrow_and_leaves_a_terminal_receipt() {
    common::test_runtime().block_on(async {
        let dir = temp_dir("atomic-txn-abort");
        let ports = free_ports(4);
        let http_port = ports[0];
        // Keep the chain advancing while the abort's phase two and the follow-up are in flight:
        // deploy-triggered proposals alone can leave the reply's block unfinalised in this test.
        let mut conf = gateway_conf(&dir, &ports, VALIDATOR_PRIV_HEX);
        conf.autopropose = true;
        let node = start(&conf, ports[2], http_port).await;
        let base = format!("http://127.0.0.1:{http_port}");
        let admin = format!("http://127.0.0.1:{}", node.admin_port);
        let client = reqwest::Client::new();
        wait_for_shards_ready(&client, &base).await;

        let destination = destination();
        let txn_id = "a4ab0710";
        // The child shard's funded vault is 1e12; one unit more cannot prepare.
        let body = json!({
            "txnId": txn_id,
            "legs": [
                { "shardId": "/root",       "amount": 30, "to": destination.clone() },
                { "shardId": "/root/child", "amount": 1_000_000_000_001i64, "to": destination.clone() }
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
        assert_eq!(record["state"], "aborted", "record: {record}");
        assert!(
            record["reason"].as_str().is_some_and(|r| !r.is_empty()),
            "an abort records why: {record}"
        );
        let votes = record["votes"].as_array().unwrap();
        let root = votes
            .iter()
            .find(|v| v["shardId"] == "/root")
            .expect("root vote");
        let child = votes
            .iter()
            .find(|v| v["shardId"] == "/root/child")
            .expect("child vote");
        assert_eq!(root["vote"], "ready");
        assert_eq!(child["vote"], "abort");

        // The terminal abort is itself a receipt.
        let fetched = poll_json(
            &client,
            &format!("{admin}/api/v1/txn/{txn_id}"),
            "aborted txn record",
        )
        .await;
        assert_eq!(fetched, record);

        // Refund proof: the root leg was compensated, so a fresh small transaction commits.
        let follow_up = json!({
            "txnId": "a4ab0711",
            "legs": [
                { "shardId": "/root",       "amount": 30, "to": destination.clone() },
                { "shardId": "/root/child", "amount": 40, "to": destination.clone() }
            ]
        });
        let resp = client
            .post(format!("{admin}/api/v1/txn"))
            .json(&follow_up)
            .send()
            .await
            .expect("follow-up POST");
        assert_eq!(resp.status(), 200);
        let committed: Value = resp.json().await.expect("record json");
        assert_eq!(
            committed["state"], "committed",
            "the aborted root prepare must have been refunded: {committed}"
        );

        node.shutdown().await;
        let _ = std::fs::remove_dir_all(&dir);
    });
}
