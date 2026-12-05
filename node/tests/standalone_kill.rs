//! **Abrupt kill (SIGKILL) durability** (A10 / D8, #712).
//!
//! The in-process succession tests stop nodes with `shutdown()`. This binary is the real abrupt-stop
//! witness: it spawns the shipped `rnode` binary, lets it persist a REV transfer, kills the process
//! with `SIGKILL`, restarts on the same data directory, and asserts the finalised state and the
//! deploy effect survived with no duplicate.
//!
//! The faucet is used only to produce a signed transfer; its node-local ledger is not the witness.
//! The recipient's finalised balance and the deploy's inclusion block are chain state.

mod common;

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use rchain_node::api::faucet::FAUCET_AMOUNT;
use serde_json::{json, Value};

/// One spawned node, killed and reaped on drop so a panicking test cannot leave a child behind.
struct ChildGuard(Option<Child>);

impl ChildGuard {
    /// The exit status if the node has already gone. A wait that times out against a dead child is
    /// a different fact from one that times out against a live one, and the panic must say which.
    fn exited(&mut self) -> Option<std::process::ExitStatus> {
        self.0
            .as_mut()
            .and_then(|child| child.try_wait().ok().flatten())
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        if let Some(mut child) = self.0.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// The last lines the node wrote, for a wait that timed out. The node's log goes to stderr; without
/// this a startup stall is indistinguishable from a startup that was merely slow.
fn node_log_tail(path: &Path) -> String {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let lines: Vec<&str> = text.lines().collect();
    let tail = lines
        .iter()
        .skip(lines.len().saturating_sub(60))
        .copied()
        .collect::<Vec<_>>()
        .join("\n");
    if tail.is_empty() {
        "<the node wrote nothing>".to_string()
    } else {
        tail
    }
}

/// Ports are `[http, admin-http, grpc-internal, protocol, discovery, grpc-external]`.
fn spawn(
    dir: &Path,
    log: &Path,
    ports: &[u16],
    bonds: &Path,
    wallets: &Path,
    key: &Path,
    pin: Option<&str>,
) -> ChildGuard {
    let log_file = std::fs::File::create(log).expect("create the node log");
    let log_err = log_file.try_clone().expect("clone the node log");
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
            "--data-dir",
        ])
        .arg(dir)
        .arg("--bonds-file")
        .arg(bonds)
        .arg("--wallets-file")
        .arg(wallets)
        .arg("--validator-private-key-path")
        .arg(key);
    let http = ports[0].to_string();
    let admin = ports[1].to_string();
    let grpc_internal = ports[2].to_string();
    let protocol = ports[3].to_string();
    let discovery = ports[4].to_string();
    let grpc_external = ports[5].to_string();
    command
        .args([
            "--deployer-private-key",
            common::VALIDATOR_PRIV_HEX,
            "--api-port-http",
            http.as_str(),
            "--api-port-admin-http",
            admin.as_str(),
            "--api-port-grpc-internal",
            grpc_internal.as_str(),
            "--protocol-port",
            protocol.as_str(),
            "--discovery-port",
            discovery.as_str(),
            "--api-port-grpc-external",
            grpc_external.as_str(),
        ])
        .stdout(Stdio::from(log_file))
        .stderr(Stdio::from(log_err));
    if let Some(pin) = pin {
        command.args(["--expected-genesis-hash", pin]);
    }
    ChildGuard(Some(command.spawn().expect("spawn rnode")))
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

async fn wait_http(client: &reqwest::Client, base: &str) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        if let Ok(response) = client.get(format!("{base}/version")).send().await {
            if response.status().is_success() {
                return;
            }
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the node's HTTP surface never came up at {base}"
        );
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
}

/// The stored checkpoint anchor, or `-1` before the first certificate.
async fn anchor(client: &reqwest::Client, base: &str) -> i64 {
    let status = get_json(client, &format!("{base}/api/v1/status")).await;
    status["checkpoint"]["anchorHeight"].as_i64().unwrap_or(-1)
}

async fn wait_anchor(client: &reqwest::Client, base: &str, at_least: i64) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(120);
    loop {
        if anchor(client, base).await >= at_least {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the node never reached checkpoint anchor {at_least} at {base}"
        );
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
}

async fn genesis_hash(
    client: &reqwest::Client,
    base: &str,
    node: &mut ChildGuard,
    log: &Path,
) -> String {
    // Genesis is the cold path — the bootstrap contracts run before the shard has an identity — and
    // a loaded runner has come within seconds of the old 60 s bound. The neighbouring waits allow
    // 120 s; this one does too.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(120);
    loop {
        // A live node that has not answered yet and a node that has gone are different failures; say
        // which one this is instead of waiting out the clock on a corpse.
        if let Some(status) = node.exited() {
            panic!(
                "the node exited ({status}) before reporting its genesis at {base}\nnode log:\n{}",
                node_log_tail(log)
            );
        }
        let value = get_json(client, &format!("{base}/api/v1/shards")).await;
        let hash = value["shards"]
            .as_array()
            .and_then(|shards| shards.iter().find(|s| s["primary"].as_bool() == Some(true)))
            .and_then(|s| s["genesisHash"].as_str())
            .unwrap_or_default()
            .to_string();
        if !hash.is_empty() {
            return hash;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the primary shard never reported its genesis at {base}\n\
             last /api/v1/shards response: {value}\nnode log:\n{}",
            node_log_tail(log)
        );
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
}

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

async fn wait_deploy_block(client: &reqwest::Client, base: &str, deploy_id: &str) -> i64 {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(120);
    loop {
        if let Ok(response) = client
            .get(format!("{base}/api/v1/deploy-status/{deploy_id}"))
            .send()
            .await
        {
            if response.status().is_success() {
                if let Ok(value) = response.json::<Value>().await {
                    if let Some(error) = value.get("ProcessedWithError") {
                        panic!("the transfer was replayed with error: {error}");
                    }
                    if let Some(block) = value
                        .get("ProcessedWithSuccess")
                        .and_then(|s| s.get("block"))
                        .and_then(|b| b.get("blockNumber"))
                        .and_then(Value::as_i64)
                    {
                        return block;
                    }
                }
            }
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the transfer never reached a block at {base}"
        );
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
}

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

async fn wait_balance(client: &reqwest::Client, base: &str, address: &str) -> i64 {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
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

/// **SIGKILL a standalone node; its finalised transfer survives exactly once.**
#[test]
fn a_sigkilled_standalone_keeps_finalised_state_without_duplicating_an_effect() {
    common::test_runtime().block_on(async {
        let dir: PathBuf = common::temp_dir("a10-sigkill");
        let recipient = common::rev_address_for(
            "4444444444444444444444444444444444444444444444444444444444444444",
        );
        let key_path = dir.join("validator.hex");
        std::fs::write(&key_path, common::VALIDATOR_PRIV_HEX).expect("write the validator key");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&key_path, std::fs::Permissions::from_mode(0o600))
                .expect("key mode 0600");
        }
        let bonds = dir.join("bonds.txt");
        std::fs::write(
            &bonds,
            format!(
                "{} 100\n",
                common::validator_pubkey_hex(common::VALIDATOR_PRIV_HEX)
            ),
        )
        .expect("write bonds");
        let wallets = dir.join("wallets.txt");
        std::fs::write(
            &wallets,
            format!("{},1000000000000\n", common::DEPLOYER_REV_ADDR),
        )
        .expect("write wallets");

        let client = reqwest::Client::new();

        // --- first run ----------------------------------------------------------------------
        let ports = common::free_ports(6);
        let base = format!("http://127.0.0.1:{}", ports[0]);
        let first_log = dir.join("node-first.log");
        let mut first = spawn(&dir, &first_log, &ports, &bonds, &wallets, &key_path, None);
        wait_http(&client, &base).await;
        let genesis = genesis_hash(&client, &base, &mut first, &first_log).await;
        wait_anchor(&client, &base, 1).await;
        let deploy_id = faucet(&client, &base, &recipient).await;
        let transfer_block = wait_deploy_block(&client, &base, &deploy_id).await;
        wait_anchor(&client, &base, transfer_block).await;
        let captured_anchor = anchor(&client, &base).await;
        let status = get_json(&client, &format!("{base}/api/v1/status")).await;
        let anchor_hash = status["checkpoint"]["anchor"]
            .as_str()
            .expect("the certificate names its anchor")
            .to_string();
        let recipient_before = wait_balance(&client, &base, &recipient).await;
        assert_eq!(
            recipient_before, FAUCET_AMOUNT,
            "the first run's transfer is finalised state"
        );

        // --- SIGKILL and restart ------------------------------------------------------------
        drop(first); // the guard's Drop kills and reaps the child
        let ports = common::free_ports(6);
        let base = format!("http://127.0.0.1:{}", ports[0]);
        let second_log = dir.join("node-second.log");
        let mut second = spawn(
            &dir,
            &second_log,
            &ports,
            &bonds,
            &wallets,
            &key_path,
            Some(&genesis),
        );
        wait_http(&client, &base).await;

        assert_eq!(
            genesis_hash(&client, &base, &mut second, &second_log).await,
            genesis,
            "the restart kept the genesis identity"
        );
        wait_anchor(&client, &base, captured_anchor).await;
        let block = get_json(&client, &format!("{base}/api/block/{anchor_hash}")).await;
        assert_eq!(
            block["blockInfo"]["blockNumber"].as_i64(),
            Some(captured_anchor),
            "the captured finalised anchor is still the block at that height"
        );
        assert_eq!(
            wait_deploy_block(&client, &base, &deploy_id).await,
            transfer_block,
            "the transfer is still in exactly one block"
        );
        assert_eq!(
            wait_balance(&client, &base, &recipient).await,
            recipient_before,
            "SIGKILL did not duplicate the transfer's effect"
        );
    });
}
