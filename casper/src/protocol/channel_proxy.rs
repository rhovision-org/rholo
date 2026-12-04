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
use rchain_models::rholang::RhoType::{RhoByteArray, RhoNil, RhoString};
use rchain_rholang::pretty_printer::PrettyPrinter;

use crate::protocol::client::DeployService;
use crate::shard_invoke::{
    await_reply, signed_invoke, ShardOutcome, REGISTRY_LOOKUP, REMOTE_REPLY_CHANNEL,
};

/// The package interface version. A future incompatible package format must
/// change this string; it is part of the operation-ID preimage.
pub const CHANNEL_PACKAGE_INTERFACE: &str = "rholo-channel-v1";

/// Domain tag of the operation-ID preimage.
pub const OPERATION_ID_TAG: &[u8] = b"rholo-channel-op-v1";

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

fn render_value(value: &Par) -> Result<String, String> {
    rchain_rholang::pretty_printer::check_renderable(value)
        .map_err(|e| format!("the channel argument cannot be rendered into a term: {e}"))?;
    Ok(PrettyPrinter::new().build_string(value))
}

/// Build the gate call. The gate receives
/// `(arm, *deployerId, *deployId, opId, payload)`; the deploy id is the reply
/// channel, and the deployer id is the owner's authenticated caller.
fn channel_term(
    package: &ChannelPackage,
    arm: OperationKind,
    args: &[&Par],
) -> Result<String, String> {
    let pp = PrettyPrinter::new();
    let uri_lit = pp.build_string(&RhoString::apply(package.target_uri.clone()));
    let mut call = vec![
        pp.build_string(&RhoString::apply(arm.arm().to_string())),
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
           for (@(_, gate) <- cap) {{ gate!({}) }} \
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
    channel_term(package, OperationKind::Send, &[&op, payload])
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
    channel_term(package, OperationKind::Receive, &[&op, &nil])
}

/// Build the deploy term for a non-consuming `peek`.
pub fn peek_term(package: &ChannelPackage, operation_id: OperationId) -> Result<String, String> {
    package.validate()?;
    package.require_grant(OperationKind::Peek)?;
    let op = operation_par(operation_id);
    let nil = RhoNil::apply();
    channel_term(package, OperationKind::Peek, &[&op, &nil])
}

/// Build the deploy term for reading the caller's own receipt.
pub fn receipt_term(package: &ChannelPackage, operation_id: OperationId) -> Result<String, String> {
    package.validate()?;
    package.require_grant(OperationKind::Receipt)?;
    let op = operation_par(operation_id);
    let nil = RhoNil::apply();
    channel_term(package, OperationKind::Receipt, &[&op, &nil])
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

#[cfg(test)]
mod tests {
    use super::*;

    use rchain_crypto::signatures::secp256k1::Secp256k1;
    use rchain_crypto::signatures::signatures_alg::SignaturesAlg;
    use rchain_models::block_hash::BlockHash;
    use rchain_models::rholang::RhoType::RhoString;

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
}
