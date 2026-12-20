//! Activated namespace protocol operation (separate, opt-in feature).
//!
//! This module is the stage-7 surface described by
//! `docs/src/contributor/decision-record-namespace-identity.md`. It is compiled only with the
//! `namespace-protocol` cargo feature and is deliberately **not** wired into the parser, name
//! resolution, system processes or consensus path. With the feature off, existing `rho:*` and
//! `rho:id:` names and all historical blocks follow the old path unchanged.
//!
//! The operation is a new name kind plus an append-only registry and governed epoch-tagged
//! placement. Unknown higher schema versions are invalid. Live namespace moves and dynamic shard
//! creation/retirement still need a handover rule and are intentionally out of scope here.

use std::collections::BTreeMap;

use rchain_shared::namespace::{
    validate_namespace_descriptor, validate_placement_chain, validate_registry_append,
    NamespaceDescriptor, NamespaceError, PlacementRecord, QualifiedNameIdentity,
    RegistryAppendRequest, RegistryRevision, SCHEMA_VERSION,
};

/// The name kind a reference uses. `LegacyRho` keeps `rho:*`/`rho:id:` on the old path; the
/// activated kind carries a namespace identity and an opaque local label. Shard placement is not a
/// field of either identity.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NameKind {
    LegacyRho,
    Namespace {
        schema_version: u32,
        identity: QualifiedNameIdentity,
    },
}

/// The activation schedule. `introduced_in = None` means the protocol operation is not active,
/// matching the join-cleanup schedule's discipline: no silent consensus change.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct NamespaceProtocolSchedule {
    pub introduced_in: Option<u64>,
}

impl NamespaceProtocolSchedule {
    pub fn active_at(self, height: u64) -> bool {
        self.introduced_in.is_some_and(|version| height >= version)
    }
}

/// A protocol operation over the new namespace state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NamespaceOperation {
    /// Register a namespace from its canonical issued-root descriptor.
    RegisterNamespace(NamespaceDescriptor),
    /// Append an epoch-tagged placement record for an already registered namespace.
    SetPlacement(PlacementRecord),
    /// Compare-and-append a registry revision.
    AppendRegistry(RegistryAppendRequest),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProtocolError {
    Inactive,
    Namespace(NamespaceError),
    UnknownNamespace([u8; 32]),
    ConflictingDescriptor([u8; 32]),
}

impl From<NamespaceError> for ProtocolError {
    fn from(error: NamespaceError) -> Self {
        ProtocolError::Namespace(error)
    }
}

impl std::fmt::Display for ProtocolError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ProtocolError::Inactive => write!(f, "namespace protocol is not active at this height"),
            ProtocolError::Namespace(e) => write!(f, "{e}"),
            ProtocolError::UnknownNamespace(id) => write!(f, "namespace {id:?} is not registered"),
            ProtocolError::ConflictingDescriptor(id) => {
                write!(
                    f,
                    "namespace {id:?} is already registered with a different descriptor"
                )
            }
        }
    }
}

impl std::error::Error for ProtocolError {}

/// The activated in-memory operation state. Historical names and blocks never enter this table:
/// they stay on the old lookup path.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NamespaceProtocolState {
    descriptors: BTreeMap<[u8; 32], NamespaceDescriptor>,
    placements: BTreeMap<[u8; 32], Vec<PlacementRecord>>,
    registry: BTreeMap<([u8; 32], Vec<u8>), Vec<RegistryRevision>>,
}

impl NamespaceProtocolState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn descriptors(&self) -> &BTreeMap<[u8; 32], NamespaceDescriptor> {
        &self.descriptors
    }

    pub fn placements(&self, namespace: &[u8; 32]) -> Option<&[PlacementRecord]> {
        self.placements.get(namespace).map(Vec::as_slice)
    }

    pub fn registry_history(
        &self,
        namespace: &[u8; 32],
        label: &[u8],
    ) -> Option<&[RegistryRevision]> {
        self.registry
            .get(&(*namespace, label.to_vec()))
            .map(Vec::as_slice)
    }

    /// Apply one operation at `height`. The schedule gate is checked before any state mutation.
    pub fn apply_at(
        &mut self,
        schedule: NamespaceProtocolSchedule,
        height: u64,
        operation: NamespaceOperation,
    ) -> Result<(), ProtocolError> {
        if !schedule.active_at(height) {
            return Err(ProtocolError::Inactive);
        }
        match operation {
            NamespaceOperation::RegisterNamespace(descriptor) => {
                if descriptor.schema_version != SCHEMA_VERSION {
                    return Err(ProtocolError::Namespace(NamespaceError::UnsupportedSchema(
                        descriptor.schema_version,
                    )));
                }
                let id = validate_namespace_descriptor(&descriptor)?;
                if let Some(existing) = self.descriptors.get(&id) {
                    if existing != &descriptor {
                        return Err(ProtocolError::ConflictingDescriptor(id));
                    }
                    return Ok(());
                }
                self.descriptors.insert(id, descriptor);
                Ok(())
            }
            NamespaceOperation::SetPlacement(record) => {
                if record.schema_version != SCHEMA_VERSION {
                    return Err(ProtocolError::Namespace(NamespaceError::UnsupportedSchema(
                        record.schema_version,
                    )));
                }
                if !self.descriptors.contains_key(&record.namespace_id) {
                    return Err(ProtocolError::UnknownNamespace(record.namespace_id));
                }
                let mut history = self
                    .placements
                    .get(&record.namespace_id)
                    .cloned()
                    .unwrap_or_default();
                history.push(record.clone());
                validate_placement_chain(&history)?;
                self.placements.insert(record.namespace_id, history);
                Ok(())
            }
            NamespaceOperation::AppendRegistry(request) => {
                if request.schema_version != SCHEMA_VERSION {
                    return Err(ProtocolError::Namespace(NamespaceError::UnsupportedSchema(
                        request.schema_version,
                    )));
                }
                if !self.descriptors.contains_key(&request.namespace_id) {
                    return Err(ProtocolError::UnknownNamespace(request.namespace_id));
                }
                let key = (request.namespace_id, request.label.clone());
                let history = self.registry.get(&key).cloned().unwrap_or_default();
                let revision = validate_registry_append(&history, &request)?;
                self.registry.entry(key).or_default().push(revision);
                Ok(())
            }
        }
    }

    /// Look up a registry name. The revision is resolved from the given revision, never from a
    /// shard hint; a revoked latest revision stops future resolution.
    pub fn resolve_registry(
        &self,
        namespace: &[u8; 32],
        label: &[u8],
        at_revision: u64,
    ) -> Option<&RegistryRevision> {
        self.registry
            .get(&(*namespace, label.to_vec()))
            .and_then(|history| history.iter().find(|r| r.revision == at_revision))
    }
}

/// The activated name kind predicate. Legacy names never use the new registry or placement tables.
pub fn is_legacy_name(kind: &NameKind) -> bool {
    matches!(kind, NameKind::LegacyRho)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rchain_shared::namespace::{
        IssuedRootDescriptor, NamespaceError, QualifiedNameIdentity, RegistryAppendRequest,
    };

    fn ns_id() -> [u8; 32] {
        let mut id = [0u8; 32];
        id[0] = 9;
        id
    }

    fn descriptor() -> NamespaceDescriptor {
        NamespaceDescriptor {
            schema_version: 1,
            issued_root: IssuedRootDescriptor {
                origin: "genesis:activated-test".into(),
                root: vec![4, 5, 6],
            },
            namespace_id: ns_id(),
        }
    }

    #[test]
    fn inactive_schedule_refuses_every_operation_and_leaves_state_untouched() {
        let mut state = NamespaceProtocolState::new();
        let schedule = NamespaceProtocolSchedule {
            introduced_in: None,
        };
        assert_eq!(
            state.apply_at(
                schedule,
                10,
                NamespaceOperation::RegisterNamespace(descriptor())
            ),
            Err(ProtocolError::Inactive)
        );
        assert!(state.descriptors().is_empty());
    }

    #[test]
    fn active_registry_is_compare_and_append_and_placement_is_epoch_tagged() {
        let mut state = NamespaceProtocolState::new();
        let schedule = NamespaceProtocolSchedule {
            introduced_in: Some(5),
        };
        state
            .apply_at(
                schedule,
                5,
                NamespaceOperation::RegisterNamespace(descriptor()),
            )
            .unwrap();
        let first = RegistryAppendRequest {
            schema_version: 1,
            namespace_id: ns_id(),
            label: b"token".to_vec(),
            expected_revision: 0,
            revision: 1,
            value: vec![1],
            revoked: false,
        };
        state
            .apply_at(
                schedule,
                6,
                NamespaceOperation::AppendRegistry(first.clone()),
            )
            .unwrap();
        assert_eq!(state.registry_history(&ns_id(), b"token").unwrap().len(), 1);

        // Stale compare-and-append is refused and appends nothing.
        let mut second = first.clone();
        second.revision = 2;
        assert!(matches!(
            state.apply_at(schedule, 7, NamespaceOperation::AppendRegistry(second)),
            Err(ProtocolError::Namespace(
                NamespaceError::StaleExpectedRevision { .. }
            ))
        ));
        assert_eq!(state.registry_history(&ns_id(), b"token").unwrap().len(), 1);

        let placement = PlacementRecord {
            schema_version: 1,
            namespace_id: ns_id(),
            home_shard: "/root".into(),
            epoch: 1,
            revision: 1,
        };
        state
            .apply_at(schedule, 7, NamespaceOperation::SetPlacement(placement))
            .unwrap();
        assert_eq!(state.placements(&ns_id()).unwrap().len(), 1);
    }

    #[test]
    fn unknown_higher_version_is_invalid_and_old_name_kind_stays_legacy() {
        let mut state = NamespaceProtocolState::new();
        let schedule = NamespaceProtocolSchedule {
            introduced_in: Some(1),
        };
        let mut future = descriptor();
        future.schema_version = 2;
        assert!(matches!(
            state.apply_at(schedule, 1, NamespaceOperation::RegisterNamespace(future)),
            Err(ProtocolError::Namespace(NamespaceError::UnsupportedSchema(
                2
            )))
        ));
        let legacy = NameKind::LegacyRho;
        assert!(is_legacy_name(&legacy));
        let ns = NameKind::Namespace {
            schema_version: 1,
            identity: QualifiedNameIdentity {
                namespace_id: ns_id(),
                label: b"name".to_vec(),
            },
        };
        assert!(!is_legacy_name(&ns));
    }
}
