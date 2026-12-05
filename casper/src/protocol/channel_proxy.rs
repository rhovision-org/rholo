//! **Client-side packaged channel proxies** (issue #688 A2, restricted subset).
//!
//! The native primitive is already a caller-signed remote deploy
//! ([`crate::shard_invoke`]). This module packages that primitive: a
//! [`ChannelPackage`] names an owner gate, a shard and a genesis domain; an
//! [`OperationId`] names one logical operation; and the builders compile
//! `send`, `receive`, `peek` and `receipt` into ordinary deploys that call the
//! gate's arms.
//!
//! **This is deliberately not reducer syntax.** `remoteCap!(msg)` and
//! `for (x <- remoteCap)` remain a target interface (§5 of #688). The client
//! builds terms and signs them; the owner gate is an ordinary Rholang contract.
//! There is no consensus rule, name derivation or encoding change here.
//!
//! **Domain binding.** A package carries the owner's genesis hash. Every deploy
//! is signed in that domain through [`signed_invoke`](crate::shard_invoke::signed_invoke),
//! so a package for one network cannot be replayed against another (D-1).
//!
//! **Operation IDs are the dedupe key.** A retry must reuse the same
//! [`OperationId`], not derive a fresh one. The ID is domain-separated and
//! includes the owner, shard, target, namespace, caller, sequence, operation
//! kind and payload digest. The owner gate stores the receipt under it, so a
//! lost reply is recovered by [`receipt_term`] rather than by repeating the
//! effect.

use std::time::Duration;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use rchain_crypto::hash::blake2b256_hash::Blake2b256Hash;
use rchain_crypto::private_key::PrivateKey;
use rchain_models::ast::Par;
use rchain_models::casper::protocol::casper_message::{
    ChainDomain, DeployDomain, SignedDeployData,
};
use rchain_models::rholang::RhoType::{
    RhoBoolean, RhoByteArray, RhoNil, RhoString, RhoTupleN, RhoUri,
};
use rchain_rholang::pretty_printer::PrettyPrinter;

use crate::protocol::client::{resolve_valid_after_block_number, DeployService};
use crate::shard_invoke::{
    await_reply, signed_invoke, ShardOutcome, REGISTRY_LOOKUP, REMOTE_REPLY_CHANNEL,
};

/// The package interface version. A future incompatible package format must
/// change this string; it is part of the operation-ID preimage.
pub const CHANNEL_PACKAGE_INTERFACE: &str = "rholo-channel-v1";

/// Domain tag of the operation-ID preimage.
pub const OPERATION_ID_TAG: &[u8] = b"rholo-channel-op-v1";

/// The public name the reference gate publishes its registry URI on at install.
pub const CHANNEL_GATE_URI_CHANNEL: &str = "channel-gate:uri";

/// One grant level on the owner gate.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Grant {
    pub send: bool,
    pub receive: bool,
    pub peek: bool,
}

impl Grant {
    pub const SEND: Self = Self {
        send: true,
        receive: false,
        peek: false,
    };
    pub const RECEIVE: Self = Self {
        send: false,
        receive: true,
        peek: false,
    };
    pub const PEEK: Self = Self {
        send: false,
        receive: false,
        peek: true,
    };
    pub const ALL: Self = Self {
        send: true,
        receive: true,
        peek: true,
    };

    pub fn any(&self) -> bool {
        self.send || self.receive || self.peek
    }

    /// Whether this grant covers `kind`. A receipt is caller-scoped (the gate
    /// keys it by the authenticated `deployerId` and the operation ID), so it
    /// needs no additional grant.
    pub fn allows(&self, kind: OperationKind) -> bool {
        match kind {
            OperationKind::Send => self.send,
            OperationKind::Receive => self.receive,
            OperationKind::Peek => self.peek,
            OperationKind::Receipt => true,
        }
    }

    /// Parse a comma-separated subset of `send,receive,peek`.
    pub fn from_names(names: &str) -> Result<Self, String> {
        let mut grant = Self::default();
        let mut named = false;
        for name in names.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            match name {
                "send" => grant.send = true,
                "receive" => grant.receive = true,
                "peek" => grant.peek = true,
                _ => {
                    return Err(format!(
                        "unknown grant {name:?}: expected a comma-separated subset of \
                         send, receive, peek"
                    ))
                }
            }
            named = true;
        }
        if !named {
            return Err(
                "a grant must name at least one of send, receive, peek (use revoke to remove one)"
                    .to_string(),
            );
        }
        Ok(grant)
    }

    /// Render this grant as a comma-separated list, in a stable order.
    pub fn to_names(&self) -> String {
        let mut names = Vec::new();
        if self.send {
            names.push("send");
        }
        if self.receive {
            names.push("receive");
        }
        if self.peek {
            names.push("peek");
        }
        names.join(",")
    }
}

/// The operation a package call performs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum OperationKind {
    Send,
    Receive,
    Peek,
    Receipt,
}

impl OperationKind {
    /// The gate arm name. These are contract methods, not Rholang syntax.
    pub fn arm(self) -> &'static str {
        match self {
            OperationKind::Send => "send",
            OperationKind::Receive => "receive",
            OperationKind::Peek => "peek",
            OperationKind::Receipt => "receipt",
        }
    }

    fn domain_byte(self) -> u8 {
        match self {
            OperationKind::Send => 0,
            OperationKind::Receive => 1,
            OperationKind::Peek => 2,
            OperationKind::Receipt => 3,
        }
    }
}

/// A packaged remote capability: where the owner gate lives, which domain signs
/// for it, and what this package is allowed to do.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelPackage {
    /// Format version of this package record. Only `1` is accepted.
    pub version: u16,
    /// Hex-encoded genesis block hash of the owner network.
    pub genesis_hash: String,
    /// The owner shard id (the deploy service rejects a mismatch).
    pub shard_id: String,
    /// The owner deploy-service endpoint. Informational for the client; it is
    /// not part of the signed deploy.
    pub endpoint: String,
    /// The registry URI of the owner gate contract.
    pub target_uri: String,
    /// The package interface version (`CHANNEL_PACKAGE_INTERFACE`).
    pub interface: String,
    /// Owner-defined namespace, so two packages with the same target do not
    /// share operation-ID space.
    pub namespace: String,
    /// The grant this package carries.
    pub grant: Grant,
}

impl ChannelPackage {
    /// A v1 package for `target_uri`.
    pub fn v1(
        genesis_hash: impl Into<String>,
        shard_id: impl Into<String>,
        endpoint: impl Into<String>,
        target_uri: impl Into<String>,
        namespace: impl Into<String>,
        grant: Grant,
    ) -> Self {
        Self {
            version: 1,
            genesis_hash: genesis_hash.into(),
            shard_id: shard_id.into(),
            endpoint: endpoint.into(),
            target_uri: target_uri.into(),
            interface: CHANNEL_PACKAGE_INTERFACE.to_string(),
            namespace: namespace.into(),
            grant,
        }
    }

    /// Reject a package the client cannot safely sign for.
    pub fn validate(&self) -> Result<(), String> {
        if self.version != 1 {
            return Err(format!(
                "unsupported channel package version {} (expected 1)",
                self.version
            ));
        }
        if self.interface != CHANNEL_PACKAGE_INTERFACE {
            return Err(format!(
                "unsupported channel interface {:?} (expected {:?})",
                self.interface, CHANNEL_PACKAGE_INTERFACE
            ));
        }
        if self.shard_id.is_empty() {
            return Err("the channel package has no shard id".to_string());
        }
        if self.endpoint.is_empty() {
            return Err("the channel package has no endpoint".to_string());
        }
        if self.target_uri.is_empty() || !self.target_uri.starts_with("rho:") {
            return Err(format!(
                "the channel package target {:?} is not a registry URI",
                self.target_uri
            ));
        }
        if self.namespace.is_empty() {
            return Err("the channel package has no operation namespace".to_string());
        }
        if !self.grant.any() {
            return Err("the channel package carries no grant".to_string());
        }
        self.genesis_domain()?;
        Ok(())
    }

    /// The owner's genesis identity, parsed from [`Self::genesis_hash`].
    pub fn genesis_domain(&self) -> Result<ChainDomain, String> {
        ChainDomain::from_hex(&self.genesis_hash)
            .map_err(|e| format!("the channel package genesis hash is invalid: {e}"))
    }

    /// Refuse an operation outside the package's grant.
    pub fn require_grant(&self, kind: OperationKind) -> Result<(), String> {
        if self.grant.allows(kind) {
            Ok(())
        } else {
            Err(format!(
                "the channel package does not grant {:?} (grant: send={}, receive={}, peek={})",
                kind, self.grant.send, self.grant.receive, self.grant.peek
            ))
        }
    }
}

/// A stable identifier for one logical channel operation.
///
/// Derive once per operation and reuse it on every retry. A fresh ID for a
/// retry defeats the owner gate's dedupe and can duplicate the effect.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct OperationId([u8; 32]);

impl OperationId {
    /// Derive the ID for one operation.
    ///
    /// `sequence` is the caller's logical sequence (persisted by the caller's
    /// outbox). `payload_digest` binds the exact request; use
    /// [`payload_digest`] for a byte payload.
    pub fn derive(
        package: &ChannelPackage,
        caller: &[u8],
        sequence: u64,
        kind: OperationKind,
        payload_digest: &[u8; 32],
    ) -> Result<Self, String> {
        package.validate()?;
        let genesis = package.genesis_domain()?;
        let sequence = sequence.to_be_bytes();
        let kind = [kind.domain_byte()];
        let parts: [&[u8]; 8] = [
            OPERATION_ID_TAG,
            genesis.as_bytes(),
            package.shard_id.as_bytes(),
            package.target_uri.as_bytes(),
            package.namespace.as_bytes(),
            caller,
            &sequence,
            payload_digest,
        ];
        // The kind is one byte and must not be confused with a trailing field.
        let mut tagged = Vec::with_capacity(parts.iter().map(|p| 4 + p.len()).sum::<usize>() + 5);
        for part in parts {
            tagged.extend_from_slice(&(part.len() as u32).to_be_bytes());
            tagged.extend_from_slice(part);
        }
        tagged.extend_from_slice(&(kind.len() as u32).to_be_bytes());
        tagged.extend_from_slice(&kind);
        Ok(Self(*Blake2b256Hash::create(&tagged).as_bytes()))
    }

    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    pub fn to_hex(&self) -> String {
        rchain_shared::base16::encode(&self.0)
    }

    pub fn from_hex(value: &str) -> Result<Self, String> {
        let bytes = rchain_shared::base16::decode(value)
            .ok_or_else(|| "the operation id is not valid hex".to_string())?;
        let array: [u8; 32] = bytes
            .try_into()
            .map_err(|_| "the operation id must be 32 bytes".to_string())?;
        Ok(Self(array))
    }

    fn as_par(&self) -> Par {
        RhoByteArray::apply(self.0.to_vec())
    }
}

impl Serialize for OperationId {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_hex())
    }
}

impl<'de> Deserialize<'de> for OperationId {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        Self::from_hex(&value).map_err(serde::de::Error::custom)
    }
}

/// The digest of a request payload, for [`OperationId::derive`].
pub fn payload_digest(payload: &[u8]) -> [u8; 32] {
    *Blake2b256Hash::create(payload).as_bytes()
}

/// Parse one Rholang value literal for a `send` payload.
///
/// The literal is normalized before it is rendered, so a retry from the same literal
/// produces the same [`OperationId`]. Only a value is accepted: a process, name or
/// unforgeable term is refused by the renderer.
pub fn parse_payload_literal(source: &str) -> Result<Par, String> {
    let closed = rchain_rholang::normalizer::source_to_adt(source)
        .map_err(|e| format!("the payload literal cannot be parsed: {e}"))?;
    let value: Par = closed.into();
    rchain_rholang::pretty_printer::check_renderable(&value).map_err(|e| {
        format!("the payload must be a value that can be written into a deploy term: {e}")
    })?;
    Ok(value)
}

/// Derive the operation ID from a parsed payload.
///
/// The digest binds the **normalized rendered value**, not the raw source text, so replaying
/// the recorded inputs reproduces the ID. `OperationId::derive` is unchanged.
pub fn operation_id_for_par(
    package: &ChannelPackage,
    caller: &[u8],
    sequence: u64,
    kind: OperationKind,
    payload: &Par,
) -> Result<OperationId, String> {
    package.validate()?;
    let rendered = render_value(payload)?;
    OperationId::derive(
        package,
        caller,
        sequence,
        kind,
        &payload_digest(rendered.as_bytes()),
    )
}

/// Render a reply value for an operator or a test.
pub fn render_par(value: &Par) -> Result<String, String> {
    render_value(value)
}

/// If `value` is the gate's `("error", reason)` reply, return the reason.
pub fn refusal_reason(value: &Par) -> Option<String> {
    let parts = RhoTupleN::unapply(value)?;
    if parts.len() != 2 || RhoString::unapply(&parts[0])? != "error" {
        return None;
    }
    RhoString::unapply(&parts[1]).map(str::to_string)
}

/// Parse the install deploy's `(uri, ownerPk)` reply.
pub fn parse_install_reply(value: &Par) -> Result<(String, Vec<u8>), String> {
    let parts = RhoTupleN::unapply(value).ok_or_else(|| {
        format!(
            "the install reply is not a tuple: {}",
            rendered_or_raw(value)
        )
    })?;
    if parts.len() != 2 {
        return Err(format!(
            "the install reply is not (uri, ownerPk): {}",
            rendered_or_raw(value)
        ));
    }
    let uri = RhoUri::unapply(&parts[0])
        .or_else(|| RhoString::unapply(&parts[0]))
        .ok_or_else(|| "the install reply does not name a registry URI".to_string())?;
    let owner = RhoByteArray::unapply(&parts[1])
        .ok_or_else(|| "the install reply does not carry the owner public key".to_string())?;
    Ok((uri.to_string(), owner.to_vec()))
}

fn rendered_or_raw(value: &Par) -> String {
    render_value(value).unwrap_or_else(|_| format!("{value:?}"))
}

fn render_value(value: &Par) -> Result<String, String> {
    rchain_rholang::pretty_printer::check_renderable(value)
        .map_err(|e| format!("the channel argument cannot be rendered into a term: {e}"))?;
    Ok(PrettyPrinter::new().build_string(value))
}

/// Build a gate call. The gate receives
/// `(arm, *deployerId, *deployId, arg, payload)`; the deploy id is the reply
/// channel, and the deployer id is the owner's authenticated caller. `arg` is
/// the operation ID on the four channel arms and `Nil` on the owner admin arms.
fn gate_call_term(package: &ChannelPackage, arm: &str, args: &[&Par]) -> Result<String, String> {
    let pp = PrettyPrinter::new();
    let uri_lit = pp.build_string(&RhoString::apply(package.target_uri.clone()));
    let mut call = vec![
        pp.build_string(&RhoString::apply(arm.to_string())),
        "*deployerId".to_string(),
        "*deployId".to_string(),
    ];
    for arg in args {
        call.push(render_value(arg)?);
    }
    Ok(format!(
        "new lookup(`{REGISTRY_LOOKUP}`), deployId(`{REMOTE_REPLY_CHANNEL}`), \
             deployerId(`rho:rchain:deployerId`), cap in {{ \
           lookup!({uri_lit}, *cap) | \
           for (@(_, gate) <- cap) {{ @gate!({}) }} \
         }}",
        call.join(", ")
    ))
}

fn operation_par(operation_id: OperationId) -> Par {
    operation_id.as_par()
}

/// Build the deploy term for an authorised `send`.
pub fn send_term(
    package: &ChannelPackage,
    operation_id: OperationId,
    payload: &Par,
) -> Result<String, String> {
    package.validate()?;
    package.require_grant(OperationKind::Send)?;
    let op = operation_par(operation_id);
    gate_call_term(package, OperationKind::Send.arm(), &[&op, payload])
}

/// Build the deploy term for a `receive` intent.
///
/// The intent is asynchronous: the gate consumes one matching message when one
/// is available and stores the outcome under the operation ID. The caller reads
/// it with [`receipt_term`]. There is no local continuation resume in this
/// subset.
pub fn receive_term(package: &ChannelPackage, operation_id: OperationId) -> Result<String, String> {
    package.validate()?;
    package.require_grant(OperationKind::Receive)?;
    let op = operation_par(operation_id);
    let nil = RhoNil::apply();
    gate_call_term(package, OperationKind::Receive.arm(), &[&op, &nil])
}

/// Build the deploy term for a non-consuming `peek`.
pub fn peek_term(package: &ChannelPackage, operation_id: OperationId) -> Result<String, String> {
    package.validate()?;
    package.require_grant(OperationKind::Peek)?;
    let op = operation_par(operation_id);
    let nil = RhoNil::apply();
    gate_call_term(package, OperationKind::Peek.arm(), &[&op, &nil])
}

/// Build the deploy term for reading the caller's own receipt.
///
/// `operation_id` is the **effect's** ID. Deriving a fresh ID with
/// [`OperationKind::Receipt`] would name a different preimage and find no stored receipt.
pub fn receipt_term(package: &ChannelPackage, operation_id: OperationId) -> Result<String, String> {
    package.validate()?;
    package.require_grant(OperationKind::Receipt)?;
    let op = operation_par(operation_id);
    let nil = RhoNil::apply();
    gate_call_term(package, OperationKind::Receipt.arm(), &[&op, &nil])
}

/// Build the owner's `grant` call. The owner gate authenticates the *caller* as the
/// installer; the package's own grant is not consulted.
pub fn grant_term(
    package: &ChannelPackage,
    target_pk: &[u8],
    grant: Grant,
) -> Result<String, String> {
    package.validate()?;
    let nil = RhoNil::apply();
    let target = RhoByteArray::apply(target_pk.to_vec());
    let rights = RhoTupleN::apply(vec![
        RhoBoolean::apply(grant.send),
        RhoBoolean::apply(grant.receive),
        RhoBoolean::apply(grant.peek),
    ]);
    let payload = RhoTupleN::apply(vec![target, rights]);
    gate_call_term(package, "grant", &[&nil, &payload])
}

/// Build the owner's `revoke` call. The owner gate authenticates the *caller* as the
/// installer; the package's own grant is not consulted.
pub fn revoke_term(package: &ChannelPackage, target_pk: &[u8]) -> Result<String, String> {
    package.validate()?;
    let nil = RhoNil::apply();
    let target = RhoByteArray::apply(target_pk.to_vec());
    gate_call_term(package, "revoke", &[&nil, &target])
}

/// Sign a channel term as the caller, in the package's genesis domain.
#[allow(clippy::too_many_arguments)]
pub fn sign_call(
    term: &str,
    caller_key: &PrivateKey,
    package: &ChannelPackage,
    timestamp: i64,
    phlo_limit: i64,
    phlo_price: i64,
    valid_after_block_number: i64,
) -> Result<SignedDeployData, String> {
    let domain = DeployDomain::Chain(package.genesis_domain()?);
    signed_invoke(
        term,
        caller_key,
        timestamp,
        phlo_limit,
        phlo_price,
        valid_after_block_number,
        &package.shard_id,
        domain,
    )
}

/// Submit a signed channel call to the owner service and await its reply.
///
/// The reply is data on the deploy's own channel, not a `deployStatus` poll; a
/// timeout is an unknown outcome and the caller should retry the same
/// [`OperationId`] and then read its receipt.
pub async fn submit_call(
    service: &dyn DeployService,
    deploy: &SignedDeployData,
    listen_interval: Duration,
    timeout: Duration,
) -> ShardOutcome {
    let deploy_id = deploy.sig.clone();
    match service.deploy(deploy).await {
        Ok(_) => await_reply(service, &deploy_id, listen_interval, timeout).await,
        Err(errors) => ShardOutcome::Error(errors.join("; ")),
    }
}

/// Resolve a negative anchor against the node's current height.
pub async fn resolve_anchor(
    service: &dyn DeployService,
    requested: i64,
) -> Result<i64, Vec<String>> {
    resolve_valid_after_block_number(service, requested).await
}

/// Install the reference gate as the owner and await its `(uri, ownerPk)` reply.
///
/// `deploy_file_program` returns no deploy id, so this helper signs the source itself and
/// returns `(deploy_id, reply)`; the caller uses the id for settlement and the reply for the
/// package. The deploy is signed in the target genesis domain (D-1).
#[allow(clippy::too_many_arguments)]
pub async fn install_gate(
    service: &dyn DeployService,
    source: &str,
    owner_key: &PrivateKey,
    timestamp: i64,
    phlo_limit: i64,
    phlo_price: i64,
    valid_after_block_number: i64,
    shard_id: &str,
    genesis_domain: Option<ChainDomain>,
    listen_interval: Duration,
    timeout: Duration,
) -> Result<(Vec<u8>, ShardOutcome), Vec<String>> {
    let anchor = resolve_anchor(service, valid_after_block_number).await?;
    let domain = match genesis_domain {
        Some(domain) => domain,
        None => service.chain_domain(shard_id).await?,
    };
    let deploy = signed_invoke(
        source,
        owner_key,
        timestamp,
        phlo_limit,
        phlo_price,
        anchor,
        shard_id,
        DeployDomain::Chain(domain),
    )
    .map_err(|e| vec![e])?;
    let deploy_id = deploy.sig.clone();
    let outcome = submit_call(service, &deploy, listen_interval, timeout).await;
    Ok((deploy_id, outcome))
}

#[cfg(test)]
mod tests {
    use super::*;

    use rchain_crypto::signatures::secp256k1::Secp256k1;
    use rchain_crypto::signatures::signatures_alg::SignaturesAlg;
    use rchain_models::block_hash::BlockHash;
    use rchain_models::rholang::RhoType::{RhoByteArray, RhoString, RhoUri};

    use crate::construct_deploy;

    fn package() -> ChannelPackage {
        ChannelPackage::v1(
            BlockHash::new([7u8; 32]).to_hex(),
            "root",
            "http://127.0.0.1:40403",
            "rho:id:gate",
            "default",
            Grant::ALL,
        )
    }

    #[test]
    fn package_round_trips_json() {
        let package = package();
        let json = serde_json::to_string(&package).expect("serialize");
        let back: ChannelPackage = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(back, package);
    }

    #[test]
    fn package_rejects_a_bad_genesis() {
        let mut package = package();
        package.genesis_hash = "not-hex".to_string();
        assert!(package.validate().is_err());
    }

    #[test]
    fn package_rejects_an_empty_grant() {
        let package = ChannelPackage::v1(
            BlockHash::new([7u8; 32]).to_hex(),
            "root",
            "http://127.0.0.1:40403",
            "rho:id:gate",
            "default",
            Grant::default(),
        );
        assert!(package.validate().is_err());
    }

    #[test]
    fn operation_id_is_stable_across_calls() {
        let package = package();
        let one = OperationId::derive(&package, &[9u8; 33], 1, OperationKind::Send, &[0xAB; 32])
            .expect("derive");
        let two = OperationId::derive(&package, &[9u8; 33], 1, OperationKind::Send, &[0xAB; 32])
            .expect("derive");
        assert_eq!(one, two);
    }

    #[test]
    fn operation_id_binds_the_sequence_and_kind() {
        let package = package();
        let one = OperationId::derive(&package, &[9u8; 33], 1, OperationKind::Send, &[0xAB; 32])
            .expect("derive");
        let other_sequence =
            OperationId::derive(&package, &[9u8; 33], 2, OperationKind::Send, &[0xAB; 32])
                .expect("derive");
        let other_kind =
            OperationId::derive(&package, &[9u8; 33], 1, OperationKind::Receive, &[0xAB; 32])
                .expect("derive");
        assert_ne!(one, other_sequence);
        assert_ne!(one, other_kind);
    }

    #[test]
    fn operation_id_golden_vector() {
        let package = package();
        let id = OperationId::derive(&package, &[9u8; 33], 1, OperationKind::Send, &[0xAB; 32])
            .expect("derive");
        assert_eq!(
            id.to_hex(),
            "fba446e54ec03ea0e0a7a9fd81848794370ed44cd9eae37510c6f866464c4a1f"
        );
    }

    #[test]
    fn operation_id_round_trips_hex() {
        let id = OperationId::derive(&package(), &[9u8; 33], 1, OperationKind::Send, &[0xAB; 32])
            .expect("derive");
        assert_eq!(OperationId::from_hex(&id.to_hex()).expect("parse"), id);
    }

    #[test]
    fn send_term_invokes_the_gate_send_arm() {
        let package = package();
        let id = OperationId::derive(&package, &[9u8; 33], 1, OperationKind::Send, &[0xAB; 32])
            .expect("derive");
        let term =
            send_term(&package, id, &RhoString::apply("hello".to_string())).expect("send term");
        assert!(term.contains("rho:id:gate"), "{term}");
        assert!(term.contains("\"send\""), "{term}");
        assert!(term.contains("*deployerId"), "{term}");
        assert!(term.contains("rho:rchain:deployerId"), "{term}");
        assert!(term.contains(&id.to_hex()), "{term}");
        assert!(term.contains("hello"), "{term}");
    }

    #[test]
    fn a_send_package_cannot_build_a_receive() {
        let mut package = package();
        package.grant = Grant::SEND;
        let id = OperationId::derive(&package, &[9u8; 33], 1, OperationKind::Receive, &[0xAB; 32])
            .expect("derive");
        assert!(receive_term(&package, id).is_err());
    }

    #[test]
    fn a_peek_package_can_build_a_peek_but_not_a_send() {
        let mut package = package();
        package.grant = Grant::PEEK;
        let id = OperationId::derive(&package, &[9u8; 33], 1, OperationKind::Peek, &[0xAB; 32])
            .expect("derive");
        assert!(peek_term(&package, id).is_ok());
        assert!(send_term(&package, id, &RhoString::apply("x".to_string())).is_err());
    }

    #[test]
    fn a_receipt_needs_no_operation_grant() {
        let mut package = package();
        package.grant = Grant::SEND;
        let id = OperationId::derive(&package, &[9u8; 33], 1, OperationKind::Receipt, &[0xAB; 32])
            .expect("derive");
        assert!(receipt_term(&package, id).is_ok());
    }

    #[test]
    #[allow(clippy::result_large_err)] // the parser's error type is what it is
    fn owner_gate_template_parses() {
        let src = include_str!("../../../examples/channel-proxy/OwnerGate.rho");
        // The parser recurses over the term; the contract is large enough to
        // need more than the default test-thread stack.
        let parsed = std::thread::Builder::new()
            .stack_size(32 * 1024 * 1024)
            .spawn(move || rchain_rholang::parser::parse(src))
            .expect("spawn parser")
            .join()
            .expect("parser thread");
        parsed.expect("the owner gate template parses");
    }

    #[test]
    fn signed_call_uses_the_target_domain() {
        let package = package();
        let caller = construct_deploy::default_sec();
        let caller_pub = Secp256k1.to_public(&caller).expect("public key");
        let id = OperationId::derive(
            &package,
            caller_pub.bytes(),
            1,
            OperationKind::Send,
            &[0xAB; 32],
        )
        .expect("derive");
        let term = send_term(&package, id, &RhoString::apply("x".to_string())).expect("term");
        let deploy = sign_call(&term, &caller, &package, 0, 90_000, 1, 0).expect("sign");
        let domain = DeployDomain::Chain(package.genesis_domain().expect("genesis"));
        assert_eq!(deploy.deployer, caller_pub.bytes());
        assert_eq!(deploy.data.shard_id, package.shard_id);
        assert!(deploy.verify_signature(domain));
    }

    #[test]
    fn a_payload_literal_parses_to_a_value_and_refuses_a_process() {
        let value = parse_payload_literal("\"hello\"").expect("a string literal");
        assert!(render_par(&value).expect("render").contains("hello"));
        assert!(
            parse_payload_literal("new x in { x!(1) }").is_err(),
            "a process is not a payload value"
        );
    }

    #[test]
    fn operation_id_for_par_is_stable_and_binds_the_payload() {
        let package = package();
        let caller = [9u8; 33];
        let hello = parse_payload_literal("\"hello\"").expect("literal");
        let bye = parse_payload_literal("\"bye\"").expect("literal");
        let one = operation_id_for_par(&package, &caller, 1, OperationKind::Send, &hello)
            .expect("derive");
        let two = operation_id_for_par(&package, &caller, 1, OperationKind::Send, &hello)
            .expect("derive");
        let other =
            operation_id_for_par(&package, &caller, 1, OperationKind::Send, &bye).expect("derive");
        assert_eq!(one, two);
        assert_ne!(one, other);
    }

    #[test]
    fn receipt_term_carries_the_effect_operation_id() {
        let package = package();
        let id = OperationId::derive(&package, &[9u8; 33], 1, OperationKind::Send, &[0xAB; 32])
            .expect("derive");
        let term = receipt_term(&package, id).expect("receipt term");
        assert!(term.contains("\"receipt\""), "{term}");
        assert!(term.contains(&id.to_hex()), "{term}");
    }

    #[test]
    fn grant_and_revoke_terms_invoke_the_owner_arms() {
        let package = package();
        let target = [3u8; 65];
        let grant = grant_term(&package, &target, Grant::SEND).expect("grant term");
        assert!(grant.contains("\"grant\""), "{grant}");
        assert!(grant.contains("*deployerId"), "{grant}");
        assert!(grant.contains("hexToBytes"), "{grant}");
        assert!(grant.contains("true"), "{grant}");
        let revoke = revoke_term(&package, &target).expect("revoke term");
        assert!(revoke.contains("\"revoke\""), "{revoke}");
        assert!(revoke.contains("hexToBytes"), "{revoke}");
        rchain_rholang::parser::parse(&grant).expect("the grant term parses");
        rchain_rholang::parser::parse(&revoke).expect("the revoke term parses");
    }

    #[test]
    fn grant_names_round_trip_and_refuse_unknown_names() {
        let grant = Grant::from_names("send,peek").expect("a subset");
        assert_eq!(
            grant,
            Grant {
                send: true,
                receive: false,
                peek: true
            }
        );
        assert_eq!(grant.to_names(), "send,peek");
        assert!(Grant::from_names("").is_err());
        assert!(Grant::from_names("read").is_err());
        assert_eq!(Grant::ALL.to_names(), "send,receive,peek");
    }

    #[test]
    fn refusal_reason_reads_the_error_tuple() {
        let error = RhoTupleN::apply(vec![
            RhoString::apply("error".to_string()),
            RhoString::apply("no grant".to_string()),
        ]);
        assert_eq!(refusal_reason(&error).as_deref(), Some("no grant"));
        assert!(refusal_reason(&RhoString::apply("sent".to_string())).is_none());
    }

    #[test]
    fn parse_install_reply_reads_the_uri_and_owner() {
        let reply = RhoTupleN::apply(vec![
            RhoUri::apply("rho:id:abc".to_string()),
            RhoByteArray::apply(vec![1, 2, 3]),
        ]);
        let (uri, owner) = parse_install_reply(&reply).expect("install reply");
        assert_eq!(uri, "rho:id:abc");
        assert_eq!(owner, vec![1, 2, 3]);
    }

    #[test]
    fn owner_gate_template_registers_a_tuple_and_binds_the_installer() {
        let src = include_str!("../../../examples/channel-proxy/OwnerGate.rho");
        assert!(
            src.contains("insertArbitrary!((0, *gate), *uriOut)"),
            "{src}"
        );
        assert!(
            src.contains("contract gate(@method, deployerId, reply, @opId, @payload)"),
            "{src}"
        );
        assert!(src.contains("ownerPk"), "{src}");
        assert!(src.contains("\"grant\""), "{src}");
        assert!(src.contains("\"revoke\""), "{src}");
        assert!(!src.contains("contract adminCmd"), "{src}");
        assert!(!src.contains("bundle+{*gate}"), "{src}");
    }
}
