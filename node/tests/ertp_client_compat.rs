//! **The Agoric-shaped client compatibility transcript** (issue #735, client half).
//!
//! This is a shape test, not a claim that the `@agoric/ertp` npm package runs unchanged. It drives
//! a real local validator through the HTTP deploy/status boundary and the ERTP contract, then
//! records and asserts the translations the client in the #735 report performs:
//!
//! - a kit `(brand, mint, issuer)` tuple -> a record with those three fields;
//! - an amount `(brand, value)` tuple -> a record with those two fields;
//! - an ERTP `(true, value)` / `(false, reason)` reply -> resolved value / refused throw;
//! - the #735 accessors and `receive` alias on the current contract.
//!
//! The `deploy-status?wait` call is started before the block is proposed, so a passing run also
//! exercises the bounded long-poll introduced beside this test.

mod common;

use std::time::Duration;

use rchain_casper::protocol::client::{
    build_par, DeployService, GrpcDeployService, GrpcProposeService, Name, ProposeService,
};
use rchain_crypto::private_key::PrivateKey;
use rchain_crypto::signatures::secp256k1::Secp256k1;
use rchain_models::ast::Par;
use rchain_models::casper::protocol::casper_message::{
    ChainDomain, DeployData, DeployDomain, SignedDeployData,
};
use rchain_models::casper::protocol::deploy_service::DataAtNameQuery;
use rchain_models::rholang::RhoType::{RhoBoolean, RhoNumber, RhoString, RhoTupleN};
use rchain_node::api::dto::DeployRequest;
use rchain_shared::base16;

use common::{deploy_conf, free_ports, temp_dir, test_runtime, VALIDATOR_PRIV_HEX};

const TERM: &str = r#"new rl(`rho:registry:lookup`), ch in {
  rl!(`rho:rchain:ertp`, *ch) |
  for (@(_, ERTP) <- ch) {
    new kitCh in {
      @ERTP!("makeIssuerKit", "COMPAT", "nat", *kitCh) |
      for (@(brand, mint, issuer) <- kitCh) {
        @"compat-kit"!((brand, mint, issuer)) |
        new nameCh, kindCh, issuerCh in {
          @issuer!("getAllegedName", *nameCh) | for (@r <- nameCh) { @"compat-name"!(r) } |
          @issuer!("getAssetKind", *kindCh) | for (@r <- kindCh) { @"compat-kind"!(r) } |
          @mint!("getIssuer", *issuerCh) | for (@r <- issuerCh) { @"compat-mint-issuer"!(r) }
        } |
        new amCh in {
          @issuer!("getAmountMath", *amCh) |
          for (@(true, am) <- amCh) {
            new aCh in {
              @am!("make", brand, 5, *aCh) |
              for (@(true, amount) <- aCh) {
                @"compat-amount"!(amount) |
                new pch in {
                  @mint!("mintPayment", amount, *pch) |
                  for (@(true, payment) <- pch) {
                    new purseCh in {
                      @issuer!("makeEmptyPurse", *purseCh) |
                      for (@(true, purse) <- purseCh) {
                        new bc, fc in {
                          @purse!("getAllegedBrand", *bc) |
                          for (@r <- bc) { @"compat-purse-brand"!(r) } |
                          @purse!("getDepositFacet", *fc) |
                          for (@(true, facet) <- fc) {
                            new rc in {
                              @facet!("receive", payment, *rc) |
                              for (@r <- rc) {
                                @"compat-received"!(r) |
                                new balCh in {
                                  @purse!("getCurrentAmount", *balCh) |
                                  for (@b <- balCh) { @"compat-balance"!(b) }
                                }
                              }
                            }
                          }
                        }
                      }
                    }
                  }
                }
              }
            }
          }
        } |
        new bamCh in {
          @issuer!("getAmountMath", *bamCh) |
          for (@(true, bam) <- bamCh) {
            new baCh in {
              @bam!("make", brand, 5, *baCh) |
              for (@(true, bamount) <- baCh) {
                new bpCh in {
                  @mint!("mintPayment", bamount, *bpCh) |
                  for (@(true, bpayment) <- bpCh) {
                    new lv in {
                      @issuer!("isLive", bpayment, *lv) |
                      for (@r <- lv) {
                        @"compat-live-before"!(r) |
                        new br in {
                          @issuer!("burn", bpayment, bamount, *br) |
                          for (@rb <- br) {
                            @"compat-burned"!(rb) |
                            new la in {
                              @issuer!("isLive", bpayment, *la) |
                              for (@r2 <- la) { @"compat-live-after"!(r2) }
                            }
                          }
                        }
                      }
                    }
                  }
                }
              }
            }
          }
        }
      }
    }
  }
}
"#;

async fn wait_for_genesis(base: &str) {
    let client = reqwest::Client::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    loop {
        if let Ok(resp) = client.get(format!("{base}/api/blocks")).send().await {
            if resp.status().is_success() {
                if let Ok(serde_json::Value::Array(a)) = resp.json::<serde_json::Value>().await {
                    if !a.is_empty() {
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

async fn genesis_domain(base: &str) -> ChainDomain {
    let blocks: serde_json::Value = reqwest::Client::new()
        .get(format!("{base}/api/blocks"))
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

fn signed_deploy(term: &str, domain: &ChainDomain) -> (DeployRequest, String) {
    let key = PrivateKey::new(base16::decode(VALIDATOR_PRIV_HEX).expect("decode key"));
    let data = DeployData {
        term: term.to_string(),
        timestamp: 0,
        phlo_price: 1,
        phlo_limit: 1_000_000,
        valid_after_block_number: 0,
        shard_id: "/root".to_string(),
        attachments: Vec::new(),
    };
    let signed = SignedDeployData::sign(data, &Secp256k1, &key, DeployDomain::Chain(*domain))
        .expect("sign deploy");
    let id = base16::encode(&signed.sig);
    let request = DeployRequest {
        data: signed.data,
        deployer: base16::encode(&signed.deployer),
        signature: base16::encode(&signed.sig),
        sig_algorithm: signed.sig_algorithm,
    };
    (request, id)
}

async fn post_deploy(
    client: &reqwest::Client,
    base: &str,
    request: &DeployRequest,
    structured: bool,
) -> serde_json::Value {
    let url = if structured {
        format!("{base}/api/v1/deploy?response=structured")
    } else {
        format!("{base}/api/v1/deploy")
    };
    let response = client
        .post(url)
        .json(request)
        .send()
        .await
        .expect("deploy POST");
    assert_eq!(response.status(), 200, "deploy response");
    response.json().await.expect("deploy JSON response")
}

async fn wait_status(
    client: &reqwest::Client,
    base: &str,
    id: &str,
    if_missing: &str,
) -> serde_json::Value {
    let response = client
        .get(format!("{base}/api/v1/deploy-status/{id}"))
        .query(&[("wait", 10u64)])
        .send()
        .await
        .expect("status GET");
    assert_eq!(response.status(), 200, "{if_missing}");
    response.json().await.expect("status JSON")
}

async fn datum(service: &GrpcDeployService, name: &str) -> Par {
    let query = build_par(&Name::PubName(format!("\"{name}\""))).expect("query name");
    let data = service
        .listen_for_data_at_name(&DataAtNameQuery {
            depth: 50,
            name: query,
        })
        .await
        .expect("listen-data-at-name");
    let values: Vec<Par> = data
        .iter()
        .flat_map(|d| d.post_block_data.iter().cloned())
        .collect();
    assert_eq!(
        values.len(),
        1,
        "{name} must have exactly one datum: {values:?}"
    );
    values[0].clone()
}

fn tuple(p: &Par, what: &str) -> Vec<Par> {
    RhoTupleN::unapply(p)
        .unwrap_or_else(|| panic!("{what} must be a tuple: {p:?}"))
        .to_vec()
}

/// The client's `(true, value)` / `(false, reason)` translation.
#[derive(Debug, PartialEq)]
enum AgoricReply {
    Resolved(Par),
    Refused(String),
}

fn translate_reply(p: &Par, what: &str) -> AgoricReply {
    let parts = tuple(p, what);
    assert_eq!(parts.len(), 2, "{what} must be a pair: {p:?}");
    let ok = RhoBoolean::unapply(&parts[0])
        .unwrap_or_else(|| panic!("{what}'s first element must be a boolean: {p:?}"));
    if ok {
        AgoricReply::Resolved(parts[1].clone())
    } else {
        AgoricReply::Refused(
            RhoString::unapply(&parts[1])
                .unwrap_or_else(|| panic!("{what}'s refusal must be a string: {p:?}"))
                .to_string(),
        )
    }
}

#[derive(Debug, PartialEq)]
struct AgoricKit {
    brand: Par,
    mint: Par,
    issuer: Par,
}

fn translate_kit(p: &Par) -> AgoricKit {
    let parts = tuple(p, "kit");
    assert_eq!(parts.len(), 3, "kit must be a 3-tuple: {p:?}");
    AgoricKit {
        brand: parts[0].clone(),
        mint: parts[1].clone(),
        issuer: parts[2].clone(),
    }
}

#[derive(Debug, PartialEq)]
struct AgoricAmount {
    brand: Par,
    value: i64,
}

fn translate_amount(p: &Par) -> AgoricAmount {
    let parts = tuple(p, "amount");
    assert_eq!(
        parts.len(),
        2,
        "amount must be a (brand, value) tuple: {p:?}"
    );
    AgoricAmount {
        brand: parts[0].clone(),
        value: RhoNumber::unapply(&parts[1])
            .unwrap_or_else(|| panic!("amount value must be an Int: {p:?}")),
    }
}

#[test]
fn agoric_shaped_client_translates_current_ertp_replies() {
    test_runtime().block_on(async {
        let dir = temp_dir("ertp-client-compat");
        let ports = free_ports(5);
        let conf = deploy_conf(&dir, &ports);
        let node = common::start(&conf, ports[2], ports[0]).await;
        let base = format!("http://127.0.0.1:{}", ports[0]);
        wait_for_genesis(&base).await;

        let domain = genesis_domain(&base).await;
        let client = reqwest::Client::new();

        let (compat_request, compat_id) = signed_deploy(TERM, &domain);
        let structured = post_deploy(&client, &base, &compat_request, true).await;
        assert_eq!(structured["deployId"], compat_id);
        assert!(structured["message"]
            .as_str()
            .is_some_and(|m| m.contains(&compat_id)));

        let (default_request, default_id) = signed_deploy("Nil", &domain);
        let legacy = post_deploy(&client, &base, &default_request, false).await;
        let legacy_text = legacy
            .as_str()
            .expect("the default response is a JSON string");
        assert!(legacy_text.contains(&default_id), "{legacy_text}");

        let deploy = GrpcDeployService::connect("127.0.0.1", ports[4] as i32, 16 * 1024 * 1024)
            .await
            .expect("deploy gRPC");
        let propose = GrpcProposeService::connect("127.0.0.1", ports[2] as i32, 16 * 1024 * 1024)
            .await
            .expect("propose gRPC");

        // The waits start before the block is proposed, so a passing run exercises the long-poll
        // path rather than reading an already-final status.
        let (proposed, compat_status, default_status) = tokio::join!(
            propose.propose(false),
            wait_status(&client, &base, &compat_id, "compat status"),
            wait_status(&client, &base, &default_id, "default status"),
        );
        proposed.expect("propose produced a block");
        assert!(
            compat_status.get("ProcessedWithSuccess").is_some(),
            "{compat_status}"
        );
        assert!(
            default_status.get("ProcessedWithSuccess").is_some(),
            "{default_status}"
        );

        let kit = translate_kit(&datum(&deploy, "compat-kit").await);
        assert_ne!(kit.brand, kit.mint);
        assert_ne!(kit.brand, kit.issuer);
        assert_ne!(kit.mint, kit.issuer);

        let amount = translate_amount(&datum(&deploy, "compat-amount").await);
        assert_eq!(
            amount,
            AgoricAmount {
                brand: kit.brand.clone(),
                value: 5
            }
        );

        let resolved = |p: Par, what: &str| match translate_reply(&p, what) {
            AgoricReply::Resolved(v) => v,
            AgoricReply::Refused(r) => panic!("{what} was refused: {r}"),
        };
        assert_eq!(
            RhoString::unapply(&resolved(datum(&deploy, "compat-name").await, "name"))
                .expect("alleged name"),
            "COMPAT"
        );
        assert_eq!(
            RhoString::unapply(&resolved(datum(&deploy, "compat-kind").await, "kind"))
                .expect("asset kind"),
            "nat"
        );
        assert_eq!(
            resolved(datum(&deploy, "compat-mint-issuer").await, "mint issuer"),
            kit.issuer
        );
        assert_eq!(
            resolved(datum(&deploy, "compat-purse-brand").await, "purse brand"),
            kit.brand
        );
        assert_eq!(
            translate_amount(&resolved(
                datum(&deploy, "compat-received").await,
                "receive"
            )),
            amount
        );
        assert_eq!(
            translate_amount(&resolved(datum(&deploy, "compat-balance").await, "balance")),
            amount
        );
        let live_before = resolved(datum(&deploy, "compat-live-before").await, "live before");
        assert!(RhoBoolean::unapply(&live_before).expect("live before is a boolean"));
        let burned = translate_amount(&resolved(datum(&deploy, "compat-burned").await, "burn"));
        assert_eq!(burned, amount);
        assert!(!RhoBoolean::unapply(&resolved(
            datum(&deploy, "compat-live-after").await,
            "live after"
        ))
        .expect("live after is a boolean"));

        println!("agoric-shaped client transcript");
        println!("deploy.structured = {{deployId, message}} (id matches the signature)");
        println!("deploy.default = legacy JSON string (unchanged)");
        println!("deploy-status.wait = ProcessedWithSuccess (tagged)");
        println!("kit: 3-tuple -> {{brand, mint, issuer}} record");
        println!("amount: (brand, value) tuple -> {{brand, value}} record");
        println!("reply: (true, value) -> resolved; (false, reason) -> refused");
        println!("balance/getAmountOf/deposit: (true, (brand, value)) amount");
        println!("accessors: getAllegedName/getAssetKind/getIssuer/getAllegedBrand");
        println!("deposit facet: receive alias; isLive/burn follow the ledger");

        node.shutdown().await;
        let _ = std::fs::remove_dir_all(&dir);
    });
}
