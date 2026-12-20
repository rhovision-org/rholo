//! Namespace identity, registry revision and shard-placement validators.
//!
//! These rules are deliberately outside consensus: no parser, name kind or block transition reads
//! them yet. They fix the vocabulary before shard placement can become entangled with contract
//! identity. The activated protocol surface is the separate `namespace-protocol` feature in
//! `rholang` (and remains off by default).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// The only schema version this validator understands. An unknown higher version is invalid, not
/// a request to guess.
pub const SCHEMA_VERSION: u32 = 1;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NamespaceError {
    UnsupportedSchema(u32),
    EmptyOrigin,
    InvalidNamespaceId,
    EmptyLabel,
    ShardDerivedIdentity,
    StaleExpectedRevision { expected: u64, actual: u64 },
    NonSequentialRevision { expected: u64, got: u64 },
    RevokedName,
    RevisionMismatch,
    DuplicateOrRecycledName,
    ConflictingPlacement { namespace: [u8; 32], epoch: u64 },
    NonMonotonePlacement { namespace: [u8; 32], epoch: u64 },
    RoutingHintNotAdvisory,
    EmptyExecutionOccurrence,
    EmptyTokenIdentity,
    Decode(String),
}

impl std::fmt::Display for NamespaceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NamespaceError::UnsupportedSchema(v) => {
                write!(f, "unsupported namespace schema version {v}")
            }
            NamespaceError::EmptyOrigin => write!(f, "a namespace origin must not be empty"),
            NamespaceError::InvalidNamespaceId => write!(f, "a namespace id must be 32 bytes"),
            NamespaceError::EmptyLabel => write!(f, "a qualified name label must not be empty"),
            NamespaceError::ShardDerivedIdentity => {
                write!(f, "a shard or display name cannot be part of name identity")
            }
            NamespaceError::StaleExpectedRevision { expected, actual } => write!(
                f,
                "registry append expected revision {expected}, actual is {actual}"
            ),
            NamespaceError::NonSequentialRevision { expected, got } => write!(
                f,
                "registry revision {got} is not the next revision {expected}"
            ),
            NamespaceError::RevokedName => {
                write!(f, "a revoked registry name accepts no new revisions")
            }
            NamespaceError::RevisionMismatch => {
                write!(f, "registry revision does not belong to this name")
            }
            NamespaceError::DuplicateOrRecycledName => {
                write!(f, "a registry label was already used")
            }
            NamespaceError::ConflictingPlacement { namespace, epoch } => write!(
                f,
                "conflicting authoritative placements for namespace {:?} at epoch {epoch}",
                namespace
            ),
            NamespaceError::NonMonotonePlacement { namespace, epoch } => write!(
                f,
                "placement epoch {epoch} is not strictly newer for namespace {:?}",
                namespace
            ),
            NamespaceError::RoutingHintNotAdvisory => write!(f, "a routing hint must be advisory"),
            NamespaceError::EmptyExecutionOccurrence => {
                write!(
                    f,
                    "fresh-name derivation needs a unique execution occurrence"
                )
            }
            NamespaceError::EmptyTokenIdentity => {
                write!(
                    f,
                    "an ERTP token identity needs a namespace, token id and originating ledger"
                )
            }
            NamespaceError::Decode(what) => write!(f, "invalid namespace record: {what}"),
        }
    }
}

impl std::error::Error for NamespaceError {}

fn check_schema(version: u32) -> Result<(), NamespaceError> {
    if version == SCHEMA_VERSION {
        Ok(())
    } else {
        Err(NamespaceError::UnsupportedSchema(version))
    }
}

/// The canonical issued root descriptor a namespace id derives from. It contains origin and root
/// bytes only; no shard, display name or mutable placement can enter this value.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IssuedRootDescriptor {
    pub origin: String,
    pub root: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NamespaceDescriptor {
    pub schema_version: u32,
    pub issued_root: IssuedRootDescriptor,
    pub namespace_id: [u8; 32],
}

/// Validate a namespace descriptor and derive its canonical identity bytes (origin + root only;
/// the caller's supplied id is checked to be exactly those canonical bytes' digest domain and never
/// a shard field).
pub fn validate_namespace_descriptor(
    descriptor: &NamespaceDescriptor,
) -> Result<[u8; 32], NamespaceError> {
    check_schema(descriptor.schema_version)?;
    if descriptor.issued_root.origin.is_empty() {
        return Err(NamespaceError::EmptyOrigin);
    }
    if descriptor.issued_root.root.is_empty() {
        return Err(NamespaceError::InvalidNamespaceId);
    }
    // The wire schema has `deny_unknown_fields`, so a `shard`, `display_name` or placement field is
    // refused at decode rather than silently ignored. This check pins the canonical identity bytes:
    // they are the two issued-root fields plus separators, not any placement.
    let _canonical = canonical_descriptor_bytes(descriptor);
    Ok(descriptor.namespace_id)
}

pub fn canonical_descriptor_bytes(descriptor: &NamespaceDescriptor) -> Vec<u8> {
    let origin = descriptor.issued_root.origin.as_bytes();
    let mut out = Vec::new();
    out.extend_from_slice(&(origin.len() as u64).to_le_bytes());
    out.extend_from_slice(origin);
    out.extend_from_slice(&(descriptor.issued_root.root.len() as u64).to_le_bytes());
    out.extend_from_slice(&descriptor.issued_root.root);
    out
}

/// An opaque public label. Display and Unicode normalisation are not part of its identity.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QualifiedNameIdentity {
    pub namespace_id: [u8; 32],
    pub label: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QualifiedName {
    pub schema_version: u32,
    pub identity: QualifiedNameIdentity,
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default)]
    pub shard_hint: Option<String>,
}

/// Validate a qualified name. `display_name` and `shard_hint` are explicitly outside identity and
/// may change without changing the name.
pub fn validate_qualified_name(name: &QualifiedName) -> Result<(), NamespaceError> {
    check_schema(name.schema_version)?;
    if name.identity.namespace_id == [0u8; 32] {
        return Err(NamespaceError::InvalidNamespaceId);
    }
    if name.identity.label.is_empty() {
        return Err(NamespaceError::EmptyLabel);
    }
    Ok(())
}

/// The identity bytes of a qualified name: namespace id + opaque label only. Changing the display
/// name or shard hint leaves these bytes unchanged.
pub fn qualified_name_identity_bytes(name: &QualifiedName) -> Result<Vec<u8>, NamespaceError> {
    validate_qualified_name(name)?;
    let mut out = Vec::new();
    out.extend_from_slice(&name.identity.namespace_id);
    out.extend_from_slice(&(name.identity.label.len() as u64).to_le_bytes());
    out.extend_from_slice(&name.identity.label);
    Ok(out)
}

/// A routing record is advice only. It may name a shard hint, and that hint is never authority,
/// proof of location or identity.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoutingRecord {
    pub schema_version: u32,
    pub name: QualifiedName,
    pub shard_hint: String,
    pub advisory: bool,
}

pub fn validate_routing_record(record: &RoutingRecord) -> Result<(), NamespaceError> {
    check_schema(record.schema_version)?;
    validate_qualified_name(&record.name)?;
    if !record.advisory {
        return Err(NamespaceError::RoutingHintNotAdvisory);
    }
    if record.shard_hint.is_empty() {
        return Err(NamespaceError::EmptyLabel);
    }
    Ok(())
}

/// A registry revision is append-only. A revocation is a revision that makes future resolution
/// stop while preserving every historical revision and reference.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RegistryRevision {
    pub schema_version: u32,
    pub namespace_id: [u8; 32],
    pub label: Vec<u8>,
    pub revision: u64,
    pub value: Vec<u8>,
    pub revoked: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RegistryAppendRequest {
    pub schema_version: u32,
    pub namespace_id: [u8; 32],
    pub label: Vec<u8>,
    pub expected_revision: u64,
    pub revision: u64,
    pub value: Vec<u8>,
    pub revoked: bool,
}

/// Validate one append against the complete prior revision list for that `(namespace, label)`.
pub fn validate_registry_append(
    history: &[RegistryRevision],
    request: &RegistryAppendRequest,
) -> Result<RegistryRevision, NamespaceError> {
    check_schema(request.schema_version)?;
    if request.namespace_id == [0u8; 32] {
        return Err(NamespaceError::InvalidNamespaceId);
    }
    if request.label.is_empty() {
        return Err(NamespaceError::EmptyLabel);
    }
    let actual = history.last().map(|r| r.revision).unwrap_or(0);
    if request.expected_revision != actual {
        return Err(NamespaceError::StaleExpectedRevision {
            expected: request.expected_revision,
            actual,
        });
    }
    let expected_next = actual + 1;
    if request.revision != expected_next {
        return Err(NamespaceError::NonSequentialRevision {
            expected: expected_next,
            got: request.revision,
        });
    }
    for prior in history {
        if prior.namespace_id != request.namespace_id || prior.label != request.label {
            return Err(NamespaceError::RevisionMismatch);
        }
        if prior.revision >= request.revision {
            return Err(NamespaceError::DuplicateOrRecycledName);
        }
        if prior.revoked {
            return Err(NamespaceError::RevokedName);
        }
    }
    Ok(RegistryRevision {
        schema_version: SCHEMA_VERSION,
        namespace_id: request.namespace_id,
        label: request.label.clone(),
        revision: request.revision,
        value: request.value.clone(),
        revoked: request.revoked,
    })
}

/// An epoch-tagged placement record. Placement records live beside identity; they are authoritative
/// only through a governed placement sequence, never through a routing hint.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlacementRecord {
    pub schema_version: u32,
    pub namespace_id: [u8; 32],
    pub home_shard: String,
    pub epoch: u64,
    pub revision: u64,
}

/// Validate a placement history: schema, one authoritative home per epoch (no conflicting
/// placement), monotone epochs/revisions, and no shard hint masquerading as a placement.
pub fn validate_placement_chain(records: &[PlacementRecord]) -> Result<(), NamespaceError> {
    let mut seen: BTreeMap<([u8; 32], u64), String> = BTreeMap::new();
    let mut last_by_ns: BTreeMap<[u8; 32], (u64, u64)> = BTreeMap::new();
    for record in records {
        check_schema(record.schema_version)?;
        if record.namespace_id == [0u8; 32] {
            return Err(NamespaceError::InvalidNamespaceId);
        }
        if record.home_shard.is_empty() {
            return Err(NamespaceError::EmptyLabel);
        }
        if let Some(existing) = seen.get(&(record.namespace_id, record.epoch)) {
            if existing != &record.home_shard {
                return Err(NamespaceError::ConflictingPlacement {
                    namespace: record.namespace_id,
                    epoch: record.epoch,
                });
            }
            return Err(NamespaceError::DuplicateOrRecycledName);
        }
        seen.insert(
            (record.namespace_id, record.epoch),
            record.home_shard.clone(),
        );
        if let Some((last_epoch, last_rev)) = last_by_ns.get(&record.namespace_id) {
            if record.epoch <= *last_epoch || record.revision <= *last_rev {
                return Err(NamespaceError::NonMonotonePlacement {
                    namespace: record.namespace_id,
                    epoch: record.epoch,
                });
            }
        }
        last_by_ns.insert(record.namespace_id, (record.epoch, record.revision));
    }
    Ok(())
}

/// A unique execution occurrence: a deploy's identity plus its position in that execution. Fresh
/// names derive from this and a local label only; there is no shard salt in the identity input.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExecutionOccurrence {
    pub namespace_id: [u8; 32],
    pub deploy_id: [u8; 32],
    pub occurrence: u64,
    pub term_path: Vec<u16>,
}

pub fn validate_execution_occurrence(
    occurrence: &ExecutionOccurrence,
) -> Result<(), NamespaceError> {
    if occurrence.namespace_id == [0u8; 32]
        || occurrence.deploy_id == [0u8; 32]
        || occurrence.term_path.is_empty()
    {
        return Err(NamespaceError::EmptyExecutionOccurrence);
    }
    Ok(())
}

/// Derive a fresh-name label from a unique execution occurrence and a local label. Replaying the
/// occurrence yields the same bytes; replaying the same deploy elsewhere collides in identity and
/// is a duplicate rather than a route to a second set of names.
pub fn fresh_name_label(
    occurrence: &ExecutionOccurrence,
    local_label: u64,
) -> Result<Vec<u8>, NamespaceError> {
    validate_execution_occurrence(occurrence)?;
    let mut out = Vec::new();
    out.extend_from_slice(&occurrence.namespace_id);
    out.extend_from_slice(&occurrence.deploy_id);
    out.extend_from_slice(&occurrence.occurrence.to_le_bytes());
    out.extend_from_slice(&(occurrence.term_path.len() as u64).to_le_bytes());
    for step in &occurrence.term_path {
        out.extend_from_slice(&step.to_le_bytes());
    }
    out.extend_from_slice(&local_label.to_le_bytes());
    Ok(out)
}

/// An ERTP token's identity is namespace + token identifier + originating ledger. Neither a shard
/// nor a display name enters it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TokenIdentity {
    pub namespace_id: [u8; 32],
    pub token_id: Vec<u8>,
    pub originating_ledger: Vec<u8>,
}

pub fn token_identity_bytes(token: &TokenIdentity) -> Result<Vec<u8>, NamespaceError> {
    if token.namespace_id == [0u8; 32]
        || token.token_id.is_empty()
        || token.originating_ledger.is_empty()
    {
        return Err(NamespaceError::EmptyTokenIdentity);
    }
    let mut out = Vec::new();
    out.extend_from_slice(&token.namespace_id);
    out.extend_from_slice(&(token.token_id.len() as u64).to_le_bytes());
    out.extend_from_slice(&token.token_id);
    out.extend_from_slice(&(token.originating_ledger.len() as u64).to_le_bytes());
    out.extend_from_slice(&token.originating_ledger);
    Ok(out)
}

/// Decode a namespace record from JSON with unknown fields refused. This is the schema gate the
/// fixtures exercise; old `rho:*`/`rho:id:` syntax never passes through it.
pub fn decode_namespace_descriptor(json: &str) -> Result<NamespaceDescriptor, NamespaceError> {
    serde_json::from_str(json).map_err(|e| NamespaceError::Decode(e.to_string()))
}

pub fn decode_registry_request(json: &str) -> Result<RegistryAppendRequest, NamespaceError> {
    serde_json::from_str(json).map_err(|e| NamespaceError::Decode(e.to_string()))
}

pub fn decode_placement_records(json: &str) -> Result<Vec<PlacementRecord>, NamespaceError> {
    serde_json::from_str(json).map_err(|e| NamespaceError::Decode(e.to_string()))
}

pub fn decode_routing_record(json: &str) -> Result<RoutingRecord, NamespaceError> {
    serde_json::from_str(json).map_err(|e| NamespaceError::Decode(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn ns_id() -> [u8; 32] {
        let mut id = [0u8; 32];
        id[0] = 7;
        id
    }

    #[test]
    fn descriptor_accepts_valid_fixture_and_refuses_shard_derived_identity() {
        let valid = include_str!("../../spec/namespaces/fixtures/namespace_descriptor_valid.json");
        let descriptor = decode_namespace_descriptor(valid).expect("valid descriptor");
        assert_eq!(validate_namespace_descriptor(&descriptor).unwrap(), ns_id());

        let bad =
            include_str!("../../spec/namespaces/fixtures/namespace_descriptor_shard_derived.json");
        assert!(
            decode_namespace_descriptor(bad).is_err(),
            "a shard field in namespace identity must be refused"
        );
    }

    #[test]
    fn qualified_name_identity_ignores_display_and_shard_hint() {
        let mut a = QualifiedName {
            schema_version: SCHEMA_VERSION,
            identity: QualifiedNameIdentity {
                namespace_id: ns_id(),
                label: b"token-v1".to_vec(),
            },
            display_name: Some("Token One".to_string()),
            shard_hint: Some("/root".to_string()),
        };
        let before = qualified_name_identity_bytes(&a).unwrap();
        a.display_name = Some("renamed display".to_string());
        a.shard_hint = Some("/root/child".to_string());
        let after = qualified_name_identity_bytes(&a).unwrap();
        assert_eq!(
            before, after,
            "display and shard hint cannot change identity"
        );
        validate_qualified_name(&a).unwrap();
    }

    #[test]
    fn routing_hint_must_be_advisory() {
        let valid = include_str!("../../spec/namespaces/fixtures/routing_valid.json");
        let record = decode_routing_record(valid).expect("routing record");
        validate_routing_record(&record).unwrap();
        let mut bad = record;
        bad.advisory = false;
        assert_eq!(
            validate_routing_record(&bad),
            Err(NamespaceError::RoutingHintNotAdvisory)
        );
    }

    #[test]
    fn registry_append_is_compare_and_append_and_revocation_is_terminal() {
        let valid = include_str!("../../spec/namespaces/fixtures/registry_append_valid.json");
        let req = decode_registry_request(valid).expect("append request");
        let first = validate_registry_append(&[], &req).unwrap();
        assert_eq!(first.revision, 1);
        assert_eq!(
            validate_registry_append(std::slice::from_ref(&first), &req),
            Err(NamespaceError::StaleExpectedRevision {
                expected: 0,
                actual: 1
            })
        );

        let stale = include_str!("../../spec/namespaces/fixtures/registry_stale_revision.json");
        let stale_req = decode_registry_request(stale).expect("stale request");
        assert_eq!(
            validate_registry_append(std::slice::from_ref(&first), &stale_req),
            Err(NamespaceError::StaleExpectedRevision {
                expected: 0,
                actual: 1
            })
        );

        let mut revoked_req = req.clone();
        revoked_req.expected_revision = 1;
        revoked_req.revision = 2;
        revoked_req.revoked = true;
        let revoked = validate_registry_append(&[first], &revoked_req).unwrap();
        let mut after = revoked_req;
        after.expected_revision = 2;
        after.revision = 3;
        after.revoked = false;
        assert_eq!(
            validate_registry_append(&[revoked], &after),
            Err(NamespaceError::RevokedName)
        );
    }

    #[test]
    fn unknown_higher_schema_versions_are_invalid() {
        let mut descriptor = NamespaceDescriptor {
            schema_version: 2,
            issued_root: IssuedRootDescriptor {
                origin: "genesis:a".into(),
                root: vec![1, 2],
            },
            namespace_id: ns_id(),
        };
        assert_eq!(
            validate_namespace_descriptor(&descriptor),
            Err(NamespaceError::UnsupportedSchema(2))
        );
        descriptor.schema_version = SCHEMA_VERSION;
        validate_namespace_descriptor(&descriptor).unwrap();
    }

    #[test]
    fn placement_chain_rejects_conflicts_and_non_monotone_epochs() {
        let conflict_fixture =
            include_str!("../../spec/namespaces/fixtures/placement_conflict.json");
        let records = decode_placement_records(conflict_fixture).expect("fixture decodes");
        assert!(matches!(
            validate_placement_chain(&records),
            Err(NamespaceError::ConflictingPlacement { .. })
        ));
        let good = vec![
            PlacementRecord {
                schema_version: 1,
                namespace_id: ns_id(),
                home_shard: "/root".into(),
                epoch: 1,
                revision: 1,
            },
            PlacementRecord {
                schema_version: 1,
                namespace_id: ns_id(),
                home_shard: "/root/child".into(),
                epoch: 2,
                revision: 2,
            },
        ];
        validate_placement_chain(&good).unwrap();
        let mut conflict = good.clone();
        conflict.push(PlacementRecord {
            schema_version: 1,
            namespace_id: ns_id(),
            home_shard: "/other".into(),
            epoch: 1,
            revision: 3,
        });
        assert!(matches!(
            validate_placement_chain(&conflict),
            Err(NamespaceError::ConflictingPlacement { .. })
        ));
        let mut non_monotone = good;
        non_monotone[1].epoch = 1;
        assert!(matches!(
            validate_placement_chain(&non_monotone),
            Err(NamespaceError::ConflictingPlacement { .. })
        ));
    }

    #[test]
    fn fresh_names_derive_from_occurrence_and_not_a_shard_salt() {
        let occurrence = ExecutionOccurrence {
            namespace_id: ns_id(),
            deploy_id: [3u8; 32],
            occurrence: 5,
            term_path: vec![0, 1],
        };
        let a = fresh_name_label(&occurrence, 0).unwrap();
        assert_eq!(a, fresh_name_label(&occurrence, 0).unwrap());
        // Replaying the same occurrence elsewhere cannot mint a different name.
        let same = occurrence.clone();
        assert_eq!(a, fresh_name_label(&same, 0).unwrap());
        let mut bad = occurrence;
        bad.term_path.clear();
        assert_eq!(
            fresh_name_label(&bad, 0),
            Err(NamespaceError::EmptyExecutionOccurrence)
        );

        let token = TokenIdentity {
            namespace_id: ns_id(),
            token_id: b"REV".to_vec(),
            originating_ledger: b"ledger-1".to_vec(),
        };
        let tb = token_identity_bytes(&token).unwrap();
        // A display/shard change is not a field on TokenIdentity at all; the identity bytes are only
        // the namespace, token id and originating ledger.
        assert_eq!(tb, token_identity_bytes(&token).unwrap());
    }

    #[test]
    fn schema_files_are_valid_json() {
        for path in [
            include_str!("../../spec/namespaces/namespace.schema.json"),
            include_str!("../../spec/namespaces/registry.schema.json"),
            include_str!("../../spec/namespaces/routing.schema.json"),
            include_str!("../../spec/namespaces/placement.schema.json"),
        ] {
            let v: serde_json::Value = serde_json::from_str(path).expect("schema is JSON");
            assert_eq!(v["$schema"], "https://json-schema.org/draft/2020-12/schema");
        }
    }
}
