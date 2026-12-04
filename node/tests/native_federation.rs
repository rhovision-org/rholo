//! Bidirectional native capability calls between two disposable Rholo networks (#686).

mod common;

use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rchain_casper::protocol::client::{DeployService, GrpcDeployService};
use rchain_casper::shard_invoke::{
    await_reply, invoke_term, reply_channel, signed_invoke, Arg, ShardOutcome,
};
use rchain_crypto::private_key::PrivateKey;
use rchain_crypto::signatures::{secp256k1::Secp256k1, signatures_alg::SignaturesAlg};
use rchain_models::ast::Par;
use rchain_models::casper::protocol::casper_message::{ChainDomain, DeployDomain};
use rchain_models::casper::protocol::deploy_service::{BlockInfo, DataAtNameQuery};
use rchain_models::rholang::RhoType::{RhoDeployerId, RhoString, RhoTupleN, RhoUri};
use rchain_node::configuration::model::NodeConf;
use rchain_rholang::util::rev_address::RevAddress;
use rchain_shared::base16;
use serde_json::Value;

use common::{
    free_ports, standalone_conf, start_pair, temp_dir, test_runtime, wait_for_http,
    SECOND_VALIDATOR_PRIV_HEX, VALIDATOR_PRIV_HEX,
};

const SHARD: &str = "/root";
const POLL: Duration = Duration::from_millis(200);
const TIMEOUT: Duration = Duration::from_secs(60);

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

    let validator = base16::decode(&common::validator_pubkey_hex(validator_hex)).unwrap();
    let validator = RevAddress::from_deployer_id(&validator).expect("validator address");
    std::fs::write(
        dir.join("wallets.txt"),
        format!(
            "{},1000000000000\n{},1000000000000\n",
            validator.to_base58(),
            participant.to_base58()
        ),
    )
    .expect("fund disposable validator and participant");
    conf
}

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

async fn wait_for_genesis(deploy: &GrpcDeployService, base: &str) -> ChainDomain {
    let deadline = tokio::time::Instant::now() + TIMEOUT;
    loop {
        match deploy.chain_domain(SHARD).await {
            Ok(domain) => return domain,
            Err(error) => assert!(
                tokio::time::Instant::now() < deadline,
                "the node at {base} never advertised its genesis: {error:?}"
            ),
        }
        tokio::time::sleep(POLL).await;
    }
}

/// The genesis block, once the node has stored it.
///
/// The HTTP server answers `/version` before genesis is committed, and the chain domain is known at
/// launch (before the block is readable), so neither proves the block is in the DAG. Poll the height
/// read the assertions below are about, the way `api_surface`'s own `wait_for_genesis` does.
async fn wait_for_genesis_block(http: &reqwest::Client, base: &str) -> Value {
    let deadline = tokio::time::Instant::now() + TIMEOUT;
    loop {
        if let Ok(response) = http.get(format!("{base}/api/blocks/0/0")).send().await {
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

async fn submit_and_receive(
    http: &reqwest::Client,
    base: &str,
    deploy: &GrpcDeployService,
    domain: ChainDomain,
    signer: &PrivateKey,
    term: &str,
) -> (Vec<u8>, Par) {
    let height = get_json(http, &format!("{base}/api/v1/status")).await["latestBlockNumber"]
        .as_i64()
        .expect("target height for deploy anchor");
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    let signed = signed_invoke(
        term,
        signer,
        timestamp,
        1_000_000,
        1,
        height,
        SHARD,
        DeployDomain::Chain(domain),
    )
    .expect("sign native deploy for the receiving genesis");
    deploy
        .deploy(&signed)
        .await
        .expect("native deploy admission");
    match await_reply(deploy, &signed.sig, POLL, TIMEOUT).await {
        ShardOutcome::Value(reply) => (signed.sig, reply),
        ShardOutcome::Error(error) => panic!("native reply at {base}: {error}"),
    }
}

async fn wait_for_settlement(client: &reqwest::Client, base: &str, id: &str) -> String {
    let url = format!("{base}/api/v1/deploy-settlement/{id}");
    let deadline = tokio::time::Instant::now() + TIMEOUT;
    loop {
        let settlement = get_json(client, &url).await;
        assert_ne!(settlement["execution"], "failed", "{settlement}");
        if settlement["stage"] == "finalizedSuccess" {
            assert_eq!(settlement["deployId"], id);
            assert_eq!(settlement["settlementConfirmed"], true);
            return settlement["blockHash"]
                .as_str()
                .expect("settled inclusion block hash")
                .to_string();
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "deploy {id} did not settle on {base}: {settlement}"
        );
        tokio::time::sleep(POLL).await;
    }
}

struct Network<'a> {
    base: &'a str,
    api: &'a GrpcDeployService,
    domain: ChainDomain,
}

async fn invoke_and_verify(
    http: &reqwest::Client,
    source: &Network<'_>,
    target: &Network<'_>,
    installer: &PrivateKey,
    signer: &PrivateKey,
    participant: &str,
    source_id: &str,
) -> String {
    let (install_id, uri) = submit_and_receive(
        http,
        target.base,
        target.api,
        target.domain,
        installer,
        INSTALL,
    )
    .await;
    wait_for_settlement(http, target.base, &base16::encode(&install_id)).await;
    let uri = RhoUri::unapply(&uri).expect("target fixture registry URI");
    let source_reference = RhoString::apply(source_id.to_string());
    let term = invoke_term(uri, "attest", &[Arg::Value(source_reference.clone())])
        .expect("build native capability invocation");
    let (id, reply) =
        submit_and_receive(http, target.base, target.api, target.domain, signer, &term).await;
    let expected = RhoTupleN::apply(vec![
        RhoString::apply("federation-receipt".to_string()),
        source_reference,
    ]);
    assert_eq!(reply, expected);

    let deploy_id = base16::encode(&id);
    let hash = wait_for_settlement(http, target.base, &deploy_id).await;
    let base = target.base;
    let block: BlockInfo =
        serde_json::from_value(get_json(http, &format!("{base}/api/block/{hash}")).await)
            .expect("target settled block");
    assert_eq!(block.block_info.block_hash, hash);
    let included = block
        .deploys
        .iter()
        .find(|deploy| deploy.sig == deploy_id)
        .expect("included deploy");
    assert_eq!(included.deployer, participant);
    assert!(!included.errored);

    let query = DataAtNameQuery {
        depth: i32::MAX,
        name: reply_channel(&id),
    };
    let replies = target
        .api
        .listen_for_data_at_name(&query)
        .await
        .expect("target reply data");
    assert!(
        replies.iter().any(|entry| {
            entry.block.block_hash == hash && entry.post_block_data.contains(&expected)
        }),
        "the receipt must be in the settled inclusion block"
    );
    let source_replies = source
        .api
        .listen_for_data_at_name(&query)
        .await
        .expect("source reply query");
    assert!(source_replies
        .iter()
        .all(|entry| entry.post_block_data.is_empty()));
    println!(
        "source_genesis={} source_deploy={source_id} target_genesis={} \
         participant={participant} target_deploy={deploy_id} target_block={hash} \
         target_height={} finalized_success=true",
        source.domain.to_hex(),
        target.domain.to_hex(),
        block.block_info.block_number,
    );
    deploy_id
}

#[test]
fn participant_invokes_native_capabilities_in_both_directions() {
    test_runtime().block_on(async {
        let source_dir = temp_dir("federation-source");
        let target_dir = temp_dir("federation-target");
        let ports = free_ports(12);
        let (source_ports, target_ports) = ports.split_at(6);
        let (signer, pubkey) = Secp256k1.new_key_pair();
        let wallet = RevAddress::from_public_key(&pubkey).expect("participant address");
        let source_conf = isolated_network(
            &source_dir,
            source_ports,
            "federation-source",
            VALIDATOR_PRIV_HEX,
            &wallet,
        );
        let target_conf = isolated_network(
            &target_dir,
            target_ports,
            "federation-target",
            SECOND_VALIDATOR_PRIV_HEX,
            &wallet,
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
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap();
        let source_api = GrpcDeployService::connect("127.0.0.1", source_ports[4].into(), 16 << 20)
            .await
            .expect("source deploy service");
        let target_api = GrpcDeployService::connect("127.0.0.1", target_ports[4].into(), 16 << 20)
            .await
            .expect("target deploy service");
        let source_domain = wait_for_genesis(&source_api, &source_base).await;
        let target_domain = wait_for_genesis(&target_api, &target_base).await;
        assert_ne!(source_domain, target_domain);
        let source_status = get_json(&http, &format!("{source_base}/api/v1/status")).await;
        let target_status = get_json(&http, &format!("{target_base}/api/v1/status")).await;
        assert_eq!(source_status["networkId"], "federation-source");
        assert_eq!(target_status["networkId"], "federation-target");
        let source_genesis = wait_for_genesis_block(&http, &source_base).await;
        let target_genesis = wait_for_genesis_block(&http, &target_base).await;
        assert_eq!(source_genesis["blockHash"], source_domain.to_hex());
        assert_eq!(target_genesis["blockHash"], target_domain.to_hex());
        assert_ne!(source_genesis["bonds"], target_genesis["bonds"]);

        let (source_id, identity) = submit_and_receive(
            &http,
            &source_base,
            &source_api,
            source_domain,
            &signer,
            SOURCE_IDENTITY,
        )
        .await;
        assert_eq!(RhoDeployerId::unapply(&identity), Some(pubkey.bytes()));
        let source_id = base16::encode(&source_id);
        let source_block = wait_for_settlement(&http, &source_base, &source_id).await;

        let a = Network {
            base: &source_base,
            api: &source_api,
            domain: source_domain,
        };
        let b = Network {
            base: &target_base,
            api: &target_api,
            domain: target_domain,
        };
        let participant = base16::encode(pubkey.bytes());
        let install_b = PrivateKey::new(base16::decode(SECOND_VALIDATOR_PRIV_HEX).unwrap());
        println!("origin_identity_deploy={source_id} origin_identity_block={source_block}");
        let forward =
            invoke_and_verify(&http, &a, &b, &install_b, &signer, &participant, &source_id).await;
        let install_a = PrivateKey::new(base16::decode(VALIDATOR_PRIV_HEX).unwrap());
        let reverse =
            invoke_and_verify(&http, &b, &a, &install_a, &signer, &participant, &forward).await;
        assert_ne!(forward, reverse);

        let ordinary_query = DataAtNameQuery {
            depth: i32::MAX,
            name: RhoString::apply("ordinary-name".to_string()),
        };
        assert!(target_api
            .listen_for_data_at_name(&ordinary_query)
            .await
            .is_err());

        source.shutdown().await;
        target.shutdown().await;
        std::fs::remove_dir_all(&source_dir).expect("remove source test data");
        std::fs::remove_dir_all(&target_dir).expect("remove target test data");
    });
}
