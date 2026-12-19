//! **One reproducible single-host end-to-end capability workload** (#688 A9, first slice).
//!
//! The three pre-Mainnet capability slices were witnessed separately: native federation between two
//! isolated networks (A1, `native_federation.rs`), a two-leg native 2PC through a gateway's admin
//! route (A4, `atomic_txn.rs`), and a committed outbox intent delivered to a foreign CapTP peer
//! (A6, `outbox.rs`). This workload runs all three, one after another, on one host:
//!
//! 1. **sharded atomic** — a two-shard gateway (`gateway_conf`), three two-leg escrow commits
//!    through the admin `POST /api/v1/txn`;
//! 2. **native federation** — two isolated single-shard networks (`standalone_conf` plus an own
//!    network id), five signed remote invokes in each direction;
//! 3. **foreign interop** — a single-shard node with an OCapN listener and its outbox worker, plus
//!    the separate-process `ocapn-outbox-peer` fixture, three committed intents delivered.
//!
//! **This is a composite, not one simultaneous topology.** It is also evidence about how the
//! coordinator and finality interact: the coordinator reads a leg's reply from finalized state, so
//! the gateway runs `autopropose` with the dev deployer key (a state transition in every block).
//! With `propose-on-deploy` alone, finality stalled once a deploy's block was the last transition
//! and a leg's reply stayed invisible past the coordinator's 30 s phase timeout — observed twice
//! while building this witness. With autopropose the commit takes ~18–57 s, and a terminal abort is
//! still possible at the timeout boundary; the workload retries such an abort with a **fresh**
//! transaction id (the same id returns the aborted record) and records every attempt in the report.
//! The report labels the composition and the three scenes; no claim is made about them running
//! concurrently.
//!
//! The phases are correctness assertions with latency observations attached — not a benchmark. No
//! timing value is an assertion. **The test is `#[ignore]`d** and run by
//! `tools/a9-e2e-workload-drill.sh` with `--ignored --exact`: A9 is post-Mainnet and non-gating, and
//! the topology is a drill budget rather than a per-push one.
//!
//! Non-claims: one host, loopback only, in-process node programs plus one fixture peer. This is not
//! a throughput, TPS, multi-validator or multi-shard sizing claim, and it is not an off-host
//! positive. The public Playground–Testnet demo remains #686; the CapTP foreign-peer acceptance is
//! recorded in docs/src/contributor/decision-record-734.md.

mod common;

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rchain_casper::protocol::client::{DeployService, GrpcDeployService};
use rchain_casper::shard_invoke::{
    await_reply, invoke_term, reply_channel, signed_invoke, Arg, ShardOutcome,
};
use rchain_crypto::hash::blake2b256;
use rchain_crypto::private_key::PrivateKey;
use rchain_crypto::public_key::PublicKey;
use rchain_crypto::signatures::secp256k1::Secp256k1;
use rchain_crypto::signatures::signatures_alg::SignaturesAlg;
use rchain_models::ast::Par;
use rchain_models::casper::protocol::casper_message::{
    ChainDomain, DeployData, DeployDomain, SignedDeployData,
};
use rchain_models::casper::protocol::deploy_service::{BlockInfo, DataAtNameQuery};
use rchain_models::rholang::RhoType::{RhoDeployerId, RhoString, RhoTupleN, RhoUri};
use rchain_node::configuration::model::NodeConf;
use rchain_rholang::outbox::op_key;
use rchain_rholang::util::rev_address::RevAddress;
use rchain_shared::base16;
use serde_json::{json, Value};

use common::{
    deploy_conf, free_ports, gateway_conf, standalone_conf, start, start_pair, temp_dir,
    test_runtime, wait_for_http, wait_for_shards_ready, SECOND_VALIDATOR_PRIV_HEX,
    VALIDATOR_PRIV_HEX,
};

const SHARD: &str = "/root";
const CHILD_SHARD: &str = "/root/child";
const SOURCE_NETWORK: &str = "a9-source";
const TARGET_NETWORK: &str = "a9-target";
const POLL: Duration = Duration::from_millis(200);
const TIMEOUT: Duration = Duration::from_secs(180);
const FEDERATION_ROUNDS: usize = 5;
const OUTBOX_ROUNDS: usize = 3;
const TXN_ROUNDS: usize = 3;

const SOURCE_IDENTITY: &str = r#"
new caller(`rho:rchain:deployerId`), reply(`rho:rchain:deployId`) in {
  reply!(*caller)
}
"#;

const INSTALL: &str = r#"
new register(`rho:registry:insertArbitrary`), reply(`rho:rchain:deployId`), echo in {
  contract echo(@"attest", @sourceDeployId, ret) = {
    ret!(("federation-receipt", sourceDeployId))
  } |
  register!((0, *echo), *reply)
}
"#;

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn validator_key() -> PrivateKey {
    PrivateKey::new(base16::decode(VALIDATOR_PRIV_HEX).expect("the gateway validator key"))
}

fn validator_pubkey() -> PublicKey {
    Secp256k1
        .to_public(&validator_key())
        .expect("the gateway validator public key")
}

/// The operation key the node's system process writes: the deployer and the blake2b256 of the
/// caller's nonce text, which is what the enqueue term hashes on chain.
fn intent_key(nonce_text: &[u8]) -> [u8; 32] {
    let nonce: [u8; 32] = blake2b256::hash(nonce_text)
        .try_into()
        .expect("blake2b256 is 32 bytes");
    op_key(validator_pubkey().bytes(), &nonce)
}

// --- configuration -----------------------------------------------------------------------------

/// One isolated single-shard network: its own network id, no bootstrap peer, autopropose on, and a
/// wallet funding its validator's deployer address plus the disposable participant.
fn isolated_network(
    dir: &Path,
    ports: &[u16],
    name: &str,
    validator_hex: &str,
    participant: &RevAddress,
) -> NodeConf {
    let mut conf = standalone_conf(dir, ports, Some(validator_hex));
    conf.protocol_server.network_id = name.to_string();
    conf.protocol_client.network_id = name.to_string();
    conf.protocol_client.bootstrap.clear();
    conf.api_server.port_grpc_external = i32::from(ports[4]);
    conf.peers_discovery.port = i32::from(ports[5]);
    conf.autopropose = true;

    let validator = base16::decode(&common::validator_pubkey_hex(validator_hex)).expect("key");
    let validator = RevAddress::from_deployer_id(&validator).expect("validator address");
    std::fs::write(
        dir.join("wallets.txt"),
        format!(
            "{},1000000000000\n{},1000000000000\n",
            validator.to_base58(),
            participant.to_base58()
        ),
    )
    .expect("fund the network validator and participant");
    conf
}

/// The A6 delivery configuration: one shard, an OCapN listener, and the outbox worker pointed at
/// the fixture peer. Both `autopropose` and `propose-on-deploy` are on because the worker reads
/// **finalized** blocks and propose-on-deploy alone does not advance finality in this build.
fn outbox_node_conf(dir: &Path, ports: &[u16], peer: &str) -> NodeConf {
    let mut conf = deploy_conf(dir, ports);
    conf.api_server.ocapn_listen = Some(format!("127.0.0.1:{}", ports[5]));
    conf.api_server.ocapn_deny_local_dial = false;
    conf.api_server.outbox_worker_enabled = true;
    conf.api_server.outbox_worker_peer = Some(peer.to_string());
    conf.api_server.outbox_worker_poll_interval = Duration::from_millis(100);
    conf.api_server.outbox_worker_delivery_timeout = Duration::from_secs(2);
    conf.autopropose = true;
    conf.propose_on_deploy = true;
    conf
}

// --- the fixture peer --------------------------------------------------------------------------

/// The separate-process CapTP peer. Killing it on drop keeps a failed test from leaking a listener.
struct Peer {
    child: Child,
    sturdyref: String,
    state_dir: PathBuf,
    stderr_path: PathBuf,
    _dir: PathBuf,
}

impl Drop for Peer {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Peer {
    /// Distinct operations in the peer's durable applied set.
    fn applied(&self) -> usize {
        std::fs::read_to_string(self.state_dir.join("outbox-applied.log"))
            .map(|text| text.lines().filter(|line| !line.trim().is_empty()).count())
            .unwrap_or(0)
    }
}

fn spawn_peer(test: &str) -> Peer {
    let dir: PathBuf = temp_dir(test);
    let state_dir = dir.join("peer-state");
    std::fs::create_dir_all(&state_dir).expect("the peer's state directory");
    let stderr_path = state_dir.join("peer.stderr");
    let stderr = std::fs::File::create(&stderr_path).expect("peer stderr file");
    let mut child = Command::new(env!("CARGO_BIN_EXE_ocapn-outbox-peer"))
        .arg("--mode")
        .arg("normal")
        .arg("--state-dir")
        .arg(&state_dir)
        .arg("127.0.0.1:0")
        .stdout(Stdio::piped())
        .stderr(Stdio::from(stderr))
        .spawn()
        .expect("spawn the outbox peer");

    let stdout = child.stdout.take().expect("the peer's stdout");
    let mut reader = BufReader::new(stdout);
    let mut sturdyref = String::new();
    let mut listening = String::new();
    for _ in 0..32 {
        let mut line = String::new();
        if reader
            .read_line(&mut line)
            .expect("read the peer's startup")
            == 0
        {
            break;
        }
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("OUTBOX_PEER_STURDYREF ") {
            sturdyref = rest.to_string();
        } else if let Some(rest) = line.strip_prefix("OUTBOX_PEER_LISTENING ") {
            listening = rest.to_string();
        }
        if !sturdyref.is_empty() && !listening.is_empty() {
            break;
        }
    }
    assert!(
        !sturdyref.is_empty() && !listening.is_empty(),
        "the peer did not publish its address; stderr: {}",
        std::fs::read_to_string(&stderr_path).unwrap_or_default()
    );
    Peer {
        child,
        sturdyref,
        state_dir,
        stderr_path,
        _dir: dir,
    }
}

// --- reads -------------------------------------------------------------------------------------

async fn get_json(client: &reqwest::Client, url: &str) -> Value {
    client
        .get(url)
        .send()
        .await
        .unwrap_or_else(|error| panic!("GET {url}: {error}"))
        .error_for_status()
        .unwrap_or_else(|error| panic!("GET {url}: {error}"))
        .json()
        .await
        .unwrap_or_else(|error| panic!("JSON from {url}: {error}"))
}

/// The genesis block, once the node has stored it.
async fn wait_for_genesis_block(client: &reqwest::Client, base: &str) -> Value {
    let deadline = tokio::time::Instant::now() + TIMEOUT;
    loop {
        if let Ok(response) = client.get(format!("{base}/api/blocks/0/0")).send().await {
            if response.status().is_success() {
                if let Ok(Value::Array(blocks)) = response.json::<Value>().await {
                    if let Some(block) = blocks.into_iter().next() {
                        return block;
                    }
                }
            }
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the genesis block never appeared at {base}"
        );
        tokio::time::sleep(POLL).await;
    }
}

fn genesis_domain(block: &Value) -> ChainDomain {
    ChainDomain::from_hex(block["blockHash"].as_str().expect("a genesis hash"))
        .expect("a chain domain")
}

async fn health_now(client: &reqwest::Client, base: &str) -> Value {
    get_json(client, &format!("{base}/health")).await
}

async fn shards(client: &reqwest::Client, base: &str) -> Value {
    get_json(client, &format!("{base}/api/v1/shards")).await
}

fn shard_row<'a>(shards: &'a Value, shard: &str) -> &'a Value {
    shards["shards"]
        .as_array()
        .and_then(|rows| rows.iter().find(|row| row["shardId"] == shard))
        .unwrap_or_else(|| panic!("shard {shard} in {shards}"))
}

// --- deploy helpers ----------------------------------------------------------------------------

struct TimedDeploy {
    id: Vec<u8>,
    reply: Par,
    admission_ms: f64,
    reply_ms: f64,
}

async fn submit_timed(
    client: &reqwest::Client,
    base: &str,
    deploy: &GrpcDeployService,
    domain: ChainDomain,
    signer: &PrivateKey,
    term: &str,
) -> TimedDeploy {
    let status = get_json(client, &format!("{base}/api/v1/status")).await;
    let height = status["latestBlockNumber"]
        .as_i64()
        .expect("the target height for the deploy anchor");
    let signed = signed_invoke(
        term,
        signer,
        now_ms(),
        1_000_000,
        1,
        height,
        SHARD,
        DeployDomain::Chain(domain),
    )
    .expect("sign the native deploy for the receiving genesis");

    let admitted = Instant::now();
    deploy
        .deploy(&signed)
        .await
        .expect("native deploy admission");
    let admission_ms = admitted.elapsed().as_secs_f64() * 1000.0;

    let awaiting = Instant::now();
    let reply = match await_reply(deploy, &signed.sig, POLL, TIMEOUT).await {
        ShardOutcome::Value(reply) => reply,
        ShardOutcome::Error(error) => panic!("native reply at {base}: {error}"),
    };
    TimedDeploy {
        id: signed.sig,
        reply,
        admission_ms,
        reply_ms: awaiting.elapsed().as_secs_f64() * 1000.0,
    }
}

async fn settle_timed(
    client: &reqwest::Client,
    base: &str,
    id: &[u8],
    label: &str,
) -> (String, f64) {
    let settled = Instant::now();
    let hash = wait_for_settlement_labeled(client, base, id, label).await;
    (hash, settled.elapsed().as_secs_f64() * 1000.0)
}

/// The shared helper panics without the last record; this one names the phase and the stage, which
/// is what distinguishes "still included" from "never admitted".
async fn wait_for_settlement_labeled(
    client: &reqwest::Client,
    base: &str,
    id: &[u8],
    label: &str,
) -> String {
    let id_hex = base16::encode(id);
    let url = format!("{base}/api/v1/deploy-settlement/{id_hex}");
    let deadline = tokio::time::Instant::now() + TIMEOUT;
    let mut last = Value::Null;
    let mut last_stage = String::new();
    loop {
        if let Ok(response) = client.get(&url).send().await {
            if let Ok(settlement) = response.json::<Value>().await {
                assert_ne!(
                    settlement["execution"], "failed",
                    "{label}: the deploy executed with error: {settlement}"
                );
                if settlement["stage"] == "finalizedSuccess" {
                    assert_eq!(settlement["deployId"], id_hex);
                    assert_eq!(settlement["settlementConfirmed"], true);
                    return settlement["blockHash"]
                        .as_str()
                        .expect("the settled inclusion block hash")
                        .to_string();
                }
                let stage = settlement["stage"]
                    .as_str()
                    .unwrap_or("unknown")
                    .to_string();
                if stage != last_stage {
                    println!("{label}: settlement stage {stage}");
                    last_stage = stage;
                }
                last = settlement;
            }
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "{label}: deploy {id_hex} did not settle at {base}; last: {last}"
        );
        tokio::time::sleep(POLL).await;
    }
}

async fn inclusion_block(client: &reqwest::Client, base: &str, hash: &str) -> BlockInfo {
    serde_json::from_value(get_json(client, &format!("{base}/api/block/{hash}")).await)
        .expect("the settled inclusion block")
}

// --- measurement -------------------------------------------------------------------------------

fn write_report(report: &Value) {
    let text = serde_json::to_string_pretty(report).expect("serialize the workload report");
    println!("A9_WORKLOAD_REPORT_BEGIN");
    println!("{text}");
    println!("A9_WORKLOAD_REPORT_END");
    if let Ok(path) = std::env::var("A9_WORKLOAD_REPORT") {
        if let Some(parent) = Path::new(&path).parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        std::fs::write(path, text).expect("write the workload report");
    }
}

fn stats(samples: &[Value], field: &str) -> Value {
    let mut values: Vec<f64> = samples
        .iter()
        .filter_map(|sample| sample[field].as_f64())
        .collect();
    if values.is_empty() {
        return json!({ "n": 0 });
    }
    values.sort_by(f64::total_cmp);
    let n = values.len();
    let median = if n % 2 == 0 {
        (values[n / 2 - 1] + values[n / 2]) / 2.0
    } else {
        values[n / 2]
    };
    json!({
        "n": n,
        "min": values[0],
        "median": median,
        "max": values[n - 1],
    })
}

fn env_or(name: &str, fallback: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| fallback.to_string())
}

/// An observation about the network state at a moment, not a finality certificate.
fn observed_health(health: &Value) -> Value {
    json!({
        "finalizedHeight": health["finalizedHeight"].clone(),
        "finalizedLag": health["finalizedLag"].clone(),
    })
}

// --- scenes ------------------------------------------------------------------------------------

/// Scene 1: three two-leg escrow commits on a dedicated two-shard gateway.
async fn two_leg_scene(http: &reqwest::Client, base: &str, admin: &str) -> (Value, Vec<Value>) {
    let shard_state = shards(http, base).await;
    let topology = json!({
        "role": "two-shard gateway (propose-on-deploy)",
        "shards": [
            { "shard_id": SHARD, "genesis_hash": shard_row(&shard_state, SHARD)["genesisHash"],
              "role": "2PC leg" },
            { "shard_id": CHILD_SHARD,
              "genesis_hash": shard_row(&shard_state, CHILD_SHARD)["genesisHash"],
              "role": "2PC leg" }
        ],
        "admin_port": admin.rsplit(':').next().and_then(|p| p.parse::<u16>().ok()),
    });

    let mut samples = Vec::new();
    for iteration in 0..TXN_ROUNDS {
        let before = shards(http, base).await;
        let root_before = shard_row(&before, SHARD)["latestBlockNumber"].clone();
        let child_before = shard_row(&before, CHILD_SHARD)["latestBlockNumber"].clone();
        let total_started = Instant::now();
        let mut aborted: Vec<Value> = Vec::new();
        // A terminal abort is returned to the caller, so an application retries with a **fresh**
        // transaction id; the same id would return the aborted record. Every attempt is recorded.
        let (txn_id, record, last_commit_ms) = loop {
            let attempt = aborted.len();
            // The admin route decodes `txnId` as hex; a non-hex id is a 400 before the coordinator
            // ever sees it.
            let txn_id = format!("a9{iteration:02x}{attempt:02x}");
            let body = json!({
                "txnId": txn_id,
                "legs": [
                    { "shardId": SHARD, "amount": 30, "to": destination() },
                    { "shardId": CHILD_SHARD, "amount": 40, "to": destination() }
                ]
            });
            let started = Instant::now();
            let response = http
                .post(format!("{admin}/api/v1/txn"))
                .json(&body)
                .send()
                .await
                .expect("POST /api/v1/txn");
            let status = response.status();
            let body_text = response
                .text()
                .await
                .expect("the transaction response body");
            assert_eq!(status, 200, "POST /api/v1/txn: {body_text}");
            let record: Value = serde_json::from_str(&body_text).expect("the transaction record");
            let attempt_ms = started.elapsed().as_secs_f64() * 1000.0;
            if record["state"] == "committed" {
                break (txn_id, record, attempt_ms);
            }
            if let Some(reason) = record["reason"].as_str() {
                if let Some(position) = reason.find("deploy ") {
                    let leg = &reason[position + 7..];
                    let detail =
                        get_json(http, &format!("{base}/api/v1/deploy-status/{leg}")).await;
                    println!("2PC attempt {attempt} aborted; leg deploy status: {detail}");
                }
            }
            let current_health = health_now(http, base).await;
            println!("2PC attempt {attempt} aborted; gateway health: {current_health}");
            aborted.push(record);
            assert!(
                aborted.len() < 3,
                "three transaction attempts aborted for iteration {iteration}: {aborted:?}"
            );
        };
        let commit_ms = last_commit_ms;
        let total_ms = total_started.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(record["txnId"], txn_id);
        assert!(
            record["recordHash"]
                .as_str()
                .is_some_and(|hash| !hash.is_empty()),
            "the receipt is content-addressed: {record}"
        );
        let votes = record["votes"].as_array().expect("the recorded votes");
        assert_eq!(votes.len(), 2, "both legs voted: {record}");
        assert!(
            votes.iter().all(|vote| vote["vote"] == "ready"),
            "every leg is ready: {record}"
        );
        let fetched = get_json(http, &format!("{admin}/api/v1/txn/{txn_id}")).await;
        assert_eq!(fetched, record, "the committed receipt is terminal");
        // The recovery loop may still be finishing its pass when the commit returns; a committed
        // record must leave the in-flight list, but not necessarily within the same tick.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        loop {
            let in_flight = get_json(http, &format!("{admin}/api/v1/txn")).await;
            if in_flight["inFlight"]
                .as_array()
                .is_some_and(|rows| rows.is_empty())
            {
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "a terminal record is still listed in flight: {in_flight}"
            );
            tokio::time::sleep(POLL).await;
        }
        let after = shards(http, base).await;
        let gateway_health = health_now(http, base).await;
        samples.push(json!({
            "iteration": iteration,
            "txn_id": txn_id,
            "attempts": aborted.len() + 1,
            "aborted": &aborted,
            "state": record["state"],
            "record_hash": record["recordHash"],
            "votes": votes,
            "commit_ms": commit_ms,
            "total_ms": total_ms,
            "root_latest_before": root_before,
            "root_latest_after": shard_row(&after, SHARD)["latestBlockNumber"].clone(),
            "child_latest_before": child_before,
            "child_latest_after": shard_row(&after, CHILD_SHARD)["latestBlockNumber"].clone(),
            "primary_health": observed_health(&gateway_health),
            "child_finalized_height": Value::Null,
            "child_finalized_height_reason": "no per-shard finality route",
        }));
    }
    (topology, samples)
}

#[allow(clippy::too_many_arguments)]
async fn federation_direction(
    http: &reqwest::Client,
    target_base: &str,
    target_api: &GrpcDeployService,
    target_domain: ChainDomain,
    source_base: &str,
    source_api: &GrpcDeployService,
    signer: &PrivateKey,
    participant: &str,
    uri: &str,
    source_id: &str,
    direction: &str,
) -> Vec<Value> {
    let source_reference = RhoString::apply(source_id.to_string());
    let term = invoke_term(uri, "attest", &[Arg::Value(source_reference.clone())])
        .expect("build the native capability invocation");
    let expected = RhoTupleN::apply(vec![
        RhoString::apply("federation-receipt".to_string()),
        source_reference,
    ]);

    let mut samples = Vec::new();
    for iteration in 0..FEDERATION_ROUNDS {
        let submission =
            submit_timed(http, target_base, target_api, target_domain, signer, &term).await;
        assert_eq!(submission.reply, expected, "iteration {iteration}");
        let (hash, settle_ms) = settle_timed(
            http,
            target_base,
            &submission.id,
            &format!("{direction} {iteration}"),
        )
        .await;
        let block = inclusion_block(http, target_base, &hash).await;
        let deploy_id = base16::encode(&submission.id);
        let included = block
            .deploys
            .iter()
            .find(|deploy| deploy.sig == deploy_id)
            .expect("the deploy is in its settled block");
        assert_eq!(included.deployer, participant);
        assert!(!included.errored, "the remote invocation executed");

        if iteration == 0 {
            let query = DataAtNameQuery {
                depth: i32::MAX,
                name: reply_channel(&submission.id),
            };
            let replies = target_api
                .listen_for_data_at_name(&query)
                .await
                .expect("the target's reply data");
            assert!(
                replies.iter().any(|entry| {
                    entry.block.block_hash == hash && entry.post_block_data.contains(&expected)
                }),
                "the receipt is in the settled inclusion block"
            );
            let source_replies = source_api
                .listen_for_data_at_name(&query)
                .await
                .expect("the source reply query");
            assert!(
                source_replies
                    .iter()
                    .all(|entry| entry.post_block_data.is_empty()),
                "the reply channel holds nothing on the source network"
            );
        }

        let target_health = health_now(http, target_base).await;
        let target_shards = shards(http, target_base).await;
        samples.push(json!({
            "direction": direction,
            "iteration": iteration,
            "source_base": source_base,
            "deploy_id": deploy_id,
            "admission_ms": submission.admission_ms,
            "reply_ms": submission.reply_ms,
            "settle_ms": settle_ms,
            "inclusion_block": block.block_info.block_number,
            "inclusion_hash": hash,
            "deployer_id": included.deployer,
            "target_health": observed_health(&target_health),
            "target_latest_block_number": shard_row(&target_shards, SHARD)["latestBlockNumber"].clone(),
            "reply_isolation": "empty_on_source",
        }));
    }
    samples
}

fn federation_summary(samples: &[Value]) -> Value {
    let mut summary = serde_json::Map::new();
    for direction in ["source_to_target", "target_to_source"] {
        let direction_samples: Vec<Value> = samples
            .iter()
            .filter(|sample| sample["direction"] == direction)
            .cloned()
            .collect();
        summary.insert(
            direction.to_string(),
            json!({
                "reply_ms": stats(&direction_samples, "reply_ms"),
                "settle_ms": stats(&direction_samples, "settle_ms"),
                "admission_ms": stats(&direction_samples, "admission_ms"),
            }),
        );
    }
    Value::Object(summary)
}

/// A destination `rho:txn` can decode: a literal placeholder is refused (C301).
fn destination() -> String {
    RevAddress::from_public_key(
        &rchain_casper::construct_deploy::default_pub2().expect("fixed key"),
    )
    .expect("a REV address")
    .to_base58()
}

async fn submit_enqueue(
    deploy_port: u16,
    base: &str,
    locator: &str,
    nonce_text: &[u8],
) -> (Vec<u8>, f64) {
    let nonce_hex = base16::encode(nonce_text);
    let term = format!(
        r#"new outbox(`rho:rchain:outbox`), deployerId(`rho:rchain:deployerId`),
               hash(`rho:crypto:blake2b256Hash`), nonceCh, ret, ack in {{
             hash!("{nonce_hex}".hexToBytes(), *nonceCh) |
             for (@nonce <- nonceCh) {{
               outbox!("enqueue", nonce, *deployerId, "{locator}", "apply", "payload", *ret) |
               for (@result <- ret) {{ ack!(result) }}
             }}
           }}"#
    );
    // Anchor at the current height: the outbox scene runs after the chain has produced blocks, and
    // a height-0 anchor would already be outside the deploy lifespan.
    let status = get_json(&reqwest::Client::new(), &format!("{base}/api/v1/status")).await;
    let height = status["latestBlockNumber"].as_i64().unwrap_or(0);
    let data = DeployData {
        attachments: Vec::new(),
        term,
        timestamp: now_ms(),
        phlo_price: 1,
        phlo_limit: 5_000_000,
        valid_after_block_number: height,
        shard_id: SHARD.to_string(),
    };
    let signed = SignedDeployData::sign(
        data,
        &Secp256k1,
        &validator_key(),
        DeployDomain::Chain(genesis_domain_from_blocks(base).await),
    )
    .expect("sign the enqueue deploy");
    let deploy = GrpcDeployService::connect("127.0.0.1", deploy_port.into(), 16 << 20)
        .await
        .expect("deploy gRPC");
    let started = Instant::now();
    deploy
        .deploy(&signed)
        .await
        .expect("the enqueue is admitted");
    (signed.sig, started.elapsed().as_secs_f64() * 1000.0)
}

async fn genesis_domain_from_blocks(base: &str) -> ChainDomain {
    let blocks = get_json(&reqwest::Client::new(), &format!("{base}/api/blocks/0/0")).await;
    let hash = blocks
        .as_array()
        .and_then(|blocks| {
            blocks
                .iter()
                .find(|block| block["blockNumber"].as_i64() == Some(0))
                .and_then(|block| block["blockHash"].as_str())
        })
        .expect("the genesis block");
    ChainDomain::from_hex(hash).expect("the genesis domain")
}

/// Wait for the `/root` row of the read-only outbox surface to report `delivered >= at_least` with
/// nothing pending or refused.
async fn wait_for_outbox_shard(
    client: &reqwest::Client,
    admin: &str,
    shard: &str,
    at_least: usize,
) -> Value {
    let deadline = tokio::time::Instant::now() + TIMEOUT;
    let mut last = Value::Null;
    loop {
        if let Ok(response) = client.get(format!("{admin}/api/v1/outbox")).send().await {
            if let Ok(value) = response.json::<Value>().await {
                if let Some(row) = value["shards"]
                    .as_array()
                    .and_then(|rows| rows.iter().find(|row| row["shard"] == shard))
                {
                    let delivered = row["delivered"].as_u64().unwrap_or(0) as usize;
                    let pending = row["pending"].as_u64().unwrap_or(0);
                    let refused = row["refused"].as_u64().unwrap_or(0);
                    if delivered >= at_least && pending == 0 && refused == 0 {
                        return row.clone();
                    }
                }
                last = value;
            }
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the {shard} outbox never delivered {at_least}; last: {last}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[ignore = "heavyweight: three sequential node topologies + fixture peer; drill-only measured workload"]
#[test]
fn a_reproducible_single_host_workload_composes_federation_2pc_and_outbox() {
    test_runtime().block_on(async {
        // The 2PC is synchronous in the admin route and its client timeout must exceed the
        // coordinator's own 30 s phase timeout; the other reads are local and fast.
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(120))
            .build()
            .expect("http client");

        let mut report = json!({
            "schema": "a9-e2e-workload-v1",
            "generated_at_unix_ms": now_ms(),
            "provenance": {
                "source_sha": env_or("A9_SOURCE_SHA", "unset"),
                "test_binary_sha256": env_or("A9_BINARY_SHA256", "unset"),
                "peer_sha256": env_or("A9_PEER_SHA256", "unset"),
                "os": std::env::consts::OS,
                "arch": std::env::consts::ARCH,
                "available_parallelism": std::thread::available_parallelism()
                    .map(|n| n.get())
                    .unwrap_or(1),
            },
            "workload": {
                "federation_invocations_per_direction": FEDERATION_ROUNDS,
                "two_leg_commits": TXN_ROUNDS,
                "outbox_deliveries": OUTBOX_ROUNDS,
                "poll_interval_ms": POLL.as_millis(),
                "outbox_poll_interval_ms": 100,
                "timeout_s": TIMEOUT.as_secs(),
            },
            "composition": "three sequential scenes on one host; not one simultaneous topology",
            "topology": {},
            "phases": {},
            "non_claims": [
                "one host, loopback only, in-process node programs plus one fixture peer",
                "three sequential scenes, not one simultaneous topology",
                "latency and settlement observations, not a throughput, TPS or capacity claim",
                "no multi-validator or multi-shard scaling claim",
                "not an off-host positive; the public Playground-Testnet demo remains #686",
                "the foreign peer is the in-tree fixture; CapTP foreign-peer acceptance is decision-record-734",
            ],
        });

        // --- scene 1: the sharded atomic workload --------------------------------------------
        let atomic_dir = temp_dir("a9-e2e-atomic");
        let atomic_ports = free_ports(4);
        let mut atomic_conf = gateway_conf(&atomic_dir, &atomic_ports, VALIDATOR_PRIV_HEX);
        // The coordinator's reply is read from finalized state. On a propose-on-deploy gateway the
        // attestation guard withholds when no new state transition arrives, and a leg's reply can
        // stay invisible past the coordinator's 30 s phase timeout. Autopropose with the dev
        // deployer keeps a state transition in every block, so finality keeps advancing. The
        // workload still retries an aborted transaction with a fresh id and records each attempt.
        atomic_conf.autopropose = true;
        atomic_conf.dev.deployer_private_key = Some(VALIDATOR_PRIV_HEX.to_string());
        let atomic_base = format!("http://127.0.0.1:{}", atomic_ports[0]);
        let atomic_admin = format!("http://127.0.0.1:{}", atomic_ports[1]);
        let mut atomic = start(&atomic_conf, atomic_ports[2], atomic_ports[0]).await;
        wait_for_http(&mut atomic, &atomic_base).await;
        wait_for_shards_ready(&http, &atomic_base).await;
        let (atomic_topology, txn_samples) =
            two_leg_scene(&http, &atomic_base, &atomic_admin).await;
        report["topology"]["two_leg"] = atomic_topology;
        report["phases"]["two_leg_commit"] = json!({
            "samples": &txn_samples,
            "summary": { "commit_ms": stats(&txn_samples, "commit_ms") },
        });
        write_report(&report);
        atomic.shutdown().await;
        std::fs::remove_dir_all(&atomic_dir).expect("remove the atomic scene data");

        // --- scene 2: native federation, both directions -------------------------------------
        let source_dir = temp_dir("a9-e2e-source");
        let target_dir = temp_dir("a9-e2e-target");
        let federation_ports = free_ports(12);
        let (source_ports, target_ports) = federation_ports.split_at(6);
        let (signer, pubkey) = Secp256k1.new_key_pair();
        let participant = RevAddress::from_public_key(&pubkey).expect("participant address");
        let participant_hex = base16::encode(pubkey.bytes());
        let source_conf = isolated_network(
            &source_dir,
            source_ports,
            SOURCE_NETWORK,
            VALIDATOR_PRIV_HEX,
            &participant,
        );
        let target_conf = isolated_network(
            &target_dir,
            target_ports,
            TARGET_NETWORK,
            SECOND_VALIDATOR_PRIV_HEX,
            &participant,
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
        wait_for_shards_ready(&http, &source_base).await;
        wait_for_shards_ready(&http, &target_base).await;

        let source_api = GrpcDeployService::connect("127.0.0.1", source_ports[4].into(), 16 << 20)
            .await
            .expect("source deploy service");
        let target_api = GrpcDeployService::connect("127.0.0.1", target_ports[4].into(), 16 << 20)
            .await
            .expect("target deploy service");

        let source_genesis = wait_for_genesis_block(&http, &source_base).await;
        let target_genesis = wait_for_genesis_block(&http, &target_base).await;
        let source_domain = genesis_domain(&source_genesis);
        let target_domain = genesis_domain(&target_genesis);
        assert_ne!(source_domain, target_domain, "the networks are distinct");
        let source_status = get_json(&http, &format!("{source_base}/api/v1/status")).await;
        let target_status = get_json(&http, &format!("{target_base}/api/v1/status")).await;
        assert_eq!(source_status["networkId"], SOURCE_NETWORK);
        assert_eq!(target_status["networkId"], TARGET_NETWORK);

        let source_identity = submit_timed(
            &http,
            &source_base,
            &source_api,
            source_domain,
            &signer,
            SOURCE_IDENTITY,
        )
        .await;
        assert_eq!(
            RhoDeployerId::unapply(&source_identity.reply),
            Some(pubkey.bytes())
        );
        let source_identity_id = base16::encode(&source_identity.id);
        let (source_identity_block, _) =
            settle_timed(&http, &source_base, &source_identity.id, "source identity").await;

        let target_identity = submit_timed(
            &http,
            &target_base,
            &target_api,
            target_domain,
            &signer,
            SOURCE_IDENTITY,
        )
        .await;
        assert_eq!(
            RhoDeployerId::unapply(&target_identity.reply),
            Some(pubkey.bytes())
        );
        let target_identity_id = base16::encode(&target_identity.id);
        let (target_identity_block, _) =
            settle_timed(&http, &target_base, &target_identity.id, "target identity").await;

        let install_target = submit_timed(
            &http,
            &target_base,
            &target_api,
            target_domain,
            &PrivateKey::new(base16::decode(SECOND_VALIDATOR_PRIV_HEX).expect("target key")),
            INSTALL,
        )
        .await;
        let target_uri = RhoUri::unapply(&install_target.reply).expect("the target registry URI");
        let install_target_id = base16::encode(&install_target.id);
        let (install_target_block, install_target_ms) =
            settle_timed(&http, &target_base, &install_target.id, "target install").await;

        let install_source = submit_timed(
            &http,
            &source_base,
            &source_api,
            source_domain,
            &validator_key(),
            INSTALL,
        )
        .await;
        let source_uri = RhoUri::unapply(&install_source.reply).expect("the source registry URI");
        let install_source_id = base16::encode(&install_source.id);
        let (install_source_block, install_source_ms) =
            settle_timed(&http, &source_base, &install_source.id, "source install").await;

        let mut federation_samples = Vec::new();
        federation_samples.extend(
            federation_direction(
                &http,
                &target_base,
                &target_api,
                target_domain,
                &source_base,
                &source_api,
                &signer,
                &participant_hex,
                target_uri,
                &source_identity_id,
                "source_to_target",
            )
            .await,
        );
        federation_samples.extend(
            federation_direction(
                &http,
                &source_base,
                &source_api,
                source_domain,
                &target_base,
                &target_api,
                &signer,
                &participant_hex,
                source_uri,
                &target_identity_id,
                "target_to_source",
            )
            .await,
        );
        assert_eq!(federation_samples.len(), 2 * FEDERATION_ROUNDS);

        report["topology"]["federation"] = json!({
            "source": {
                "network_id": SOURCE_NETWORK,
                "genesis_hash": source_domain.to_hex(),
                "http_port": source.http_port,
            },
            "target": {
                "network_id": TARGET_NETWORK,
                "genesis_hash": target_domain.to_hex(),
                "http_port": target.http_port,
            },
            "setup": {
                "source_to_target_install": {
                    "deploy_id": install_target_id,
                    "block": install_target_block,
                    "settle_ms": install_target_ms,
                },
                "target_to_source_install": {
                    "deploy_id": install_source_id,
                    "block": install_source_block,
                    "settle_ms": install_source_ms,
                },
                "identity": {
                    "source_deploy_id": source_identity_id,
                    "source_block": source_identity_block,
                    "target_deploy_id": target_identity_id,
                    "target_block": target_identity_block,
                },
            },
        });
        report["phases"]["federation"] = json!({
            "samples": &federation_samples,
            "summary": federation_summary(&federation_samples),
        });
        write_report(&report);
        source.shutdown().await;
        target.shutdown().await;
        std::fs::remove_dir_all(&source_dir).expect("remove the source data");
        std::fs::remove_dir_all(&target_dir).expect("remove the target data");

        // --- scene 3: foreign outbox delivery -------------------------------------------------
        // The peer goes first: `free_ports` probes by binding, so it cannot hand a node a port the
        // already-running peer holds.
        let peer = spawn_peer("a9-e2e-peer");
        let outbox_dir = temp_dir("a9-e2e-outbox");
        let outbox_ports = free_ports(6);
        let outbox_conf = outbox_node_conf(&outbox_dir, &outbox_ports, &peer.sturdyref);
        let outbox_base = format!("http://127.0.0.1:{}", outbox_ports[0]);
        let outbox_admin = format!("http://127.0.0.1:{}", outbox_ports[1]);
        let mut outbox_node = start(&outbox_conf, outbox_ports[2], outbox_ports[0]).await;
        wait_for_http(&mut outbox_node, &outbox_base).await;
        wait_for_shards_ready(&http, &outbox_base).await;
        let outbox_genesis = wait_for_genesis_block(&http, &outbox_base).await;

        let mut outbox_samples = Vec::new();
        for iteration in 0..OUTBOX_ROUNDS {
            let nonce_text = format!("a9-outbox-{iteration}");
            let (deploy_id, submit_ms) = submit_enqueue(
                outbox_ports[4],
                &outbox_base,
                &peer.sturdyref,
                nonce_text.as_bytes(),
            )
            .await;
            let (block_hash, settle_ms) = settle_timed(
                &http,
                &outbox_base,
                &deploy_id,
                &format!("outbox {iteration}"),
            )
            .await;
            let block = inclusion_block(&http, &outbox_base, &block_hash).await;

            let entry = outbox_node
                .native_state()
                .outbox_entry(&intent_key(nonce_text.as_bytes()))
                .await
                .expect("read the committed outbox entry")
                .expect("the enqueue committed an entry");
            assert_eq!(entry.method, "apply", "the intent's method is committed");

            let row = wait_for_outbox_shard(&http, &outbox_admin, SHARD, iteration + 1).await;
            assert_eq!(
                peer.applied(),
                iteration + 1,
                "the peer applied each distinct operation once; stderr: {}",
                std::fs::read_to_string(&peer.stderr_path).unwrap_or_default()
            );
            let node_health = health_now(&http, &outbox_base).await;
            outbox_samples.push(json!({
                "iteration": iteration,
                "nonce": nonce_text,
                "op_key": base16::encode(&intent_key(nonce_text.as_bytes())),
                "deploy_id": base16::encode(&deploy_id),
                "submit_ms": submit_ms,
                "settle_ms": settle_ms,
                "inclusion_block": block.block_info.block_number,
                "intent_method": entry.method,
                "delivered_total": row["delivered"],
                "pending": row["pending"],
                "refused": row["refused"],
                "peer_applied_total": peer.applied(),
                "primary_health": observed_health(&node_health),
            }));
        }

        report["topology"]["outbox"] = json!({
            "node": {
                "role": "single-shard node with the outbox worker",
                "shard_id": SHARD,
                "genesis_hash": genesis_domain(&outbox_genesis).to_hex(),
                "http_port": outbox_node.http_port,
            },
            "peer": { "binary": "ocapn-outbox-peer", "mode": "normal" },
        });
        report["phases"]["foreign_outbox"] = json!({
            "samples": &outbox_samples,
            "summary": { "settle_ms": stats(&outbox_samples, "settle_ms") },
        });
        report["result"] = json!({
            "federation_samples": federation_samples.len(),
            "two_leg_commits": txn_samples.len(),
            "outbox_deliveries": outbox_samples.len(),
        });
        write_report(&report);

        outbox_node.shutdown().await;
        std::fs::remove_dir_all(&outbox_dir).expect("remove the outbox data");
        drop(peer);
    });
}
