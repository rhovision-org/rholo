//! **Standalone durability, observer replication and succession** (A10 / D8, #712).
//!
//! The first slice proved restart durability. This file adds the succession half:
//!
//! * an unbonded observer joins a standalone master from its checkpoint certificate, verifies it
//!   against the genesis bonds, and follows a post-anchor block;
//! * on device loss the observer's **own** data directory is started as the standalone with the
//!   operator-held genesis-bonded key, proposes and finalises a new block, and reconciles the
//!   pre-loss deploy by deploy id without duplicating its effect;
//! * a wrong-genesis pin, a corrupt stored certificate, and a disjoint foreign bond set are refused
//!   with named reasons;
//! * a successor whose key is not in the genesis bonds can serve but cannot extend the chain.
//!
//! The master is stopped with `shutdown()`, not `kill()`: `TestNode::kill` aborts only the `serve`
//! future and leaves the detached proposer, launch and Kademlia tasks running. The real abrupt-stop
//! (SIGKILL) witness is `standalone_kill.rs`; this file represents device loss by stopping the
//! master and never reopening it.

mod common;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use rchain_block_storage::checkpoint_store::{CheckpointCertificateCodec, CHECKPOINT_HEAD_KEY};
use rchain_casper::blocks::proposer::proposer::clear_proposal_isolation;
use rchain_comm::peer_node::PeerNode;
use rchain_models::casper::protocol::checkpoint::CheckpointCertificate;
use rchain_node::api::faucet::FAUCET_AMOUNT;
use rchain_node::runtime::node_environment;
use rchain_shared::refined::Port;
use rchain_shared::store_manager::KeyValueStoreManager;
use rchain_shared::typed_store::Codec;
use serde_json::{json, Value};

/// The three faucet recipients. Distinct keys, so each is a fresh vault; the faucet refuses a
/// second drip to a funded recipient.
const RECIPIENT_1: &str = "1111pJu4TJaJDNJDTinnftr2fcHvMfnDeTRXRzwgPfwuKmGMa5juj";
const RECIPIENT_2_KEY: &str = "2222222222222222222222222222222222222222222222222222222222222222";
const RECIPIENT_3_KEY: &str = "3333333333333333333333333333333333333333333333333333333333333333";

/// **One succession test at a time.** Each case boots a master and an observer and allocates its own
/// ephemeral ports *before* the shared node harness takes its heavyweight start lock. Two cases
/// running together can be handed a port a just-closed listener released, or leave a proposer
/// draining while the next starts; on a loaded runner the block pipeline reports a fault and the
/// faucet refuses. Serializing the whole case (not only the node start) is the same rule the harness
/// applies to one heavyweight node at a time.
fn suite_lock() -> Arc<tokio::sync::Mutex<()>> {
    static LOCK: std::sync::OnceLock<Arc<tokio::sync::Mutex<()>>> = std::sync::OnceLock::new();
    LOCK.get_or_init(|| Arc::new(tokio::sync::Mutex::new(())))
        .clone()
}

/// `/api/status`, as JSON.
async fn status(base: &str) -> Value {
    get_json(&reqwest::Client::new(), &format!("{base}/api/status")).await
}

async fn get_json(client: &reqwest::Client, url: &str) -> Value {
    client
        .get(url)
        .send()
        .await
        .expect("GET")
        .json()
        .await
        .expect("JSON")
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

/// Poll the node's **stored checkpoint anchor** until it reaches `at_least`, returning the anchor
/// height. The anchor is the finalised block the certificate names; on a standalone single-validator
/// chain it is the finality surface a successor boots from. (`/api/last-finalized-block` reads the
/// DAG's latest-message fringe, which a lone proposer's own blocks do not populate; it is not the
/// certificate's anchor.)
async fn wait_for_finalized(
    client: &reqwest::Client,
    base: &str,
    at_least: i64,
    timeout: Duration,
) -> i64 {
    let deadline = tokio::time::Instant::now() + timeout;
    let mut last = String::from("no response");
    loop {
        if let Ok(response) = client.get(format!("{base}/api/v1/status")).send().await {
            let status = response.status();
            let body = response.text().await.unwrap_or_default();
            last = format!("status {status}: {body}");
            if status.is_success() {
                if let Ok(value) = serde_json::from_str::<Value>(&body) {
                    let anchor = value["checkpoint"]["anchorHeight"].as_i64().unwrap_or(-1);
                    if anchor >= at_least {
                        return anchor;
                    }
                }
            }
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "{base} never reached checkpoint anchor {at_least}; last: {last}"
        );
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
}

/// Poll `/api/v1/status` until the node is `running` and its served checkpoint anchors at least
/// `anchor_at_least`. Returns the status.
async fn wait_for_running(
    client: &reqwest::Client,
    base: &str,
    anchor_at_least: i64,
    timeout: Duration,
) -> Value {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        if let Ok(response) = client.get(format!("{base}/api/v1/status")).send().await {
            if response.status().is_success() {
                if let Ok(value) = response.json::<Value>().await {
                    let running = value["syncPhase"].as_str() == Some("running");
                    let anchor = value["checkpoint"]["anchorHeight"].as_i64().unwrap_or(-1);
                    if running && anchor >= anchor_at_least {
                        return value;
                    }
                }
            }
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "{base} never became running at checkpoint anchor {anchor_at_least}"
        );
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
}

/// Poll `/api/v1/status` until the node's **tip** (`latestBlockNumber` is one past it) reaches
/// `at_least`. The observer may still be behind on finality; following the block is the replication
/// property this witness asserts.
async fn wait_for_tip(
    client: &reqwest::Client,
    base: &str,
    at_least: i64,
    timeout: Duration,
) -> Value {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        let status = get_json(client, &format!("{base}/api/v1/status")).await;
        let tip = status["latestBlockNumber"]
            .as_i64()
            .map(|latest| latest.saturating_sub(1).max(0))
            .unwrap_or(0);
        if tip >= at_least {
            return status;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "{base} never followed to tip {at_least}"
        );
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
}

/// POST `/api/v1/faucet`, returning the signed transfer's deploy id. The faucet is a dev-mode
/// endpoint that signs a REV transfer with the node's deployer key (an ordinary chain effect).
async fn faucet(client: &reqwest::Client, base: &str, recipient: &str) -> String {
    let response = client
        .post(format!("{base}/api/v1/faucet"))
        .json(&json!({ "address": recipient }))
        .send()
        .await
        .expect("POST /api/v1/faucet");
    let code = response.status();
    let text = response.text().await.unwrap_or_default();
    assert_eq!(code, 200, "the faucet refused: {text}");
    let body: Value = serde_json::from_str(&text).expect("faucet response json");
    body["deployId"]
        .as_str()
        .expect("the faucet response names its deploy id")
        .to_string()
}

/// Poll `/api/v1/deploy-status/{id}` until `ProcessedWithSuccess`, returning the block info (it
/// carries `blockNumber` and `blockHash`).
async fn wait_for_deploy_success(
    client: &reqwest::Client,
    base: &str,
    deploy_id: &str,
    timeout: Duration,
) -> Value {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        if let Ok(response) = client
            .get(format!("{base}/api/v1/deploy-status/{deploy_id}"))
            .send()
            .await
        {
            if response.status().is_success() {
                if let Ok(value) = response.json::<Value>().await {
                    if let Some(error) = value.get("ProcessedWithError") {
                        panic!("deploy {deploy_id} was replayed with error: {error}");
                    }
                    if let Some(block) = value
                        .get("ProcessedWithSuccess")
                        .and_then(|s| s.get("block"))
                    {
                        if block.get("blockNumber").and_then(Value::as_i64).is_some() {
                            return block.clone();
                        }
                    }
                }
            }
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "deploy {deploy_id} never reached ProcessedWithSuccess at {base}"
        );
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
}

/// The finalised REV balance at `address`, from the same anchor the public explore-deploy endpoint
/// reads. `None` while the vault is not yet readable.
async fn balance(client: &reqwest::Client, base: &str, address: &str) -> Option<i64> {
    let term = format!(
        r#"new return, vault(`rho:rchain:revVault`), ret in {{ vault!("getBalance", "{address}", *ret) | for (@b <- ret) {{ return!(b) }} }}"#
    );
    let response = client
        .post(format!("{base}/api/v1/explore-deploy"))
        .json(&term)
        .send()
        .await
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    let body: Value = response.json().await.ok()?;
    body["expr"][0]["ExprInt"]["data"].as_i64()
}

async fn wait_for_balance(
    client: &reqwest::Client,
    base: &str,
    address: &str,
    timeout: Duration,
) -> i64 {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        if let Some(balance) = balance(client, base, address).await {
            return balance;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the balance of {address} never became readable at {base}"
        );
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
}

/// The digest of the certificate the master **stores for a named anchor**, not the moving head. This
/// is what makes the observer comparison stable while the master keeps proposing.
async fn anchor_certificate_digest(client: &reqwest::Client, base: &str, anchor: &str) -> String {
    let certificate: CheckpointCertificate = client
        .get(format!("{base}/api/v1/checkpoint/anchor/{anchor}"))
        .send()
        .await
        .expect("GET the stored certificate by anchor")
        .json()
        .await
        .expect("certificate json");
    rchain_casper::checkpoint::checkpoint_digest(&certificate.checkpoint)
        .expect("the stored certificate's statement digest")
        .to_hex()
}

/// A block the node holds, by hash, as `BlockInfo`.
async fn block_by_hash(client: &reqwest::Client, base: &str, hash: &str) -> Value {
    get_json(client, &format!("{base}/api/block/{hash}")).await
}

/// What the master reported at its first non-genesis anchor.
#[derive(Clone, Debug)]
struct Captured {
    genesis: String,
    balance: i64,
}

/// A master plus its synced, unbonded observer. The observer's data directory is left ready for a
/// successor: the master's `bonds.txt`/`wallets.txt` are copied into `<observer>/genesis/`.
struct ObserverPair {
    a: common::TestNode,
    b: common::TestNode,
    dir_b: PathBuf,
    genesis_dir: PathBuf,
    a_http: String,
    b_http: String,
    /// The observer's served checkpoint anchor when the pair was ready.
    b_anchor: i64,
    captured: Captured,
}

/// Start A, produce one faucet transfer and finalise it, then start B and wait for it to verify the
/// certificate against the genesis bonds and report the same chain. A is quiescent at anchor 1.
async fn start_observer_pair(name: &str) -> ObserverPair {
    let dir_a = common::temp_dir(&format!("a10-{name}-a"));
    let dir_b = common::temp_dir(&format!("a10-{name}-b"));
    let ports = common::free_ports(12);
    let a_ports = &ports[0..6];
    let b_ports = &ports[6..12];

    let mut conf_a = common::deploy_conf(&dir_a, &a_ports[0..5]);
    conf_a.peers_discovery.port = i32::from(a_ports[5]);
    // **Autopropose with a dummy deployer.** Empty blocks carry no merge base, so a standalone
    // collector cannot anchor on them; the dev deployer key makes the proposer inject a dummy
    // deploy when its pool is empty, which gives each block the fringe state the certificate
    // signs. The master keeps producing, which is realistic and is why the observer is compared
    // by the certificate **at its own anchor**, not by the moving head.
    conf_a.autopropose = true;
    conf_a.propose_on_deploy = true;
    conf_a.dev.deployer_private_key = Some(common::VALIDATOR_PRIV_HEX.to_string());
    conf_a.dev_mode = true;

    let a_id = node_environment::create(&conf_a).expect("the master's node environment");
    let a_http = format!("http://127.0.0.1:{}", a_ports[0]);
    let bootstrap = PeerNode::from(
        a_id,
        "127.0.0.1".to_string(),
        Port::new(a_ports[3]),
        Port::new(a_ports[5]),
    );

    let mut conf_b = common::joiner_conf(&dir_b, b_ports, &bootstrap);
    conf_b.dev_mode = true;
    conf_b.casper.checkpoint_source = Some(a_http.clone());
    let master_genesis = conf_a.casper.shards.primary().genesis_block_data.clone();
    {
        let genesis = &mut conf_b.casper.shards.primary_mut().genesis_block_data;
        genesis.bonds_file = master_genesis.bonds_file.clone();
        genesis.wallets_file = master_genesis.wallets_file.clone();
    }
    // A successor reads the same descriptor bytes from the observer's own directory. Copy them
    // while the master is alive; they are small, and the successor must not depend on the lost
    // device's directory.
    let genesis_dir = dir_b.join("genesis");
    std::fs::create_dir_all(&genesis_dir).expect("successor genesis dir");
    std::fs::copy(&master_genesis.bonds_file, genesis_dir.join("bonds.txt"))
        .expect("copy the master's bonds");
    std::fs::copy(
        &master_genesis.wallets_file,
        genesis_dir.join("wallets.txt"),
    )
    .expect("copy the master's wallets");

    let captured: Arc<tokio::sync::Mutex<Option<Captured>>> =
        Arc::new(tokio::sync::Mutex::new(None));
    let captured_ready = Arc::clone(&captured);
    let client = reqwest::Client::new();
    let a_http_ready = a_http.clone();
    let (a, b) = common::start_pair_after(
        (&conf_a, a_ports[2], a_ports[0]),
        move |_log| async move {
            common::poll_json(
                &client,
                &format!("{a_http_ready}/api/status"),
                "the master status",
            )
            .await;
            // The master must have a stored certificate before the faucet can read a finalised
            // balance; the collector's first anchor is non-genesis.
            wait_for_finalized(&client, &a_http_ready, 1, Duration::from_secs(120)).await;
            common::wait_for_stored_checkpoint(&client, &a_http_ready, Duration::from_secs(120))
                .await;
            let deploy_id = faucet(&client, &a_http_ready, RECIPIENT_1).await;
            let block = wait_for_deploy_success(
                &client,
                &a_http_ready,
                &deploy_id,
                Duration::from_secs(120),
            )
            .await;
            let block_number = block["blockNumber"].as_i64().unwrap_or(0);
            wait_for_finalized(
                &client,
                &a_http_ready,
                block_number,
                Duration::from_secs(120),
            )
            .await;
            let genesis = genesis_hash(&a_http_ready).await;
            let balance = wait_for_balance(
                &client,
                &a_http_ready,
                RECIPIENT_1,
                Duration::from_secs(120),
            )
            .await;
            *captured_ready.lock().await = Some(Captured { genesis, balance });
        },
        (&conf_b, b_ports[2], b_ports[0]),
    )
    .await;

    let b_http = format!("http://127.0.0.1:{}", b_ports[0]);
    let client = reqwest::Client::new();
    let (mut a, mut b) = (a, b);
    common::wait_for_http(&mut a, &a_http).await;
    common::wait_for_http(&mut b, &b_http).await;
    // The observer may still be `CatchingUp` behind a producing master; that is a liveness state,
    // not the succession property. What it must have is the certificate for its own anchor.
    let b_anchor = wait_for_finalized(&client, &b_http, 1, Duration::from_secs(120)).await;
    common::wait_for_stored_checkpoint(&client, &b_http, Duration::from_secs(120)).await;
    // The successor must take the populated-DAG branch. A synced store can hold bodies and a
    // certificate while the DAG height map is still empty; wait until the observer reports a
    // non-genesis height before it is stopped.
    common::wait_for_height(&b_http, 2, Duration::from_secs(120)).await;
    // Let the observer's block processor persist the DAG metadata behind the live height. A store
    // stopped the instant a height appears can hold bodies with no DAG entry (the successor then
    // takes the empty-DAG path).
    tokio::time::sleep(Duration::from_secs(2)).await;
    let b_status = get_json(&client, &format!("{b_http}/api/v1/status")).await;

    let captured = captured
        .lock()
        .await
        .clone()
        .expect("the master's anchor was captured");
    let b_anchor_hash = b_status["checkpoint"]["anchor"]
        .as_str()
        .expect("the observer's checkpoint names its anchor");
    let b_digest = b_status["checkpoint"]["digest"]
        .as_str()
        .expect("the observer's checkpoint names its digest");
    assert_eq!(
        genesis_hash(&b_http).await,
        captured.genesis,
        "the observer restored the master's genesis identity"
    );
    assert_eq!(
        anchor_certificate_digest(&client, &a_http, b_anchor_hash).await,
        b_digest,
        "the observer stored the master's certificate for its own anchor"
    );
    assert_eq!(
        b_status["proposer"].as_bool(),
        Some(false),
        "an unkeyed observer is not a proposer"
    );

    ObserverPair {
        a,
        b,
        dir_b,
        genesis_dir,
        a_http,
        b_http,
        b_anchor,
        captured,
    }
}

/// The existing durability half: a graceful restart keeps the genesis identity, height and the
/// finalised anchor.
/// Stop the pair and return what a successor needs, so the caller can drop its runtime (and the
/// detached node tasks with it) before opening the observer's LMDB store in a new runtime.
async fn stop_observer_pair(pair: ObserverPair) -> (PathBuf, PathBuf, String, i64) {
    let ObserverPair {
        a,
        b,
        dir_b,
        genesis_dir,
        b_anchor,
        captured,
        ..
    } = pair;
    b.shutdown().await;
    a.shutdown().await;
    (dir_b, genesis_dir, captured.genesis, b_anchor)
}

/// The values the first runtime phase leaves for the promoted successor. The first runtime is
/// dropped before these are used: the old node's detached pipeline tasks hold its LMDB environment
/// until the runtime shuts down, and LMDB must not be opened twice in one process on one store.
struct SuccessorInputs {
    dir_b: PathBuf,
    genesis_dir: PathBuf,
    genesis: String,
    balance: i64,
    b_anchor_now: i64,
    deploy_2: String,
    block_2_number: i64,
}

#[test]
fn a_standalone_node_restarts_from_its_own_store() {
    let dir = common::temp_dir("standalone-succession");
    let (genesis, first_height, first_finalized) = {
        let first_dir = dir.clone();
        common::test_runtime().block_on(async move {
            let suite = suite_lock();
            let _suite_guard = suite.lock().await;
            // The proposal-isolation latch and the block processor's fault/deferral/own-key cells
            // are process-global (production runs one node per process); a prior test's node can
            // leave them set for the next. Start this node as a fresh process would.
            clear_proposal_isolation();
            rchain_casper::blocks::block_processor::clear_process_block_processor_state();
            let ports = common::free_ports(4);
            let mut conf =
                common::standalone_conf(&first_dir, &ports, Some(common::VALIDATOR_PRIV_HEX));
            conf.autopropose = true;
            // A dev deployer key makes autopropose inject a dummy deploy when the pool is empty, so
            // each block carries a real fringe state; without it an empty block's anchor has no
            // merge base for the checkpoint collector to sign.
            conf.dev.deployer_private_key = Some(common::VALIDATOR_PRIV_HEX.to_string());

            let mut node = common::start(&conf, ports[2], ports[0]).await;
            let base = format!("http://127.0.0.1:{}", ports[0]);
            let client = reqwest::Client::new();
            common::wait_for_http(&mut node, &base).await;
            // `latestBlockNumber` is one past the tip: height 3 means tip 2, so block 2 has finalised
            // block 1 and the collector can store an anchor of 1.
            common::wait_for_height(&base, 3, Duration::from_secs(60)).await;

            let first = status(&base).await;
            let genesis = genesis_hash(&base).await;
            let first_height = first["latestBlockNumber"].as_i64().unwrap_or(0);
            let first_finalized =
                wait_for_finalized(&client, &base, 1, Duration::from_secs(60)).await;
            assert!(
                first_height >= 3,
                "the first run produced blocks before the restart: {first_height}"
            );

            // The graceful stop drains the listeners. The runtime is dropped at the end of this
            // block, which also drops the detached pipeline tasks and closes LMDB before the
            // restart opens the same store (LMDB must not be opened twice in one process).
            node.shutdown().await;
            (genesis, first_height, first_finalized)
        })
    };

    common::test_runtime().block_on(async {
        let suite = suite_lock();
        let _suite_guard = suite.lock().await;
        clear_proposal_isolation();
        rchain_casper::blocks::block_processor::clear_process_block_processor_state();
        let client = reqwest::Client::new();
        let restart_ports = common::free_ports(4);
        let mut restarted =
            common::standalone_conf(&dir, &restart_ports, Some(common::VALIDATOR_PRIV_HEX));
        restarted.autopropose = true;
        let mut node = common::start(&restarted, restart_ports[2], restart_ports[0]).await;
        let restarted_base = format!("http://127.0.0.1:{}", restart_ports[0]);
        common::wait_for_http(&mut node, &restarted_base).await;

        common::wait_for_height(&restarted_base, first_height, Duration::from_secs(60)).await;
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
        let second_finalized = wait_for_finalized(
            &client,
            &restarted_base,
            first_finalized,
            Duration::from_secs(60),
        )
        .await;
        assert!(
            second_finalized >= first_finalized,
            "the restart did not lose the finalised anchor: before {first_finalized}, after \
             {second_finalized}"
        );

        node.shutdown().await;
    });
}

/// **An observer replicates, and on device loss its own directory becomes the standalone.**
#[test]
fn an_observer_replicates_and_a_promoted_successor_extends_the_chain() {
    let inputs = common::test_runtime().block_on(async {
        let suite = suite_lock();
        let _suite_guard = suite.lock().await;
        // The proposal-isolation latch and the block processor's process-global cells belong to one
        // node per process; start this phase as a fresh process would.
        clear_proposal_isolation();
        rchain_casper::blocks::block_processor::clear_process_block_processor_state();
        let pair = start_observer_pair("succession").await;
        let ObserverPair {
            a,
            b,
            dir_b,
            genesis_dir,
            a_http,
            b_http,
            b_anchor,
            captured,
        } = pair;
        let client = reqwest::Client::new();
        let recipient_2 = common::rev_address_for(RECIPIENT_2_KEY);

        // **Replication beyond the certificate.** A second transfer on the master lands in a block
        // above the observer's join anchor; the observer must follow that block, not merely hydrate
        // the anchor.
        let deploy_2 = faucet(&client, &a_http, &recipient_2).await;
        let block_2 =
            wait_for_deploy_success(&client, &a_http, &deploy_2, Duration::from_secs(120)).await;
        let block_2_number = block_2["blockNumber"]
            .as_i64()
            .expect("the second transfer's block");
        let block_2_hash = block_2["blockHash"]
            .as_str()
            .expect("the second transfer's block hash")
            .to_string();
        assert!(
            block_2_number > b_anchor,
            "the second transfer must be post-anchor: block {block_2_number}, anchor {b_anchor}"
        );
        // The master's autopropose finalises the transfer's block. The observer follows the block
        // itself; its own finality may lag a producing master, which is why the successor starts
        // from the observer's **checkpoint anchor**, not from its tip.
        let a_final_2 =
            wait_for_finalized(&client, &a_http, block_2_number, Duration::from_secs(120)).await;
        assert!(
            a_final_2 >= block_2_number,
            "the master's checkpoint anchors the second transfer's block: {a_final_2}"
        );
        let b_status =
            wait_for_tip(&client, &b_http, block_2_number, Duration::from_secs(120)).await;
        let b_copy = block_by_hash(&client, &b_http, &block_2_hash).await;
        assert_eq!(
            b_copy["blockInfo"]["blockHash"], block_2_hash,
            "the observer followed the post-anchor block"
        );
        let b_anchor_hash = b_status["checkpoint"]["anchor"]
            .as_str()
            .expect("the observer's checkpoint names its anchor");
        assert_eq!(
            anchor_certificate_digest(&client, &a_http, b_anchor_hash).await,
            b_status["checkpoint"]["digest"]
                .as_str()
                .expect("the observer's certificate digest"),
            "the observer stored the master's certificate for its own anchor"
        );

        let b_anchor_now = b_status["checkpoint"]["anchorHeight"]
            .as_i64()
            .expect("the observer's checkpoint anchor height");
        let b_tip = b_status["latestBlockNumber"]
            .as_i64()
            .map(|latest| latest.saturating_sub(1).max(0))
            .unwrap_or(0);
        assert!(
            b_tip - b_anchor_now <= 32,
            "the observer's unfinalised tail {} exceeds the proposal finality bound",
            b_tip - b_anchor_now
        );
        assert_eq!(
            wait_for_balance(&client, &b_http, RECIPIENT_1, Duration::from_secs(60)).await,
            captured.balance,
            "the observer restored the first transfer's effect at its anchor"
        );

        // **Device loss.** Stop the observer so it owns its store, then the master, and never
        // reopen either. The successor starts from the observer's checkpoint anchor; the operator
        // prerequisite (promote after the observer has followed the last signed block) is recorded
        // in the runbook, and the gap is asserted above to be inside the proposal bound. The
        // runtime is dropped at the end of this block, which closes the detached tasks' LMDB
        // handles before the successor opens the observer's directory in the next runtime.
        b.shutdown().await;
        a.shutdown().await;
        SuccessorInputs {
            dir_b,
            genesis_dir,
            genesis: captured.genesis,
            balance: captured.balance,
            b_anchor_now,
            deploy_2,
            block_2_number,
        }
    });

    common::test_runtime().block_on(async {
        let suite = suite_lock();
        let _suite_guard = suite.lock().await;
        clear_proposal_isolation();
        rchain_casper::blocks::block_processor::clear_process_block_processor_state();
        let client = reqwest::Client::new();
        let recipient_3 = common::rev_address_for(RECIPIENT_3_KEY);
        let p_ports = common::free_ports(6);
        let conf_p = common::successor_conf(
            &inputs.dir_b,
            &p_ports,
            &inputs.genesis_dir,
            &inputs.genesis,
            common::VALIDATOR_PRIV_HEX,
        );
        let mut p = common::start(&conf_p, p_ports[2], p_ports[0]).await;
        let p_http = format!("http://127.0.0.1:{}", p_ports[0]);
        common::wait_for_http(&mut p, &p_http).await;

        let p_status = wait_for_running(
            &client,
            &p_http,
            inputs.b_anchor_now,
            Duration::from_secs(120),
        )
        .await;
        assert_eq!(
            genesis_hash(&p_http).await,
            inputs.genesis,
            "the successor kept the genesis identity"
        );
        assert_eq!(
            p_status["proposer"].as_bool(),
            Some(true),
            "the successor holds the operator's validator key"
        );
        assert_eq!(
            p_status["syncPhase"].as_str(),
            Some("running"),
            "a populated-DAG successor runs"
        );

        // The promoted node proposes above the observer's chain and finalises the new block.
        let p_final = wait_for_finalized(
            &client,
            &p_http,
            inputs.b_anchor_now + 1,
            Duration::from_secs(180),
        )
        .await;
        assert!(
            p_final > inputs.b_anchor_now,
            "the successor finalised a block above the observer's anchor: {p_final}"
        );

        // Reconciliation by deploy id, with no repeated effect.
        let block_2_on_p =
            wait_for_deploy_success(&client, &p_http, &inputs.deploy_2, Duration::from_secs(60))
                .await;
        assert_eq!(
            block_2_on_p["blockNumber"].as_i64(),
            Some(inputs.block_2_number),
            "the successor resolves the pre-loss deploy at the block the master gave it"
        );
        assert_eq!(
            wait_for_balance(&client, &p_http, RECIPIENT_1, Duration::from_secs(60)).await,
            inputs.balance,
            "the first transfer was applied once"
        );

        // The successor executes and finalises a new effect.
        let deploy_3 = faucet(&client, &p_http, &recipient_3).await;
        let block_3 =
            wait_for_deploy_success(&client, &p_http, &deploy_3, Duration::from_secs(120)).await;
        wait_for_finalized(
            &client,
            &p_http,
            block_3["blockNumber"].as_i64().unwrap_or(0),
            Duration::from_secs(120),
        )
        .await;
        assert_eq!(
            wait_for_balance(&client, &p_http, &recipient_3, Duration::from_secs(60)).await,
            FAUCET_AMOUNT,
            "the successor executed a new transfer"
        );

        p.shutdown().await;
    });
}

/// Wait for the launch refusal, then assert the node never entered Running. The pinned-genesis
/// refusal is logged and the serve task returns; the log is the durable record.
async fn wait_for_refusal(node: &common::TestNode, needle: &str) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(90);
    loop {
        let messages = node.log.messages();
        if let Some(line) = messages.iter().find(|line| line.contains(needle)) {
            assert!(
                !messages
                    .iter()
                    .any(|line| line.contains("Making a transition to Running state.")),
                "the refused successor entered Running: {line}"
            );
            return;
        }
        if tokio::time::Instant::now() >= deadline {
            let diagnostics: Vec<String> = messages
                .iter()
                .filter(|line| {
                    line.contains("error")
                        || line.contains("Error")
                        || line.contains("certificate")
                        || line.contains("exited")
                        || line.contains("refus")
                })
                .cloned()
                .collect();
            let first: Vec<String> = messages.iter().take(15).cloned().collect();
            panic!(
                "the successor never refused with {needle}; diagnostics: {diagnostics:?}; first: \
                 {first:?}"
            );
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
}

#[test]
#[ignore = "heavyweight succession refusal: run explicitly with --ignored on a quiet host"]
fn a_successor_refuses_a_wrong_genesis_pin() {
    let (dir_b, genesis_dir, _, _) = common::test_runtime().block_on(async {
        let suite = suite_lock();
        let _suite_guard = suite.lock().await;
        clear_proposal_isolation();
        rchain_casper::blocks::block_processor::clear_process_block_processor_state();
        let pair = start_observer_pair("wrong-pin").await;
        stop_observer_pair(pair).await
    });
    common::test_runtime().block_on(async {
        let suite = suite_lock();
        let _suite_guard = suite.lock().await;
        clear_proposal_isolation();
        rchain_casper::blocks::block_processor::clear_process_block_processor_state();
        let ports = common::free_ports(6);
        let wrong = "ab".repeat(32);
        let conf = common::successor_conf(
            &dir_b,
            &ports,
            &genesis_dir,
            &wrong,
            common::VALIDATOR_PRIV_HEX,
        );
        let node = common::start(&conf, ports[2], ports[0]).await;
        wait_for_refusal(&node, "differs from pinned genesis").await;
        node.shutdown().await;
    });
}

/// Run the closed observer store's `checkpoint-head` row through the public codec, flip one hex
/// digit of the first attestation's signature, and write it back. The next boot must refuse it.
async fn corrupt_stored_head(dir: &Path) {
    let manager = rchain_casper::storage::rnode_key_value_store_manager(dir);
    let store = manager
        .store("checkpoint-head")
        .await
        .expect("the checkpoint-head store");
    {
        let mut kv = store.lock().await;
        let rows = kv
            .get(&[vec![CHECKPOINT_HEAD_KEY]])
            .expect("read the stored head");
        let bytes = rows
            .into_iter()
            .next()
            .flatten()
            .expect("the observer stored a head certificate");
        let mut certificate: CheckpointCertificate = CheckpointCertificateCodec
            .decode(&bytes)
            .expect("decode the stored head certificate");
        let attestation = certificate
            .attestations
            .first_mut()
            .expect("the head carries at least one attestation");
        let mut signature = attestation.sig.clone();
        let first = signature
            .chars()
            .next()
            .expect("the attestation signature is not empty");
        let replacement = if first == '0' { '1' } else { '0' };
        signature.replace_range(0..1, &replacement.to_string());
        attestation.sig = signature;
        let corrupted = CheckpointCertificateCodec.encode(&certificate);
        kv.put(vec![(vec![CHECKPOINT_HEAD_KEY], corrupted)])
            .expect("write the corrupt head");
    }
    manager.shutdown().await;
}

#[test]
#[ignore = "heavyweight succession refusal: run explicitly with --ignored on a quiet host"]
fn a_successor_refuses_a_corrupt_checkpoint_certificate() {
    let (dir_b, genesis_dir, genesis, _) = common::test_runtime().block_on(async {
        let suite = suite_lock();
        let _suite_guard = suite.lock().await;
        clear_proposal_isolation();
        rchain_casper::blocks::block_processor::clear_process_block_processor_state();
        let pair = start_observer_pair("corrupt-cert").await;
        stop_observer_pair(pair).await
    });
    common::test_runtime().block_on(async {
        let suite = suite_lock();
        let _suite_guard = suite.lock().await;
        clear_proposal_isolation();
        rchain_casper::blocks::block_processor::clear_process_block_processor_state();
        corrupt_stored_head(&dir_b).await;
        let ports = common::free_ports(6);
        let conf = common::successor_conf(
            &dir_b,
            &ports,
            &genesis_dir,
            &genesis,
            common::VALIDATOR_PRIV_HEX,
        );
        let node = common::start(&conf, ports[2], ports[0]).await;
        wait_for_refusal(&node, "failed re-verification at boot").await;
        node.shutdown().await;
    });
}

#[test]
#[ignore = "heavyweight succession refusal: run explicitly with --ignored on a quiet host"]
fn a_successor_refuses_a_foreign_bond_set() {
    let (dir_b, genesis_dir, genesis, _) = common::test_runtime().block_on(async {
        let suite = suite_lock();
        let _suite_guard = suite.lock().await;
        clear_proposal_isolation();
        rchain_casper::blocks::block_processor::clear_process_block_processor_state();
        let pair = start_observer_pair("foreign-bonds").await;
        stop_observer_pair(pair).await
    });
    common::test_runtime().block_on(async {
        let suite = suite_lock();
        let _suite_guard = suite.lock().await;
        clear_proposal_isolation();
        rchain_casper::blocks::block_processor::clear_process_block_processor_state();
        // A disjoint validator set: the stored certificate's signer is not in this set, so it cannot
        // be weighed. The master's own bonds file is never touched.
        let foreign = common::validator_pubkey_hex(common::SECOND_VALIDATOR_PRIV_HEX);
        std::fs::write(genesis_dir.join("bonds.txt"), format!("{foreign} 100\n"))
            .expect("write the foreign bonds");
        let ports = common::free_ports(6);
        let conf = common::successor_conf(
            &dir_b,
            &ports,
            &genesis_dir,
            &genesis,
            common::VALIDATOR_PRIV_HEX,
        );
        let node = common::start(&conf, ports[2], ports[0]).await;
        wait_for_refusal(&node, "not quorate").await;
        node.shutdown().await;
    });
}

#[test]
#[ignore = "heavyweight succession refusal: run explicitly with --ignored on a quiet host"]
fn a_key_outside_the_genesis_bonds_cannot_extend_the_chain() {
    let (dir_b, genesis_dir, genesis, b_anchor) = common::test_runtime().block_on(async {
        let suite = suite_lock();
        let _suite_guard = suite.lock().await;
        clear_proposal_isolation();
        rchain_casper::blocks::block_processor::clear_process_block_processor_state();
        let pair = start_observer_pair("unbonded-key").await;
        stop_observer_pair(pair).await
    });
    common::test_runtime().block_on(async {
        let suite = suite_lock();
        let _suite_guard = suite.lock().await;
        clear_proposal_isolation();
        rchain_casper::blocks::block_processor::clear_process_block_processor_state();
        let ports = common::free_ports(6);
        let conf = common::successor_conf(
            &dir_b,
            &ports,
            &genesis_dir,
            &genesis,
            common::SECOND_VALIDATOR_PRIV_HEX,
        );
        let mut node = common::start(&conf, ports[2], ports[0]).await;
        let base = format!("http://127.0.0.1:{}", ports[0]);
        common::wait_for_http(&mut node, &base).await;
        let client = reqwest::Client::new();
        let status = wait_for_running(&client, &base, b_anchor, Duration::from_secs(90)).await;
        assert_eq!(
            status["proposer"].as_bool(),
            Some(true),
            "holding a validator key is what proposer reports"
        );

        let before = wait_for_finalized(&client, &base, b_anchor, Duration::from_secs(60)).await;

        // **The functional witness is the absence of production.** The node holds a key that is
        // not in the genesis bonds, so the active-set check refuses its proposals and the finalised
        // anchor never advances. An explicit `POST /api/v1/propose` can be withheld earlier by the
        // host-resource guard (`Proposal withheld: resource pressure`), which would make the
        // assertion about *why* it refused depend on the runner; the anchor not moving is the
        // property D8 needs, and on a bonded key autopropose grows it (the happy-path successor).
        tokio::time::sleep(Duration::from_secs(5)).await;
        let after = wait_for_finalized(&client, &base, 0, Duration::from_secs(10)).await;
        assert!(
            after <= before,
            "an unbonded successor extended the chain: before {before}, after {after}"
        );

        node.shutdown().await;
    });
}
