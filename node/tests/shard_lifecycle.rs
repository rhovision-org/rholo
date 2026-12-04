//! **A3 / D3: two authoritative shard partitions with disjoint membership.**
//!
//! One genesis ceremony creates `/root` (bonded to A) and `/root/child` (bonded to B). A is stopped,
//! B's child lane is seeded from A's **stopped** child store, A is restarted with `/root` only, and B
//! runs `/root/child` only. The two partitions then finalise independently; wrong-shard ingress is
//! refused by the member boundary; and a restart replays each lane to its stored certificate.
//!
//! The topology is deliberately a hand-off, not two independent networks: both genesis blocks came
//! from one ceremony, and the child's parent id is `/root`. It is the lifecycle claim A3 needs —
//! create, join, recover, retire — without a protocol change. The certificate-anchored cold join from
//! a *peer* is D-3's `shard_join.rs`; this test uses a stopped-store seed and says so.
//!
//! Run:
//!
//! ```text
//! cargo test -p rchain-node --test shard_lifecycle -- --nocapture
//! ```

mod common;

use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rchain_casper::protocol::client::{DeployService, GrpcDeployService};
use rchain_casper::shard_invoke::signed_invoke;
use rchain_crypto::private_key::PrivateKey;
use rchain_models::casper::protocol::casper_message::{ChainDomain, DeployDomain};
use rchain_node::configuration::model::NodeConf;
use rchain_shared::base16;
use serde_json::Value;

use common::{
    free_ports, multi_shard_conf, seed_shard_store, start, start_pair, temp_dir, test_runtime,
    wait_for_checkpoint_certificate, wait_for_shard_genesis, wait_for_shard_height,
    wait_for_stored_checkpoint, ShardBond, TestNode, VALIDATOR_PRIV_HEX,
};

const ROOT: &str = "/root";
const CHILD: &str = "/root/child";

/// A third validator key whose public key sorts **after** [`VALIDATOR_PRIV_HEX`]'s. Issue #456
/// requires the genesis ceremony's key to be the sorted-first bond on every lane it creates; the
/// child lane therefore bonds A first (stake 1) and this key second (stake 100). B's 100 of 101 is
/// still a strict supermajority, so B finalises the child alone after A retires the membership.
const THIRD_VALIDATOR_PRIV_HEX: &str =
    "1414141414141414141414141414141414141414141414141414141414141414";
const GENESIS_TIMEOUT: Duration = Duration::from_secs(120);
const HEIGHT_TIMEOUT: Duration = Duration::from_secs(120);
const CERTIFICATE_TIMEOUT: Duration = Duration::from_secs(120);

struct LifecyclePair {
    dir_a: PathBuf,
    dir_b: PathBuf,
    a_ports: Vec<u16>,
    b_ports: Vec<u16>,
    root_bond: ShardBond,
    child_bond: ShardBond,
    root_genesis: ChainDomain,
    child_genesis: ChainDomain,
}

impl LifecyclePair {
    /// The `/root`-only config for an alone-restart, on fresh ports so a just-closed listener is
    /// not reused (`Address already in use`).
    fn root_only_conf(&self, ports: &[u16]) -> NodeConf {
        let mut conf = multi_shard_conf(
            &self.dir_a,
            ports,
            std::slice::from_ref(&self.root_bond),
            VALIDATOR_PRIV_HEX,
            VALIDATOR_PRIV_HEX,
        );
        conf
    }

    /// The `/root/child`-only config for an alone-restart, on fresh ports.
    fn child_only_conf(&self, ports: &[u16]) -> NodeConf {
        let mut conf = multi_shard_conf(
            &self.dir_b,
            ports,
            &[self
                .child_bond
                .clone()
                .with_expected_genesis_hash(Some(self.child_genesis.to_hex()))],
            THIRD_VALIDATOR_PRIV_HEX,
            THIRD_VALIDATOR_PRIV_HEX,
        );
        conf.standalone = false;
        conf
    }
}

/// Delete a stopped node's deploy pool. The pool is node-local, not consensus state.
fn clear_deploy_pool(dir: &std::path::Path) {
    let pool = dir.join("deploypoolstorage");
    if pool.exists() {
        std::fs::remove_dir_all(&pool).expect("clear deploy pool");
    }
}

fn http(port: u16) -> String {
    format!("http://127.0.0.1:{port}")
}

fn private_key(hex: &str) -> PrivateKey {
    PrivateKey::new(base16::decode(hex).expect("private key hex"))
}

fn timestamp() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_millis() as i64
}

async fn shards(client: &reqwest::Client, base: &str) -> Value {
    client
        .get(format!("{base}/api/v1/shards"))
        .send()
        .await
        .expect("GET /api/v1/shards")
        .json()
        .await
        .expect("shards JSON")
}

/// The one row this node must report, with its own primary flag and genesis identity.
async fn assert_single_membership(
    client: &reqwest::Client,
    base: &str,
    expected: &str,
    genesis: ChainDomain,
) {
    let value = shards(client, base).await;
    assert_eq!(value["shardCount"], 1, "one membership: {value}");
    assert_eq!(value["primaryShard"], expected, "{value}");
    let rows = value["shards"].as_array().expect("shards array");
    assert_eq!(rows.len(), 1, "{value}");
    assert_eq!(rows[0]["shardId"], expected, "{value}");
    assert_eq!(rows[0]["primary"], true, "{value}");
    assert_eq!(
        rows[0]["genesisHash"].as_str(),
        Some(genesis.to_hex().as_str()),
        "{value}"
    );
}

fn certificate_anchor(certificate: &Value) -> i64 {
    certificate["checkpoint"]["anchorHeight"]
        .as_i64()
        .expect("certificate anchor height")
}

fn certificate_shard(certificate: &Value) -> &str {
    certificate["checkpoint"]["shardId"]
        .as_str()
        .expect("certificate shard id")
}

/// Build and start the two-node hand-off. The master is stopped after creating both genesis blocks;
/// its child lane is copied into B's data directory; A is then restarted `/root`-only.
async fn start_lifecycle_pair(prefix: &str) -> (TestNode, TestNode, LifecyclePair) {
    let dir_a = temp_dir(&format!("{prefix}-a"));
    let dir_b = temp_dir(&format!("{prefix}-b"));
    // The ceremony's listeners must not be reused by the restart: a just-closed protocol listener
    // can still hold its port (`Address already in use`), and the restart has its own config.
    let master_ports = free_ports(6);
    let ports = free_ports(12);
    let a_ports = ports[0..6].to_vec();
    let b_ports = ports[6..12].to_vec();

    let root_bond = ShardBond::new("root", "/", VALIDATOR_PRIV_HEX, 100, VALIDATOR_PRIV_HEX);
    // The ceremony key A is the sorted-first bond (#456); B holds 100 of the 101 child stake and
    // finalises alone once A's membership is retired. A's 1-stake child arm never proposes because
    // the ceremony master runs without autopropose.
    let child_bond = ShardBond::new(
        "child",
        ROOT,
        VALIDATOR_PRIV_HEX,
        1,
        THIRD_VALIDATOR_PRIV_HEX,
    )
    .with_extra_bond(THIRD_VALIDATOR_PRIV_HEX, 100);
    let root_bond_for_restart = root_bond.clone();
    let child_bond_for_restart = child_bond.clone();

    // **The ceremony.** A holds both memberships and creates both genesis blocks. The child's bond
    // is B's key; B need not be running because the ceremony signs the genesis with its own key.
    let mut master_conf = multi_shard_conf(
        &dir_a,
        &master_ports,
        &[root_bond.clone(), child_bond.clone()],
        VALIDATOR_PRIV_HEX,
        VALIDATOR_PRIV_HEX,
    );
    master_conf.standalone = true;
    // The ceremony creates both genesis blocks and nothing else: the child seed must stay
    // genesis-only so B's first boot is the `genesis_only` branch, and root is produced after A's
    // root-only restart.
    master_conf.autopropose = false;
    let master = start(&master_conf, master_ports[2], master_ports[0]).await;
    let client = reqwest::Client::new();
    let master_http = http(master_ports[0]);
    let root_genesis = wait_for_shard_genesis(&client, &master_http, ROOT, GENESIS_TIMEOUT).await;
    let child_genesis = {
        let deadline = tokio::time::Instant::now() + GENESIS_TIMEOUT;
        loop {
            if let Ok(response) = client
                .get(format!("{master_http}/api/v1/shards"))
                .send()
                .await
            {
                if let Ok(value) = response.json::<Value>().await {
                    if let Some(hex) = value["shards"]
                        .as_array()
                        .and_then(|rows| {
                            rows.iter()
                                .find(|row| row["shardId"].as_str() == Some(CHILD))
                        })
                        .and_then(|row| row.get("genesisHash"))
                        .and_then(|hash| hash.as_str())
                        .filter(|hex| !hex.is_empty())
                    {
                        break ChainDomain::from_hex(hex).expect("child genesis hex");
                    }
                }
            }
            if tokio::time::Instant::now() >= deadline {
                let value: Value = client
                    .get(format!("{master_http}/api/v1/shards"))
                    .send()
                    .await
                    .expect("shards")
                    .json()
                    .await
                    .expect("shards json");
                let interesting: Vec<String> = master
                    .log
                    .messages()
                    .into_iter()
                    .filter(|line| {
                        let line = line.to_ascii_lowercase();
                        line.contains("child")
                            || line.contains("genesis")
                            || line.contains("error")
                            || line.contains("refus")
                            || line.contains("shard")
                            || line.contains("launch")
                            || line.contains("setup")
                    })
                    .collect();
                panic!(
                    "/root/child never reported a genesis identity; shards={value}; log={interesting:?}"
                );
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    };
    // **The genesis hash is published before the block is inserted into the DAG** (`set_chain_domain`
    // precedes `insert_genesis`). Wait for each lane's height to report the stored genesis, or the
    // shutdown can interrupt the insert and leave an empty DAG behind.
    let _ = wait_for_shard_height(
        &client,
        &master_http,
        ROOT,
        1,
        GENESIS_TIMEOUT,
        Some(master.log.as_ref()),
    )
    .await;
    let _ = wait_for_shard_height(
        &client,
        &master_http,
        CHILD,
        1,
        GENESIS_TIMEOUT,
        Some(master.log.as_ref()),
    )
    .await;
    master.shutdown().await;

    // **Recover the child lane from a stopped store.** There is no live snapshot API; the master is
    // down. The retired directory stays on disk on A as well.
    assert!(
        dir_a.join("shard/root/child").is_dir(),
        "the ceremony wrote the child lane under its shard path"
    );
    seed_shard_store(&dir_a, &dir_b, CHILD);

    // **A retires the child membership.** Its root store and the orphaned child store remain.
    let conf_a = multi_shard_conf(
        &dir_a,
        &a_ports,
        &[root_bond],
        VALIDATOR_PRIV_HEX,
        VALIDATOR_PRIV_HEX,
    );
    // **B joins the child lane as its only member, from local state.** The genesis is pinned (D-1);
    // the seed is genesis-only, so `boot_outcome` accepts it as Genesis without a certificate. A
    // stored certificate is required on the *next* boot, which the assertions below wait for.
    let conf_b = {
        let mut conf = multi_shard_conf(
            &dir_b,
            &b_ports,
            &[child_bond.with_expected_genesis_hash(Some(child_genesis.to_hex()))],
            THIRD_VALIDATOR_PRIV_HEX,
            THIRD_VALIDATOR_PRIV_HEX,
        );
        conf.standalone = false;
        conf
    };

    let (a, b) = start_pair(
        (&conf_a, a_ports[2], a_ports[0]),
        (&conf_b, b_ports[2], b_ports[0]),
    )
    .await;
    // The HTTP listener answers before a shard's first status is populated; wait for the identities
    // the tests assert on rather than reading the starting placeholder.
    let _ = wait_for_shard_genesis(&client, &http(a_ports[0]), ROOT, GENESIS_TIMEOUT).await;
    let _ = wait_for_shard_genesis(&client, &http(b_ports[0]), CHILD, GENESIS_TIMEOUT).await;
    // A restart of a non-genesis DAG needs a **stored** certificate, not just the live statement
    // the route can serve. Wait for each lane to store one before any test shuts it down.
    wait_for_stored_checkpoint(&client, &http(a_ports[0]), CERTIFICATE_TIMEOUT).await;
    wait_for_stored_checkpoint(&client, &http(b_ports[0]), CERTIFICATE_TIMEOUT).await;

    (
        a,
        b,
        LifecyclePair {
            dir_a,
            dir_b,
            a_ports,
            b_ports,
            root_bond: root_bond_for_restart,
            child_bond: child_bond_for_restart,
            root_genesis,
            child_genesis,
        },
    )
}

/// **Isolation, membership, ingress and independent finality.**
#[test]
fn two_partitions_finalise_independently_with_disjoint_membership() {
    test_runtime().block_on(async {
        let (a, b, pair) = start_lifecycle_pair("a3-isolation").await;
        let client = reqwest::Client::new();
        let a_http = http(pair.a_ports[0]);
        let b_http = http(pair.b_ports[0]);

        // **Create/retire.** A is `/root`-only and B `/root/child`-only; their genesis identities
        // differ, and B restored the child identity the ceremony created.
        assert_single_membership(&client, &a_http, ROOT, pair.root_genesis).await;
        assert_single_membership(&client, &b_http, CHILD, pair.child_genesis).await;
        assert_ne!(
            pair.root_genesis.to_hex(),
            pair.child_genesis.to_hex(),
            "the two partitions must not share a genesis identity"
        );
        assert!(
            pair.dir_a.join("shard/root/child").is_dir(),
            "retiring the membership must retain the child store"
        );

        // **Independent finality.** Each lane reaches a non-genesis block and serves its own
        // certificate; the certificates name different shards and different post-states.
        let _ = wait_for_shard_height(
            &client,
            &a_http,
            ROOT,
            2,
            HEIGHT_TIMEOUT,
            Some(a.log.as_ref()),
        )
        .await;
        let _ = wait_for_shard_height(
            &client,
            &b_http,
            CHILD,
            2,
            HEIGHT_TIMEOUT,
            Some(b.log.as_ref()),
        )
        .await;
        let root_cert = wait_for_checkpoint_certificate(
            &client,
            &a_http,
            ROOT,
            CERTIFICATE_TIMEOUT,
            Some(a.log.as_ref()),
        )
        .await;
        let child_cert = wait_for_checkpoint_certificate(
            &client,
            &b_http,
            CHILD,
            CERTIFICATE_TIMEOUT,
            Some(b.log.as_ref()),
        )
        .await;
        assert_eq!(certificate_shard(&root_cert), ROOT);
        assert_eq!(certificate_shard(&child_cert), CHILD);
        assert!(certificate_anchor(&root_cert) >= 1);
        assert!(certificate_anchor(&child_cert) >= 1);
        assert_ne!(
            root_cert["checkpoint"]["anchorPostState"], child_cert["checkpoint"]["anchorPostState"],
            "each partition has its own finalized state"
        );

        // **Wrong-shard ingress.** A names no child member; B names no root member; neither names
        // `/root/other`. The refusal is the router's named one, not a timeout.
        let a_deploy =
            GrpcDeployService::connect("127.0.0.1", i32::from(pair.a_ports[4]), 16 << 20)
                .await
                .expect("A deploy service");
        let b_deploy =
            GrpcDeployService::connect("127.0.0.1", i32::from(pair.b_ports[4]), 16 << 20)
                .await
                .expect("B deploy service");
        let now = timestamp();
        let child_to_a = signed_invoke(
            "Nil",
            &private_key(VALIDATOR_PRIV_HEX),
            now,
            1_000_000,
            1,
            0,
            CHILD,
            DeployDomain::Chain(pair.child_genesis),
        )
        .expect("sign child deploy");
        let root_to_b = signed_invoke(
            "Nil",
            &private_key(THIRD_VALIDATOR_PRIV_HEX),
            now,
            1_000_000,
            1,
            0,
            ROOT,
            DeployDomain::Chain(pair.root_genesis),
        )
        .expect("sign root deploy");
        let unknown = signed_invoke(
            "Nil",
            &private_key(VALIDATOR_PRIV_HEX),
            now,
            1_000_000,
            1,
            0,
            "/root/other",
            DeployDomain::Chain(pair.root_genesis),
        )
        .expect("sign unknown-shard deploy");

        let a_child_refusal = a_deploy
            .deploy(&child_to_a)
            .await
            .expect_err("A must refuse a child-shard deploy");
        assert!(
            a_child_refusal.iter().any(|e| e.contains("not a member")),
            "the refusal names the membership: {a_child_refusal:?}"
        );
        let b_root_refusal = b_deploy
            .deploy(&root_to_b)
            .await
            .expect_err("B must refuse a root-shard deploy");
        assert!(
            b_root_refusal.iter().any(|e| e.contains("not a member")),
            "the refusal names the membership: {b_root_refusal:?}"
        );
        for (name, deploy) in [("A", &a_deploy), ("B", &b_deploy)] {
            let refusal = deploy
                .deploy(&unknown)
                .await
                .expect_err("a non-member shard is refused");
            assert!(
                refusal.iter().any(|e| e.contains("not a member")),
                "{name} names the membership: {refusal:?}"
            );
        }

        // Capture the heights the restarts must replay past before either node stops.
        let a_latest = common::shard_height(&client, &a_http, ROOT)
            .await
            .expect("A serves root before shutdown");
        let b_latest = common::shard_height(&client, &b_http, CHILD)
            .await
            .expect("B serves child before shutdown");

        // **Independence is the alone-restart below.** A live pair's autopropose cadence is not the
        // claim: a dummy deploy that is not valid yet can withhold a single block, which is a
        // liveness race in the proposer, not a shard-isolation fact. Each lane is stopped and then
        // restarted with the other lane absent.
        a.shutdown().await;
        b.shutdown().await;

        // **Clear the stopped nodes' deploy pools.** The pool is node-local, not consensus state.
        // A future-dated autopropose dummy that was pooled but not included can withhold the first
        // restarted block (`1 not valid yet`); that is a proposer liveness residual, not a shard
        // fact, and emptying the pool isolates the replay assertion from it.
        clear_deploy_pool(&pair.dir_a);
        clear_deploy_pool(&pair.dir_b);

        // Fresh ports: a just-closed listener may still hold its port.
        let alone_ports = free_ports(12);

        // **B alone.** The child lane restarts from its own store and continues without A.
        let b_ports = &alone_ports[0..6];
        let b_conf = pair.child_only_conf(b_ports);
        let b = start(&b_conf, b_ports[2], b_ports[0]).await;
        let b_http_alone = http(b_ports[0]);
        let _ = wait_for_shard_genesis(&client, &b_http_alone, CHILD, GENESIS_TIMEOUT).await;
        assert_single_membership(&client, &b_http_alone, CHILD, pair.child_genesis).await;
        let b_restarted = wait_for_shard_height(
            &client,
            &b_http_alone,
            CHILD,
            b_latest + 1,
            HEIGHT_TIMEOUT,
            Some(b.log.as_ref()),
        )
        .await;
        assert!(b_restarted > b_latest);
        b.shutdown().await;

        // **A alone.** The root lane restarts from its own store and continues without B.
        let a_ports = &alone_ports[6..12];
        let a_conf = pair.root_only_conf(a_ports);
        let a = start(&a_conf, a_ports[2], a_ports[0]).await;
        let a_http_alone = http(a_ports[0]);
        let _ = wait_for_shard_genesis(&client, &a_http_alone, ROOT, GENESIS_TIMEOUT).await;
        assert_single_membership(&client, &a_http_alone, ROOT, pair.root_genesis).await;
        let a_restarted = wait_for_shard_height(
            &client,
            &a_http_alone,
            ROOT,
            a_latest + 1,
            HEIGHT_TIMEOUT,
            Some(a.log.as_ref()),
        )
        .await;
        assert!(a_restarted > a_latest);
        a.shutdown().await;

        let _ = std::fs::remove_dir_all(&pair.dir_a);
        let _ = std::fs::remove_dir_all(&pair.dir_b);
    });
}
