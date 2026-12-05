//! **The native/foreign outbox end to end** (#688 A6/D6).
//!
//! A deploy commits a foreign-call intent with `rho:rchain:outbox`; the node's worker delivers it
//! to a separate-process CapTP peer after it finalizes. The arms here are the D6 failure matrix:
//!
//! * delivered exactly once;
//! * a lost reply retried under the same operation key, with the peer applying once;
//! * a foreign refusal recorded as terminal while the block stays finalized;
//! * an unreachable peer leaving the intent `Pending` while finality is unaffected;
//! * native deploys and the committed intent surviving with the worker disabled.
//!
//! The peer is `ocapn-outbox-peer`, the fixture binary beside this test: an idempotent, persistent
//! sink whose `--mode` selects the failure. It is a foreign *process*, so a lost reply really is a
//! lost reply rather than a mocked error.

mod common;

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use rchain_casper::protocol::client::{DeployService, GrpcDeployService};
use rchain_crypto::hash::blake2b256;
use rchain_crypto::private_key::PrivateKey;
use rchain_crypto::public_key::PublicKey;
use rchain_crypto::signatures::secp256k1::Secp256k1;
use rchain_crypto::signatures::signatures_alg::SignaturesAlg;
use rchain_models::casper::protocol::casper_message::{
    ChainDomain, DeployData, DeployDomain, SignedDeployData,
};
use rchain_node::configuration::model::NodeConf;
use rchain_rholang::outbox::op_key;
use rchain_shared::base16;

use common::{
    deploy_conf, free_ports, temp_dir, test_runtime, wait_for_settlement, VALIDATOR_PRIV_HEX,
};

const SHARD: &str = "/root";

fn validator_key() -> PrivateKey {
    PrivateKey::new(base16::decode(VALIDATOR_PRIV_HEX).expect("the validator key"))
}

fn deployer_pubkey() -> PublicKey {
    Secp256k1
        .to_public(&validator_key())
        .expect("the validator public key")
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn intent_key(nonce_text: &[u8]) -> [u8; 32] {
    let nonce: [u8; 32] = blake2b256::hash(nonce_text)
        .try_into()
        .expect("blake2b256 is 32 bytes");
    op_key(deployer_pubkey().bytes(), &nonce)
}

async fn wait_for_genesis(base: &str) {
    let client = reqwest::Client::new();
    // A spawned node runs the same ceremony as an in-process one but pays a process start too; the
    // in-process tests' 30 s is not enough headroom on a loaded host.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(120);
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

/// The deploy domain for this shard: the genesis block's hash, read at height 0.
///
/// `GET /api/blocks` serves the **tip** only (`get_blocks(1)`). With `--autopropose` the tip leaves
/// block 0 before the first deploy is submitted — earlier still on a loaded runner — so asking for
/// the tip and searching it for block 0 is a race the test can lose. Height 0 is always genesis.
async fn genesis_domain(base: &str) -> ChainDomain {
    let blocks: serde_json::Value = reqwest::Client::new()
        .get(format!("{base}/api/blocks/0/0"))
        .send()
        .await
        .expect("blocks read")
        .json()
        .await
        .expect("blocks json");
    let hash = blocks
        .as_array()
        .and_then(|blocks| {
            blocks
                .iter()
                .find(|b| b["blockNumber"].as_i64() == Some(0))
                .and_then(|b| b["blockHash"].as_str())
        })
        .expect("the genesis block");
    ChainDomain::from_hex(hash).expect("a genesis hash")
}

/// A spawned fixture peer. Killing it on drop keeps a failed test from leaking a listener.
struct Peer {
    child: Child,
    sturdyref: String,
    /// The address the peer printed, so a crash arm can bring it back on the same port.
    addr: String,
    state_dir: PathBuf,
    stderr_path: PathBuf,
    _dir: Option<PathBuf>,
}

impl Drop for Peer {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Peer {
    /// Lines in the peer's durable applied set: the number of *distinct* operations it applied.
    fn applied(&self) -> usize {
        std::fs::read_to_string(self.state_dir.join("outbox-applied.log"))
            .map(|text| text.lines().filter(|l| !l.trim().is_empty()).count())
            .unwrap_or(0)
    }

    fn stderr(&self) -> String {
        std::fs::read_to_string(&self.stderr_path).unwrap_or_default()
    }
}

fn spawn_peer(test: &str, mode: &str) -> Peer {
    spawn_peer_at(test, mode, "127.0.0.1:0", None)
}

/// Spawn a peer, optionally at a fixed address over an existing state directory (the crash arms
/// need the same port and the same applied set after the first peer exits).
fn spawn_peer_at(test: &str, mode: &str, addr: &str, state_dir: Option<&Path>) -> Peer {
    let (own_dir, state_dir) = match state_dir {
        Some(path) => (None, path.to_path_buf()),
        None => {
            let dir = temp_dir(test);
            let state = dir.join("peer-state");
            (Some(dir), state)
        }
    };
    std::fs::create_dir_all(&state_dir).expect("the peer's state directory");
    let stderr_path = state_dir.join("peer.stderr");
    let stderr = std::fs::File::create(&stderr_path).expect("peer stderr file");
    let mut child = Command::new(env!("CARGO_BIN_EXE_ocapn-outbox-peer"))
        .arg("--mode")
        .arg(mode)
        .arg("--state-dir")
        .arg(&state_dir)
        .arg(addr)
        .stdout(Stdio::piped())
        .stderr(Stdio::from(stderr))
        .spawn()
        .expect("spawn the outbox peer");

    let stdout = child.stdout.take().expect("the peer's stdout");
    let mut reader = BufReader::new(stdout);
    let mut sturdyref = String::new();
    let mut listening = String::new();
    for _ in 0..16 {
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
        addr: listening,
        state_dir,
        stderr_path,
        _dir: own_dir,
    }
}

/// A standalone node with the outbox worker configured, plus its own tcp-testing-only listener.
fn outbox_conf(dir: &Path, ports: &[u16], peer: &str, enabled: bool) -> NodeConf {
    let mut conf = deploy_conf(dir, ports);
    conf.api_server.ocapn_listen = Some(format!("127.0.0.1:{}", ports[5]));
    // One validator: propose on each admitted deploy, with the timer as the attestation fallback.
    // `propose-on-deploy` alone is not sufficient for finality in this build
    // (`node/tests/channel_proxy.rs`'s note).
    conf.autopropose = true;
    conf.propose_on_deploy = true;
    conf.api_server.outbox_worker_enabled = enabled;
    conf.api_server.outbox_worker_peer = Some(peer.to_string());
    conf.api_server.outbox_worker_poll_interval = Duration::from_millis(100);
    // Short enough to keep a lost-reply arm quick, long enough for a loopback handshake.
    conf.api_server.outbox_worker_delivery_timeout = Duration::from_millis(700);
    conf
}

/// Submit one enqueue deploy and return its signature. `propose_on_deploy` produces the block; the
/// explicit propose keeps the test independent of that setting.
async fn submit_enqueue(deploy_port: u16, base: &str, locator: &str, nonce_text: &[u8]) -> Vec<u8> {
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
    let data = DeployData {
        attachments: Vec::new(),
        term,
        timestamp: now_ms(),
        phlo_price: 1,
        phlo_limit: 5_000_000,
        valid_after_block_number: 0,
        shard_id: SHARD.to_string(),
    };
    let signed = SignedDeployData::sign(
        data,
        &Secp256k1,
        &validator_key(),
        DeployDomain::Chain(genesis_domain(base).await),
    )
    .expect("sign the enqueue deploy");
    let deploy_id = signed.sig.clone();
    let deploy = GrpcDeployService::connect("127.0.0.1", deploy_port as i32, 16 << 20)
        .await
        .expect("deploy gRPC");
    deploy.deploy(&signed).await.expect("deploy accepted");
    deploy_id
}

async fn wait_for_outbox(
    client: &reqwest::Client,
    admin: &str,
    ready: impl Fn(&serde_json::Value) -> bool,
) -> serde_json::Value {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    let mut last = serde_json::Value::Null;
    loop {
        if let Ok(resp) = client.get(format!("{admin}/api/v1/outbox")).send().await {
            if let Ok(value) = resp.json::<serde_json::Value>().await {
                if ready(&value) {
                    return value;
                }
                last = value;
            }
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the outbox never reached the expected state; last: {last}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

fn root(value: &serde_json::Value) -> &serde_json::Value {
    &value["shards"][0]
}

#[test]
fn an_enqueue_commits_and_the_worker_delivers_it_exactly_once() {
    let dir = temp_dir("outbox-deliver");
    let peer = spawn_peer("outbox-deliver-peer", "normal");
    let ports = free_ports(6);
    let conf = outbox_conf(&dir, &ports, &peer.sturdyref, true);

    test_runtime().block_on(async {
        let node = common::start(&conf, ports[2], ports[0]).await;
        let base = format!("http://127.0.0.1:{}", ports[0]);
        let admin = format!("http://127.0.0.1:{}", ports[1]);
        wait_for_genesis(&base).await;

        let nonce = b"outbox-deliver-once";
        let deploy_id = submit_enqueue(ports[4], &base, &peer.sturdyref, nonce).await;
        wait_for_settlement(&reqwest::Client::new(), &base, &deploy_id).await;

        // The intent is committed in the node's finalized state.
        let key = intent_key(nonce);
        let entry = node
            .native_state()
            .outbox_entry(&key)
            .await
            .expect("read the entry")
            .expect("the intent is committed");
        assert_eq!(entry.method, "apply");

        let client = reqwest::Client::new();
        let value = wait_for_outbox(&client, &admin, |v| {
            root(v)["delivered"].as_u64() == Some(1)
        })
        .await;
        assert_eq!(root(&value)["pending"], 0);
        assert_eq!(peer.applied(), 1, "the peer applied exactly once");
        node.shutdown().await;
    });
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_lost_reply_is_retried_and_the_peer_applies_once() {
    let dir = temp_dir("outbox-lost-reply");
    let peer = spawn_peer("outbox-lost-reply-peer", "drop-reply-once");
    let ports = free_ports(6);
    let conf = outbox_conf(&dir, &ports, &peer.sturdyref, true);

    test_runtime().block_on(async {
        let node = common::start(&conf, ports[2], ports[0]).await;
        let base = format!("http://127.0.0.1:{}", ports[0]);
        let admin = format!("http://127.0.0.1:{}", ports[1]);
        wait_for_genesis(&base).await;

        let nonce = b"outbox-lost-reply";
        let deploy_id = submit_enqueue(ports[4], &base, &peer.sturdyref, nonce).await;
        wait_for_settlement(&reqwest::Client::new(), &base, &deploy_id).await;

        let client = reqwest::Client::new();
        wait_for_outbox(&client, &admin, |v| {
            root(v)["delivered"].as_u64() == Some(1)
        })
        .await;
        assert_eq!(peer.applied(), 1);
        assert!(
            peer.stderr().contains("outbox-peer duplicate"),
            "the retry must reach the peer as a duplicate: {}",
            peer.stderr()
        );
        node.shutdown().await;
    });
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_foreign_refusal_leaves_native_finality_untouched() {
    let dir = temp_dir("outbox-refusal");
    let peer = spawn_peer("outbox-refusal-peer", "refuse");
    let ports = free_ports(6);
    let conf = outbox_conf(&dir, &ports, &peer.sturdyref, true);

    test_runtime().block_on(async {
        let node = common::start(&conf, ports[2], ports[0]).await;
        let base = format!("http://127.0.0.1:{}", ports[0]);
        let admin = format!("http://127.0.0.1:{}", ports[1]);
        wait_for_genesis(&base).await;

        let nonce = b"outbox-refused";
        let deploy_id = submit_enqueue(ports[4], &base, &peer.sturdyref, nonce).await;
        let block = wait_for_settlement(&reqwest::Client::new(), &base, &deploy_id).await;

        let client = reqwest::Client::new();
        let value =
            wait_for_outbox(&client, &admin, |v| root(v)["refused"].as_u64() == Some(1)).await;
        assert_eq!(root(&value)["delivered"], 0);
        assert_eq!(peer.applied(), 0, "a refusal applies nothing");

        // The block that carried the intent is still finalized, and the intent is still committed:
        // a foreign outcome did not touch native finality.
        let is_final: bool = client
            .get(format!("{base}/api/is-finalized/{block}"))
            .send()
            .await
            .expect("is-finalized")
            .json()
            .await
            .expect("is-finalized json");
        assert!(is_final, "the intent's block remains finalized");
        assert!(node
            .native_state()
            .outbox_entry(&intent_key(nonce))
            .await
            .expect("read the entry")
            .is_some());
        node.shutdown().await;
    });
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_unreachable_peer_holds_the_intent_while_the_block_stays_final() {
    let dir = temp_dir("outbox-unreachable");
    let peer = spawn_peer("outbox-unreachable-peer", "normal");
    let sturdyref = peer.sturdyref.clone();
    // Take the peer away before the node starts: the peer's port is now closed.
    drop(peer);
    let ports = free_ports(6);
    let conf = outbox_conf(&dir, &ports, &sturdyref, true);

    test_runtime().block_on(async {
        let node = common::start(&conf, ports[2], ports[0]).await;
        let base = format!("http://127.0.0.1:{}", ports[0]);
        let admin = format!("http://127.0.0.1:{}", ports[1]);
        wait_for_genesis(&base).await;

        let nonce = b"outbox-unreachable";
        let deploy_id = submit_enqueue(ports[4], &base, &sturdyref, nonce).await;
        wait_for_settlement(&reqwest::Client::new(), &base, &deploy_id).await;

        let client = reqwest::Client::new();
        let value = wait_for_outbox(&client, &admin, |v| {
            root(v)["pending"].as_u64() == Some(1) && root(v)["entries"][0]["lastError"].is_string()
        })
        .await;
        assert_eq!(root(&value)["delivered"], 0);
        node.shutdown().await;
    });
    let _ = std::fs::remove_dir_all(&dir);
}

/// A spawned `rnode`, killed and reaped on drop.
struct SpawnedNode(Option<Child>);

impl Drop for SpawnedNode {
    fn drop(&mut self) {
        if let Some(mut child) = self.0.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl SpawnedNode {
    fn kill_now(&mut self) {
        if let Some(mut child) = self.0.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// A config file carrying only the outbox keys; the rest comes from `defaults.conf` and the CLI.
fn write_outbox_config(dir: &Path, ocapn_port: u16, peer: &str) -> PathBuf {
    let path = dir.join("outbox.conf");
    std::fs::write(
        &path,
        format!(
            r#"api-server {{
  ocapn-listen = "127.0.0.1:{ocapn_port}"
  ocapn-deny-local-dial = false
  outbox-worker-enabled = true
  outbox-worker-peer = "{peer}"
  outbox-worker-poll-interval = 100 milliseconds
  outbox-worker-delivery-timeout = 700 milliseconds
}}
"#
        ),
    )
    .expect("write the outbox config");
    path
}

/// Spawn the shipped binary. Ports are
/// `[http, admin-http, grpc-internal, protocol, discovery, grpc-external, ocapn]`.
fn spawn_rnode(
    dir: &Path,
    key: &Path,
    bonds: &Path,
    wallets: &Path,
    ports: &[u16],
    config: &Path,
    pin: Option<&str>,
    log: &Path,
) -> SpawnedNode {
    let mut command = Command::new(env!("CARGO_BIN_EXE_rnode"));
    command
        .args([
            "run",
            "-s",
            "--dev-mode",
            "--autopropose",
            "--propose-on-deploy",
            "--no-upnp",
            "--allow-under-minimum",
            "--accept-under-minimum-risk",
            "--host",
            "127.0.0.1",
            "--config-file",
        ])
        .arg(config)
        .arg("--data-dir")
        .arg(dir)
        .arg("--bonds-file")
        .arg(bonds)
        .arg("--wallets-file")
        .arg(wallets)
        .arg("--validator-private-key-path")
        .arg(key);
    let args = [
        ("--deployer-private-key", VALIDATOR_PRIV_HEX.to_string()),
        ("--api-port-http", ports[0].to_string()),
        ("--api-port-admin-http", ports[1].to_string()),
        ("--api-port-grpc-internal", ports[2].to_string()),
        ("--protocol-port", ports[3].to_string()),
        ("--discovery-port", ports[4].to_string()),
        ("--api-port-grpc-external", ports[5].to_string()),
    ];
    for (flag, value) in args {
        command.arg(flag).arg(value);
    }
    if let Some(pin) = pin {
        command.args(["--expected-genesis-hash", pin]);
    }
    let stderr = std::fs::File::create(log).expect("rnode log file");
    command
        .stdout(Stdio::null())
        .stderr(Stdio::from(stderr))
        .spawn()
        .map(|child| SpawnedNode(Some(child)))
        .expect("spawn rnode")
}

async fn wait_version(client: &reqwest::Client, base: &str, log: &Path) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(120);
    loop {
        if let Ok(response) = client.get(format!("{base}/version")).send().await {
            if response.status().is_success() {
                return;
            }
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the node's HTTP surface never came up at {base}; log:\n{}",
            std::fs::read_to_string(log).unwrap_or_default()
        );
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
}

/// Wait for a stored checkpoint certificate. A restarted node refuses a DAG with blocks but no
/// certificate ("the accepted state cannot be attributed"), so the SIGKILL arm must leave one.
async fn wait_anchor(client: &reqwest::Client, base: &str, at_least: i64) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(420);
    loop {
        if let Ok(resp) = client.get(format!("{base}/api/v1/status")).send().await {
            if let Ok(status) = resp.json::<serde_json::Value>().await {
                if status["checkpoint"]["anchorHeight"].as_i64().unwrap_or(-1) >= at_least {
                    return;
                }
            }
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the node never stored checkpoint anchor {at_least} at {base}"
        );
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

async fn genesis_hash(client: &reqwest::Client, base: &str) -> String {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(120);
    loop {
        if let Ok(resp) = client.get(format!("{base}/api/v1/shards")).send().await {
            if let Ok(value) = resp.json::<serde_json::Value>().await {
                let hash = value["shards"]
                    .as_array()
                    .and_then(|shards| shards.iter().find(|s| s["primary"].as_bool() == Some(true)))
                    .and_then(|s| s["genesisHash"].as_str())
                    .unwrap_or_default()
                    .to_string();
                if !hash.is_empty() {
                    return hash;
                }
            }
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the primary shard never reported its genesis at {base}"
        );
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
}

/// **SIGKILL the node between the peer's application and the node's result record**: the restart
/// must finish the committed intent and the peer must not apply it twice.
///
/// Drill-only: a spawned node's genesis and finality cadence put this arm near five minutes, which
/// is not a per-push budget. `tools/a6-d6-outbox-drill.sh` runs it with `--ignored --exact`; the
/// in-process arms above stay on the push path.
#[ignore = "heavyweight: spawned rnode, SIGKILL, restart"]
#[test]
fn a_sigkilled_node_resumes_the_committed_intent_without_resending_a_delivered_effect() {
    let dir = temp_dir("outbox-sigkill");
    // The peer applies and persists, then exits before it can reply. The node's attempt can never
    // complete, so the kill window is unbounded; the restart needs a peer that answers, over the
    // same state directory and the same address, for the retry to be a duplicate.
    let state_dir = dir.join("peer-state");
    let peer = spawn_peer_at(
        "outbox-sigkill-peer",
        "die-after-apply-once",
        "127.0.0.1:0",
        Some(&state_dir),
    );
    let peer_addr = peer.addr.clone();
    let peer_sturdy = peer.sturdyref.clone();
    let ports = free_ports(7);

    let key = dir.join("validator.hex");
    std::fs::write(&key, VALIDATOR_PRIV_HEX).expect("write the validator key");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o600))
            .expect("key mode 0600");
    }
    let bonds = dir.join("bonds.txt");
    std::fs::write(
        &bonds,
        format!("{} 100\n", common::validator_pubkey_hex(VALIDATOR_PRIV_HEX)),
    )
    .expect("write bonds");
    let wallets = dir.join("wallets.txt");
    std::fs::write(
        &wallets,
        format!("{},1000000000000\n", common::DEPLOYER_REV_ADDR),
    )
    .expect("write wallets");
    let config = write_outbox_config(&dir, ports[6], &peer_sturdy);

    test_runtime().block_on(async {
        let client = reqwest::Client::new();
        let base = format!("http://127.0.0.1:{}", ports[0]);
        let admin = format!("http://127.0.0.1:{}", ports[1]);

        let first_log = dir.join("rnode-first.log");
        let mut node = spawn_rnode(
            &dir, &key, &bonds, &wallets, &ports, &config, None, &first_log,
        );
        wait_version(&client, &base, &first_log).await;
        wait_for_genesis(&base).await;
        let pin = genesis_hash(&client, &base).await;

        let nonce = b"outbox-sigkill";
        submit_enqueue(ports[5], &base, &peer_sturdy, nonce).await;

        // A restart needs a stored checkpoint certificate; the anchor advances only after enough
        // finality, so wait for it before the kill.
        wait_anchor(&client, &base, 1).await;
        // The peer applies (and persists) and then dies without replying, so the node stays
        // `Pending`: the kill lands in the window between the foreign effect and its result record.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(240);
        while peer.applied() == 0 {
            assert!(
                tokio::time::Instant::now() < deadline,
                "the peer never applied the intent"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        node.kill_now();
        drop(peer);

        // Bring a normal peer back on the same address and applied set. Its duplicate check is what
        // makes the restart's retry safe.
        let peer = spawn_peer_at(
            "outbox-sigkill-peer",
            "normal",
            &peer_addr,
            Some(&state_dir),
        );
        assert_eq!(peer.sturdyref, peer_sturdy, "the same peer came back");

        // Restart on the same store and genesis. The worker re-scans the finalized window, finds
        // the committed intent, and retries it under the same operation key.
        let restart_log = dir.join("rnode-restart.log");
        let _restarted = spawn_rnode(
            &dir,
            &key,
            &bonds,
            &wallets,
            &ports,
            &config,
            Some(&pin),
            &restart_log,
        );
        wait_version(&client, &base, &restart_log).await;
        wait_for_genesis(&base).await;

        let value = wait_for_outbox(&client, &admin, |v| {
            root(v)["delivered"].as_u64() == Some(1)
        })
        .await;
        assert_eq!(root(&value)["pending"], 0);
        assert_eq!(peer.applied(), 1, "the peer applied exactly once");
        assert!(
            peer.stderr().contains("outbox-peer duplicate"),
            "the restart's retry must be a duplicate: {}",
            peer.stderr()
        );
    });
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_worker_disabled_leaves_the_intent_committed_and_no_route() {
    let dir = temp_dir("outbox-disabled");
    let ports = free_ports(6);
    // A well-formed sturdyref nothing dials; the worker is off.
    let locator = "ocapn://peer.tcp-testing-only?host=127.0.0.1&port=1/s/AAAA";
    let mut conf = outbox_conf(&dir, &ports, locator, false);
    // The native path must work with no CapTP listener at all.
    conf.api_server.ocapn_listen = None;

    test_runtime().block_on(async {
        let node = common::start(&conf, ports[2], ports[0]).await;
        let base = format!("http://127.0.0.1:{}", ports[0]);
        let admin = format!("http://127.0.0.1:{}", ports[1]);
        wait_for_genesis(&base).await;

        let nonce = b"outbox-disabled";
        let deploy_id = submit_enqueue(ports[4], &base, locator, nonce).await;
        wait_for_settlement(&reqwest::Client::new(), &base, &deploy_id).await;
        assert!(node
            .native_state()
            .outbox_entry(&intent_key(nonce))
            .await
            .expect("read the entry")
            .is_some());

        let response = reqwest::Client::new()
            .get(format!("{admin}/api/v1/outbox"))
            .send()
            .await
            .expect("outbox route");
        assert_eq!(response.status(), reqwest::StatusCode::NOT_FOUND);
        node.shutdown().await;
    });
    let _ = std::fs::remove_dir_all(&dir);
}
