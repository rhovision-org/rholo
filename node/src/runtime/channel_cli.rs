//! The `rnode channel` client (issue #711, parent #688).
//!
//! A package is a local handle: it names the owner gate, its shard and genesis domain, and the
//! caller's grant. Every call is an ordinary signed deploy submitted to the **owner's** deploy
//! service and signed in the owner's genesis domain (D-1). The CLI keeps no state: it prints the
//! derived operation ID before submitting, so a lost reply is recovered with `receipt` and the same
//! ID. There is no `remoteCap!(msg)` interpreter syntax and no local continuation.

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use rchain_casper::protocol::channel_proxy::{
    grant_term, install_gate, operation_id_for_par, parse_install_reply, parse_payload_literal,
    peek_term, receipt_term, receive_term, refusal_reason, render_par, resolve_anchor, revoke_term,
    send_term, sign_call, submit_call, ChannelPackage, Grant, OperationId, OperationKind,
};
use rchain_casper::protocol::client::{DeployService, GrpcDeployService};
use rchain_crypto::private_key::PrivateKey;
use rchain_crypto::signatures::secp256k1::Secp256k1;
use rchain_crypto::signatures::signatures_alg::SignaturesAlg;
use rchain_models::ast::Par;
use rchain_models::casper::protocol::casper_message::ChainDomain;
use rchain_models::rholang::RhoType::RhoNil;
use rchain_shared::base16;

use crate::configuration::commandline::options::{
    ChannelCall, ChannelCommand, ChannelGrant, ChannelInstall, ChannelPackageArgs, ChannelRead,
    ChannelReceipt, ChannelRevoke, ChannelSend, ChannelSigning, Options,
};
use crate::effects::StdioConsole;
use crate::runtime::node_main::{resolve_private_key, GRPC_EXTERNAL_PORT};

/// The reference gate template, embedded so `install` works from any working directory.
const REFERENCE_GATE: &str = include_str!("../../../examples/channel-proxy/OwnerGate.rho");

const LISTEN_INTERVAL: std::time::Duration = std::time::Duration::from_millis(250);
const REPLY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

pub async fn run(command: &ChannelCommand, options: &Options) -> Result<(), Vec<String>> {
    match command {
        ChannelCommand::Install(args) => install_command(args, options).await,
        ChannelCommand::Package(args) => package_command(args),
        ChannelCommand::Send(args) => send_command(args, options).await,
        ChannelCommand::Receive(args) => read_command(args, OperationKind::Receive, options).await,
        ChannelCommand::Peek(args) => read_command(args, OperationKind::Peek, options).await,
        ChannelCommand::Receipt(args) => receipt_command(args, options).await,
        ChannelCommand::Grant(args) => grant_command(args, options).await,
        ChannelCommand::Revoke(args) => revoke_command(args, options).await,
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn timestamp(signing: &ChannelSigning) -> i64 {
    signing.timestamp.unwrap_or_else(now_ms)
}

fn load_package(path: &Path) -> Result<ChannelPackage, Vec<String>> {
    let text = std::fs::read_to_string(path).map_err(|e| {
        vec![format!(
            "the channel package {} cannot be read: {e}",
            path.display()
        )]
    })?;
    let package: ChannelPackage = serde_json::from_str(&text).map_err(|e| {
        vec![format!(
            "the channel package {} is not valid JSON: {e}",
            path.display()
        )]
    })?;
    package.validate().map_err(|e| {
        vec![format!(
            "the channel package {} is invalid: {e}",
            path.display()
        )]
    })?;
    Ok(package)
}

fn write_package(path: &Path, package: &ChannelPackage) -> Result<(), Vec<String>> {
    let json = serde_json::to_string_pretty(package)
        .map_err(|e| vec![format!("the channel package cannot be serialized: {e}")])?;
    std::fs::write(path, format!("{json}\n")).map_err(|e| {
        vec![format!(
            "the channel package {} cannot be written: {e}",
            path.display()
        )]
    })
}

fn key_for(signing: &ChannelSigning) -> Result<PrivateKey, Vec<String>> {
    let mut console = StdioConsole;
    resolve_private_key(
        signing.private_key.as_deref(),
        signing.private_key_path.as_deref(),
        &mut console,
    )
}

fn public_key(key: &PrivateKey) -> Result<Vec<u8>, Vec<String>> {
    Secp256k1
        .to_public(key)
        .map(|pk| pk.bytes().to_vec())
        .map_err(|e| vec![format!("the private key has no public half: {e}")])
}

/// Parse `http://host:port` for plaintext gRPC.
fn parse_endpoint(value: &str) -> Result<(String, i32), Vec<String>> {
    let rest = value.strip_prefix("http://").ok_or_else(|| {
        vec![format!(
            "the channel endpoint {value:?} is not http://host:port (gRPC is plaintext)"
        )]
    })?;
    let (host, port) = rest.rsplit_once(':').ok_or_else(|| {
        vec![format!(
            "the channel endpoint {value:?} is not http://host:port (gRPC is plaintext)"
        )]
    })?;
    if host.is_empty() {
        return Err(vec![format!("the channel endpoint {value:?} has no host")]);
    }
    let port = port.parse::<i32>().map_err(|e| {
        vec![format!(
            "the channel endpoint {value:?} has no valid port: {e}"
        )]
    })?;
    Ok((host.to_string(), port))
}

async fn connect(
    options: &Options,
    endpoint: Option<&str>,
    package: Option<&ChannelPackage>,
) -> Result<(GrpcDeployService, String), Vec<String>> {
    let chosen = endpoint.filter(|e| !e.is_empty()).or_else(|| {
        package
            .map(|p| p.endpoint.as_str())
            .filter(|e| !e.is_empty())
    });
    let (host, port) = match chosen {
        Some(value) => parse_endpoint(value)?,
        None => (
            options.grpc_host.clone(),
            options.grpc_port.unwrap_or(GRPC_EXTERNAL_PORT),
        ),
    };
    let service = GrpcDeployService::connect(&host, port, options.grpc_max_recv_message_size)
        .await
        .map_err(|e| vec![e])?;
    Ok((service, format!("http://{host}:{port}")))
}

/// Refuse to sign a package for a node that does not hold its genesis.
async fn verify_domain(
    service: &GrpcDeployService,
    package: &ChannelPackage,
) -> Result<(), Vec<String>> {
    let expected = package.genesis_domain().map_err(|e| vec![e])?;
    let actual = service.chain_domain(&package.shard_id).await?;
    if actual != expected {
        return Err(vec![format!(
            "the package names genesis {} for shard {}, but the node at this endpoint is genesis {}; \
             refusing to sign",
            package.genesis_hash,
            package.shard_id,
            base16::encode(actual.as_bytes())
        )]);
    }
    Ok(())
}

fn grantee_bytes(value: &str) -> Result<Vec<u8>, Vec<String>> {
    let bytes = base16::decode(value)
        .ok_or_else(|| vec![format!("the grant target {value:?} is not base16")])?;
    if bytes.len() != 65 {
        return Err(vec![format!(
            "the grant target must be a 65-byte secp256k1 public key, not {} bytes",
            bytes.len()
        )]);
    }
    Ok(bytes)
}

fn operation_id(
    call: &ChannelCall,
    package: &ChannelPackage,
    caller: &[u8],
    kind: OperationKind,
    payload: &Par,
) -> Result<OperationId, Vec<String>> {
    let supplied = call
        .operation_id
        .as_deref()
        .map(OperationId::from_hex)
        .transpose()
        .map_err(|e| vec![e])?;
    match (call.sequence, supplied) {
        (None, None) => Err(vec![
            "the operation needs --sequence or --operation-id (a retry must reuse one of them)"
                .to_string(),
        ]),
        (Some(sequence), None) => {
            operation_id_for_par(package, caller, sequence, kind, payload).map_err(|e| vec![e])
        }
        (None, Some(id)) => Ok(id),
        (Some(sequence), Some(supplied)) => {
            let derived = operation_id_for_par(package, caller, sequence, kind, payload)
                .map_err(|e| vec![e])?;
            if derived != supplied {
                return Err(vec![
                    "the supplied operation id does not match the sequence, kind and payload"
                        .to_string(),
                ]);
            }
            Ok(supplied)
        }
    }
}

async fn anchor(service: &GrpcDeployService, signing: &ChannelSigning) -> Result<i64, Vec<String>> {
    resolve_anchor(service, signing.valid_after_block_number.unwrap_or(-1)).await
}

async fn submit(
    service: &GrpcDeployService,
    deploy: &rchain_models::casper::protocol::casper_message::SignedDeployData,
    operation_id: Option<OperationId>,
) -> Result<(), Vec<String>> {
    let id_text = operation_id
        .map(|id| id.to_hex())
        .unwrap_or_else(|| "<none>".to_string());
    if let Some(id) = operation_id {
        println!("operation_id={}", id.to_hex());
    }
    match submit_call(service, deploy, LISTEN_INTERVAL, REPLY_TIMEOUT).await {
        rchain_casper::shard_invoke::ShardOutcome::Value(value) => {
            if let Some(reason) = refusal_reason(&value) {
                return Err(vec![format!("the owner gate refused: {reason}")]);
            }
            let rendered = render_par(&value).map_err(|e| vec![e])?;
            println!("reply={rendered}");
            Ok(())
        }
        rchain_casper::shard_invoke::ShardOutcome::Error(reason) => Err(vec![format!(
            "the call outcome is unknown: {reason}; the operation id is {id_text} — read its \
             receipt before retrying"
        )]),
    }
}

async fn sign_and_submit(
    service: &GrpcDeployService,
    package: &ChannelPackage,
    signing: &ChannelSigning,
    key: &PrivateKey,
    term: &str,
    operation_id: Option<OperationId>,
) -> Result<(), Vec<String>> {
    let anchor = anchor(service, signing).await?;
    let deploy = sign_call(
        term,
        key,
        package,
        timestamp(signing),
        signing.phlo_limit,
        signing.phlo_price,
        anchor,
    )
    .map_err(|e| vec![e])?;
    submit(service, &deploy, operation_id).await
}

fn package_command(args: &ChannelPackageArgs) -> Result<(), Vec<String>> {
    let grant = Grant::from_names(&args.grant).map_err(|e| vec![e])?;
    let package = ChannelPackage::v1(
        args.genesis_hash.clone(),
        args.shard_id.clone(),
        args.endpoint.clone(),
        args.target_uri.clone(),
        args.namespace.clone(),
        grant,
    );
    package.validate().map_err(|e| vec![e])?;
    match &args.out {
        Some(path) => {
            write_package(path, &package)?;
            println!("package={}", path.display());
            Ok(())
        }
        None => {
            let json = serde_json::to_string_pretty(&package)
                .map_err(|e| vec![format!("the channel package cannot be serialized: {e}")])?;
            println!("{json}");
            Ok(())
        }
    }
}

async fn install_command(args: &ChannelInstall, options: &Options) -> Result<(), Vec<String>> {
    let key = key_for(&args.signing)?;
    let owner = public_key(&key)?;
    let (service, endpoint) = connect(options, args.endpoint.as_deref(), None).await?;
    let source = match &args.gate_file {
        Some(path) => std::fs::read_to_string(path).map_err(|e| {
            vec![format!(
                "the gate file {} cannot be read: {e}",
                path.display()
            )]
        })?,
        None => REFERENCE_GATE.to_string(),
    };
    let genesis_domain = match args.genesis_hash.as_deref() {
        Some(hex) => Some(
            ChainDomain::from_hex(hex)
                .map_err(|e| vec![format!("--genesis-hash `{hex}` is not a genesis hash: {e}")])?,
        ),
        None => None,
    };
    let (deploy_id, outcome) = install_gate(
        &service,
        &source,
        &key,
        timestamp(&args.signing),
        args.signing.phlo_limit,
        args.signing.phlo_price,
        args.signing.valid_after_block_number.unwrap_or(-1),
        &args.shard_id,
        genesis_domain,
        LISTEN_INTERVAL,
        REPLY_TIMEOUT,
    )
    .await?;

    let value = match outcome {
        rchain_casper::shard_invoke::ShardOutcome::Value(value) => value,
        rchain_casper::shard_invoke::ShardOutcome::Error(reason) => {
            return Err(vec![format!("the install deploy was refused: {reason}")])
        }
    };
    let (uri, installed_owner) = parse_install_reply(&value).map_err(|e| vec![e])?;
    if installed_owner != owner {
        return Err(vec![format!(
            "the install reply names owner {} but this key is {}",
            base16::encode(&installed_owner),
            base16::encode(&owner)
        )]);
    }
    let genesis = match args.genesis_hash.as_deref() {
        Some(hex) => hex.to_string(),
        None => {
            let domain = service
                .chain_domain(&args.shard_id)
                .await
                .map_err(|errors| errors)?;
            base16::encode(domain.as_bytes())
        }
    };

    println!("deploy_id={}", base16::encode(&deploy_id));
    println!("uri={uri}");
    println!("owner_pk={}", base16::encode(&owner));
    println!("genesis_hash={genesis}");
    println!("endpoint={endpoint}");

    if let Some(path) = &args.package_out {
        let grant = Grant::from_names(&args.grant).map_err(|e| vec![e])?;
        let package = ChannelPackage::v1(
            genesis,
            args.shard_id.clone(),
            endpoint,
            uri,
            args.namespace.clone(),
            grant,
        );
        package.validate().map_err(|e| vec![e])?;
        write_package(path, &package)?;
        println!("package={}", path.display());
    }
    Ok(())
}

async fn send_command(args: &ChannelSend, options: &Options) -> Result<(), Vec<String>> {
    let package = load_package(&args.call.target.package)?;
    let (service, _) = connect(
        options,
        args.call.target.endpoint.as_deref(),
        Some(&package),
    )
    .await?;
    verify_domain(&service, &package).await?;
    let key = key_for(&args.call.signing)?;
    let caller = public_key(&key)?;
    let payload = match (&args.payload, &args.payload_file) {
        (Some(text), None) => parse_payload_literal(text).map_err(|e| vec![e])?,
        (None, Some(path)) => {
            let text = std::fs::read_to_string(path).map_err(|e| {
                vec![format!(
                    "the payload file {} cannot be read: {e}",
                    path.display()
                )]
            })?;
            parse_payload_literal(&text).map_err(|e| vec![e])?
        }
        _ => {
            return Err(vec![
                "a send needs a payload: pass --payload <rholang literal> or --payload-file <path>"
                    .to_string(),
            ])
        }
    };
    let id = operation_id(&args.call, &package, &caller, OperationKind::Send, &payload)?;
    let term = send_term(&package, id, &payload).map_err(|e| vec![e])?;
    sign_and_submit(
        &service,
        &package,
        &args.call.signing,
        &key,
        &term,
        Some(id),
    )
    .await
}

async fn read_command(
    args: &ChannelRead,
    kind: OperationKind,
    options: &Options,
) -> Result<(), Vec<String>> {
    let package = load_package(&args.call.target.package)?;
    let (service, _) = connect(
        options,
        args.call.target.endpoint.as_deref(),
        Some(&package),
    )
    .await?;
    verify_domain(&service, &package).await?;
    let key = key_for(&args.call.signing)?;
    let caller = public_key(&key)?;
    let nil = RhoNil::apply();
    let id = operation_id(&args.call, &package, &caller, kind, &nil)?;
    let term = match kind {
        OperationKind::Receive => receive_term(&package, id),
        OperationKind::Peek => peek_term(&package, id),
        OperationKind::Send | OperationKind::Receipt => {
            return Err(vec![format!("internal: {kind:?} is not a read operation")])
        }
    }
    .map_err(|e| vec![e])?;
    sign_and_submit(
        &service,
        &package,
        &args.call.signing,
        &key,
        &term,
        Some(id),
    )
    .await
}

async fn receipt_command(args: &ChannelReceipt, options: &Options) -> Result<(), Vec<String>> {
    let package = load_package(&args.target.package)?;
    let (service, _) = connect(options, args.target.endpoint.as_deref(), Some(&package)).await?;
    verify_domain(&service, &package).await?;
    let key = key_for(&args.signing)?;
    let id = OperationId::from_hex(&args.operation_id).map_err(|e| vec![e])?;
    let term = receipt_term(&package, id).map_err(|e| vec![e])?;
    sign_and_submit(&service, &package, &args.signing, &key, &term, Some(id)).await
}

async fn grant_command(args: &ChannelGrant, options: &Options) -> Result<(), Vec<String>> {
    let package = load_package(&args.target.package)?;
    let (service, _) = connect(options, args.target.endpoint.as_deref(), Some(&package)).await?;
    verify_domain(&service, &package).await?;
    let key = key_for(&args.signing)?;
    let grantee = grantee_bytes(&args.grantee)?;
    let grant = Grant::from_names(&args.grant).map_err(|e| vec![e])?;
    let term = grant_term(&package, &grantee, grant).map_err(|e| vec![e])?;
    println!("target={}", base16::encode(&grantee));
    sign_and_submit(&service, &package, &args.signing, &key, &term, None).await
}

async fn revoke_command(args: &ChannelRevoke, options: &Options) -> Result<(), Vec<String>> {
    let package = load_package(&args.target.package)?;
    let (service, _) = connect(options, args.target.endpoint.as_deref(), Some(&package)).await?;
    verify_domain(&service, &package).await?;
    let key = key_for(&args.signing)?;
    let grantee = grantee_bytes(&args.grantee)?;
    let term = revoke_term(&package, &grantee).map_err(|e| vec![e])?;
    println!("target={}", base16::encode(&grantee));
    sign_and_submit(&service, &package, &args.signing, &key, &term, None).await
}
