//! Node-level ERTP integration: a real standalone validator boots the blessed genesis, a deploy
//! reaches `rho:rchain:ertp`, mints a payment, splits it, deposits one child and reports the
//! observed balance through the ordinary block-production path.

mod common;

use std::time::Duration;

use rchain_casper::protocol::client::{
    build_par, DeployRuntime, DeployService, GrpcDeployService, GrpcProposeService, Name,
    ProposeService,
};
use rchain_crypto::private_key::PrivateKey;
use rchain_models::casper::protocol::deploy_service::{BlocksQuery, DataAtNameQuery};
use rchain_shared::base16;

use common::{deploy_conf, free_ports, temp_dir, test_runtime, VALIDATOR_PRIV_HEX};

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

#[test]
fn a_node_deploy_mints_splits_and_deposits_through_ertp() {
    test_runtime().block_on(async {
        let dir = temp_dir("ertp-node-e2e");
        let ports = free_ports(5);
        let conf = deploy_conf(&dir, &ports);
        let node = common::start(&conf, ports[2] as u16, ports[0] as u16).await;
        let base = format!("http://127.0.0.1:{}", ports[0]);
        wait_for_genesis(&base).await;

        let rho = dir.join("ertp-e2e.rho");
        std::fs::write(
            &rho,
            r#"new rl(`rho:registry:lookup`), ch in {
  rl!(`rho:rchain:ertp`, *ch) |
  for (@(_, ERTP) <- ch) {
    new kitCh in {
      @ERTP!("makeIssuerKit", "E2E", "nat", *kitCh) |
      for (@(brand, mint, issuer) <- kitCh) {
        new amCh in {
          @issuer!("getAmountMath", *amCh) |
          for (@(true, am) <- amCh) {
            new aCh in {
              @am!("make", brand, 5, *aCh) |
              for (@(true, amount) <- aCh) {
                new mp in {
                  @mint!("mintPayment", amount, *mp) |
                  for (@(true, payment) <- mp) {
                    new sch in {
                      @payment!("split", (brand, 2), (brand, 3), *sch) |
                      for (@sr <- sch) {
                        match sr {
                          (true, (p1, _p2)) => {
                            new pc in {
                              @issuer!("makeEmptyPurse", *pc) |
                              for (@(true, purse) <- pc) {
                                new d in {
                                  @purse!("deposit", p1, *d) |
                                  for (@_ <- d) {
                                    new bc in {
                                      @purse!("getCurrentAmount", *bc) |
                                      for (@bal <- bc) {
                                        match bal {
                                          (true, (b, 2)) => {
                                            if (b == brand) { @"ertp-e2e"!("ok") }
                                            else { @"ertp-e2e"!("bad") }
                                          }
                                          _ => { @"ertp-e2e"!("bad") }
                                        }
                                      }
                                    }
                                  }
                                }
                              }
                            }
                          }
                          _ => { @"ertp-e2e"!("bad") }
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
"#,
        )
        .expect("write ERTP deploy");

        let deploy = GrpcDeployService::connect("127.0.0.1", ports[4] as i32, 16 * 1024 * 1024)
            .await
            .expect("deploy gRPC");
        DeployRuntime::deploy_file_program(
            &deploy,
            1_000_000,
            1,
            -1,
            &PrivateKey::new(base16::decode(VALIDATOR_PRIV_HEX).expect("decode key")),
            rho.to_str().expect("rho path"),
            "/root",
            None,
        )
        .await
        .expect("deploy accepted");

        let propose = GrpcProposeService::connect("127.0.0.1", ports[2] as i32, 16 * 1024 * 1024)
            .await
            .expect("propose gRPC");
        propose
            .propose(false)
            .await
            .expect("propose produced a block");

        let blocks = deploy
            .get_blocks(&BlocksQuery { depth: 5 })
            .await
            .expect("blocks");
        assert!(blocks.contains("block 1"), "block 1 missing:\n{blocks}");

        let query_par = build_par(&Name::PubName("\"ertp-e2e\"".to_string())).expect("query name");
        let data = deploy
            .listen_for_data_at_name(&DataAtNameQuery {
                depth: 50,
                name: query_par,
            })
            .await
            .expect("listen-data-at-name");
        let ok = build_par(&Name::PubName("\"ok\"".to_string())).expect("ok datum");
        assert!(
            data.iter().any(|d| d.post_block_data.contains(&ok)),
            "expected `\"ok\"` at `\"ertp-e2e\"`, got: {data:?}"
        );

        node.shutdown().await;
        let _ = std::fs::remove_dir_all(&dir);
    });
}
