//! **The `rnode channel` end-to-end witness** (issue #711, parent #688).
//!
//! One standalone node, one real `rnode` subprocess per command. The CLI installs the reference
//! gate, sends, peeks, receives, reads the effect's receipt in a **fresh process**, then grants and
//! revokes. The CLI is stateless: the only resume handle is the operation ID it prints.

mod common;

use std::path::Path;
use std::process::Command;
use std::time::Duration;

use rchain_casper::protocol::client::{DeployService, GrpcDeployService};
use rchain_shared::base16;

use common::{
    deploy_conf, free_ports, start, temp_dir, test_runtime, wait_for_http, wait_for_settlement,
};

fn rnode() -> &'static str {
    env!("CARGO_BIN_EXE_rnode")
}

fn run_cli(args: &[&str]) -> String {
    let output = Command::new(rnode())
        .args(args)
        .output()
        .unwrap_or_else(|e| panic!("run rnode {args:?}: {e}"));
    assert!(
        output.status.success(),
        "rnode {args:?} failed with {}\nstdout:\n{}\nstderr:\n{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).to_string()
}

fn field(stdout: &str, name: &str) -> String {
    let prefix = format!("{name}=");
    stdout
        .lines()
        .find_map(|line| line.strip_prefix(&prefix))
        .unwrap_or_else(|| panic!("no {name}= in:\n{stdout}"))
        .to_string()
}

fn write_key(path: &Path, private_hex: &str) {
    std::fs::write(path, private_hex).expect("write the validator key");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
            .expect("a private key is owner-only");
    }
}

/// Wait until the node has committed its genesis; the HTTP and gRPC listeners answer before
/// `chain_domain` does, and the CLI refuses to sign without a genesis identity.
async fn wait_for_genesis(port: u16) {
    let service = GrpcDeployService::connect("127.0.0.1", port.into(), 16 << 20)
        .await
        .expect("connect the target deploy service");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        match service.chain_domain("/root").await {
            Ok(_) => return,
            Err(error) => assert!(
                tokio::time::Instant::now() < deadline,
                "the node never fixed its genesis identity: {error:?}"
            ),
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

/// Wait until the external gRPC surface answers a cheap CLI command.
fn wait_for_deploy_service(host: &str, port: &str) {
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    loop {
        let output = Command::new(rnode())
            .args(["-h", host, "-p", port, "status"])
            .output()
            .expect("run rnode status");
        if output.status.success() {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the deploy service did not answer: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        std::thread::sleep(Duration::from_millis(200));
    }
}

#[test]
fn the_channel_cli_drives_the_reference_gate_end_to_end() {
    test_runtime().block_on(async {
        let dir = temp_dir("channel-cli");
        let ports = free_ports(5);
        let mut conf = deploy_conf(&dir, &ports);
        conf.autopropose = true;
        conf.propose_on_deploy = true;
        let mut node = start(&conf, ports[2], ports[0]).await;
        let base = format!("http://127.0.0.1:{}", node.http_port);
        wait_for_http(&mut node, &base).await;

        let grpc = ports[4].to_string();
        wait_for_genesis(ports[4]).await;
        wait_for_deploy_service("127.0.0.1", &grpc);

        let key_path = dir.join("validator.hex");
        write_key(&key_path, common::VALIDATOR_PRIV_HEX);
        let key = key_path.to_str().expect("a UTF-8 path");
        let endpoint = format!("http://127.0.0.1:{grpc}");
        let package_path = dir.join("owner-package.json");
        let package = package_path.to_str().expect("a UTF-8 path");

        let installed = run_cli(&[
            "-h",
            "127.0.0.1",
            "-p",
            &grpc,
            "channel",
            "install",
            "--shard-id",
            "/root",
            "--endpoint",
            &endpoint,
            "--package-out",
            package,
            "--private-key-path",
            key,
            "--phlo-limit",
            "5000000",
        ]);
        let install_deploy = field(&installed, "deploy_id");
        let uri = field(&installed, "uri");
        let owner_pk = field(&installed, "owner_pk");
        let genesis = field(&installed, "genesis_hash");
        assert!(uri.starts_with("rho:id:"), "{uri}");
        wait_for_settlement(
            &reqwest::Client::new(),
            &base,
            &base16::decode(&install_deploy).expect("base16 deploy id"),
        )
        .await;

        let send = run_cli(&[
            "-h",
            "127.0.0.1",
            "-p",
            &grpc,
            "channel",
            "send",
            "--package",
            package,
            "--sequence",
            "1",
            "--payload",
            "\"hello\"",
            "--private-key-path",
            key,
        ]);
        let operation_id = field(&send, "operation_id");
        assert_eq!(field(&send, "reply"), "\"sent\"");

        let peek = run_cli(&[
            "-h",
            "127.0.0.1",
            "-p",
            &grpc,
            "channel",
            "peek",
            "--package",
            package,
            "--sequence",
            "2",
            "--private-key-path",
            key,
        ]);
        assert_eq!(field(&peek, "reply"), "\"hello\"");

        let receive = run_cli(&[
            "-h",
            "127.0.0.1",
            "-p",
            &grpc,
            "channel",
            "receive",
            "--package",
            package,
            "--sequence",
            "3",
            "--private-key-path",
            key,
        ]);
        assert_eq!(field(&receive, "reply"), "\"hello\"");

        // A fresh process resumes from the recorded ID: no client state crossed.
        let receipt = run_cli(&[
            "-h",
            "127.0.0.1",
            "-p",
            &grpc,
            "channel",
            "receipt",
            "--package",
            package,
            "--operation-id",
            &operation_id,
            "--private-key-path",
            key,
        ]);
        assert_eq!(field(&receipt, "reply"), "\"sent\"");

        let grant = run_cli(&[
            "-h",
            "127.0.0.1",
            "-p",
            &grpc,
            "channel",
            "grant",
            "--package",
            package,
            "--target",
            &owner_pk,
            "--grant",
            "send,peek",
            "--private-key-path",
            key,
        ]);
        assert_eq!(field(&grant, "reply"), "\"granted\"");

        let revoke = run_cli(&[
            "-h",
            "127.0.0.1",
            "-p",
            &grpc,
            "channel",
            "revoke",
            "--package",
            package,
            "--target",
            &owner_pk,
            "--private-key-path",
            key,
        ]);
        assert_eq!(field(&revoke, "reply"), "\"revoked\"");

        // The package the CLI wrote names the same genesis and URI the install reported.
        let text = std::fs::read_to_string(&package_path).expect("read the package");
        assert!(text.contains(&genesis), "{text}");
        assert!(text.contains(&uri), "{text}");

        node.shutdown().await;
        let _ = std::fs::remove_dir_all(dir);
    });
}
