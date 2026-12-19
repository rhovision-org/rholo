//! **The node diagnostics contract** — `/health` v4, its key set, and the readiness vocabulary.
//!
//! Why this module exists. The node's self-diagnostics grew field by field: `pipelineFaults` here,
//! `finalityStallEpisodes` there, and the operator surface learned a different subset. Nothing
//! stated the standard, so a field could be renamed, dropped, or published on one listener and not
//! the other without a test noticing — the class the failure record is full of (a joining node that
//! reports `Running`, an 80%-stake wedge with no field saying so, a stall counter that fired on a
//! healthy chain). This module is the standard's machine side:
//!
//! - [`DIAG_VERSION`] — the schema version, bumped only additively-or-with-a-register-row.
//! - [`PUBLIC_HEALTH_KEYS`] — the **exact** key set of `GET /health`. The route's own test compares
//!   the served JSON against this list, so adding or removing a field without updating the contract
//!   fails the build rather than drifting in the docs.
//! - [`OPERATOR_GATE_KEYS`] — the process gates an operator surface must carry beside the public
//!   ones. They used to exist only on `/health`; an operator reading the admin surface could not see
//!   the outstanding pipeline fault that withheld readiness.
//! - [`ready_reasons`] — a **closed** reason vocabulary for `ready = false`. A boolean is a verdict
//!   with no cause; a probe that can only say "not ready" sends its reader to the logs.
//!
//! What this contract is not. It does not change behaviour and it is not a second copy of the
//! values: the route assembles the values, this module names the set and the vocabulary. The rules
//! the names follow are in `docs/src/spec/node-diagnostics.md` §2; the fields this standard still
//! owes (the gaps the review found) are in §5 and are counted there rather than implied.

/// **The schema version of `GET /health`.** v1 was the unversioned body; v2 adds `diagVersion`,
/// `readyReasons`, `finalizedHeight` and `finalizedLag`; v3 adds `finalityGate`, the gate's current
/// support/quorum/partition numbers and the not-full/missing counts, so a stall is attributable on
/// the first refusal rather than after the sustained-stall threshold. Every change is additive: a v1
/// reader sees the fields it knew, with their old names and types.
/// v4 adds the primary shard's fringe-refusal observation and its readiness reason.
pub const DIAG_VERSION: u32 = 4;

/// **The process's own identity**, stable within a process and different after a restart.
///
/// Every counter on the surface says "since process start"; this is the field that lets a reader
/// tie a sample to the process that produced it, instead of inferring an epoch from prose. It is
/// not a security token and is not authenticated — it exists for correlation.
pub fn boot_id() -> &'static str {
    static ID: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    ID.get_or_init(|| {
        format!(
            "{}-{}",
            std::process::id(),
            rchain_shared::time::current_millis()
        )
    })
}

/// **The exact key set of `GET /health`.** Kept sorted so the comparison in the route's test has no
/// ordering to argue about.
pub const PUBLIC_HEALTH_KEYS: &[&str] = &[
    "acceptsDeploys",
    "blockPipeline",
    "bootId",
    // **The catch-up coordinate** (Law 121, RC-4): `{supported}` while the shard is catching up,
    // null otherwise. A joined node that is behind reads `catching-up` with this coordinate instead
    // of `running`/ready.
    "catchUp",
    // **Ancestry deferrals** (Law 116's deferral arm, RC-4 item C): blocks held because a
    // justification is not yet validated. An obligation to fetch, not a fault or a verdict.
    "deferredBlocks",
    "degraded",
    "diagVersion",
    // The gate's current numbers and reason (immediate, unlike the sustained-stall boolean below).
    // Counts only on the public route; identities are on the operator surface and the trace.
    "finalityGate",
    "finalityStallEpisodes",
    "finalityStalled",
    "finalizedHeight",
    "finalizedHeightError",
    "finalizedLag",
    "height",
    "lastBlockAgeMs",
    "lastDeferralReason",
    "lastFinalityAgeMs",
    "lastPeerAgeMs",
    "lastPipelineFault",
    "maxObservedHeight",
    "nodePhase",
    "ok",
    "orphanBodies",
    "orphanDetections",
    "phase",
    "pipelineFaults",
    "pipelineFaultsOutstanding",
    "pool",
    "primaryFringeMergeRefused",
    "proposalHaltReason",
    "proposalHalted",
    "ready",
    "readyReasons",
    // #485: the proposer's last counted self-validation refusal, object or null. A diagnosis, not a
    // readiness term; kept off the alarm vocabularies above.
    "selfValidationRefusal",
    "shardPhases",
];

/// **The shape of the `503` body.** When the status read fails, `/health` cannot assemble the
/// snapshot and answers `{ok:false, ready:false, phase:"unavailable", error}`. That is a **different
/// key set**, and it is the one deliberate exception to rule 1: the snapshot is the thing that could
/// not be produced. Declared here so a reader — and the checker — can tell the exception from drift.
/// Sorted.
pub const UNAVAILABLE_HEALTH_KEYS: &[&str] = &["error", "ok", "phase", "ready"];

/// **The process gates an operator surface must carry.** These are the fields that decide
/// `ready`; publishing them only on the public route made the admin route unable to explain a
/// readiness it could already see from `PublicStatus`. Sorted.
pub const OPERATOR_GATE_KEYS: &[&str] = &[
    "lastPipelineFault",
    "orphanBodies",
    "orphanDetections",
    "pipelineFaults",
    "pipelineFaultsOutstanding",
    "proposalHaltReason",
    "proposalHalted",
];

/// **The exact key set of `GET /api/v1/status/operator`.** The response is `PublicStatus` flattened
/// beside the operator half, so this is the union a C343-LIVE snapshot reads. The route's own test
/// serializes the fixture and compares the sorted keys here; a field added, renamed or dropped on
/// either half fails that test rather than drifting in the collector. Sorted.
pub const OPERATOR_STATUS_KEYS: &[&str] = &[
    "acceptsDeploys",
    "address",
    "adminHttp",
    "audit",
    "autopropose",
    "autoproposeHalt",
    "autoproposeTapSuppressed",
    "autoproposeTimerHaltEpisodes",
    "autoproposeTimerHalted",
    "checkpoint",
    "checkpointAge",
    "consecutiveSelfValidationFailures",
    "degraded",
    "devMode",
    "divergenceHalt",
    "equivocationEvidence",
    "finalityCountersDurable",
    "finalityStall",
    "finalityStallEpisodes",
    "finalityStalled",
    "gatewayTxn",
    "historyAvailability",
    "lastPipelineFault",
    "latestBlockNumber",
    "manualPropose",
    "minPhloPrice",
    "networkId",
    "nodes",
    "nonQuietMergeReports",
    "orphanBodies",
    "orphanDetections",
    "ownSequenceRecord",
    "peers",
    "pipelineFaults",
    "pipelineFaultsOutstanding",
    "poisonRecoveries",
    "poisonRecoveriesScope",
    "pool",
    "poolQuarantined",
    "proposalHaltReason",
    "proposalHalted",
    "proposeOnDeploy",
    "proposer",
    "resetMarker",
    "resources",
    "rspaceRoot",
    "selfValidationRefusal",
    "shardId",
    "shards",
    "staleSnapshotSelfEquivocations",
    "sync",
    "syncPhase",
    "tasksExited",
    "tasksExitedScope",
    "tasksPanicked",
    "tasksPanickedScope",
    "undeliveredSends",
    "undeliveredSendsScope",
    "unrestorableBlock",
    "unrestorableRecords",
    "version",
];

/// **Why the node is not ready — a closed vocabulary.** The order is the order in the readiness
/// conjunction, so a reader can map the list back to the route's expression. An empty list beside
/// `ready = true` is the only successful reading; an empty list beside `ready = false` is a defect
/// the test below the function forbids.
pub fn ready_reasons(
    all_shards_running: bool,
    pipeline_faults_outstanding: u64,
    proposal_isolated: bool,
    orphan_bodies: u64,
    fringe_proposal_refused: bool,
) -> Vec<&'static str> {
    let mut reasons = Vec::new();
    if !all_shards_running {
        reasons.push("shard_not_running");
    }
    if pipeline_faults_outstanding > 0 {
        reasons.push("pipeline_fault_outstanding");
    }
    if proposal_isolated {
        reasons.push("proposal_isolated");
    }
    if orphan_bodies > 0 {
        reasons.push("orphan_body");
    }
    if fringe_proposal_refused {
        reasons.push("fringe_merge_refused");
    }
    reasons
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_public_key_contract_is_sorted_and_unique() {
        let mut sorted = PUBLIC_HEALTH_KEYS.to_vec();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(
            sorted, PUBLIC_HEALTH_KEYS,
            "keep the contract sorted and deduplicated"
        );
    }

    #[test]
    fn the_operator_gate_contract_is_sorted_and_unique() {
        let mut sorted = OPERATOR_GATE_KEYS.to_vec();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(
            sorted, OPERATOR_GATE_KEYS,
            "keep the contract sorted and deduplicated"
        );
    }

    #[test]
    fn the_operator_status_contract_is_sorted_and_unique() {
        let mut sorted = OPERATOR_STATUS_KEYS.to_vec();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(
            sorted, OPERATOR_STATUS_KEYS,
            "keep the operator-status contract sorted and deduplicated"
        );
    }

    #[test]
    fn the_operator_status_contract_covers_the_gates_and_the_c343_fields() {
        for key in OPERATOR_GATE_KEYS {
            assert!(
                OPERATOR_STATUS_KEYS.contains(key),
                "{key} is an operator gate but not an operator-status field"
            );
        }
        for key in [
            "syncPhase",
            "sync",
            "resetMarker",
            "finalityStalled",
            "shards",
        ] {
            assert!(
                OPERATOR_STATUS_KEYS.contains(&key),
                "{key} is a C343-LIVE field but not an operator-status field"
            );
        }
    }

    #[test]
    fn every_operator_gate_is_also_a_public_health_key() {
        for key in OPERATOR_GATE_KEYS {
            assert!(
                PUBLIC_HEALTH_KEYS.contains(key),
                "{key} is an operator gate but not a /health field; the two surfaces disagree"
            );
        }
    }

    #[test]
    fn the_unavailable_contract_is_sorted_and_adds_only_the_error() {
        let mut sorted = UNAVAILABLE_HEALTH_KEYS.to_vec();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted, UNAVAILABLE_HEALTH_KEYS);
        // The 503 body keeps the three fields it can still assert and adds `error`; everything
        // else is absent because the snapshot could not be assembled.
        let extra: Vec<&&str> = UNAVAILABLE_HEALTH_KEYS
            .iter()
            .filter(|key| !PUBLIC_HEALTH_KEYS.contains(key))
            .collect();
        assert_eq!(extra, vec![&"error"]);
    }

    #[test]
    fn the_boot_id_is_stable_within_a_process() {
        assert!(!boot_id().is_empty());
        assert_eq!(
            boot_id(),
            boot_id(),
            "a sample must name one process consistently"
        );
    }

    #[test]
    fn ready_reasons_is_a_closed_vocabulary() {
        assert!(ready_reasons(true, 0, false, 0, false).is_empty());
        assert_eq!(
            ready_reasons(false, 2, true, 1, true),
            vec![
                "shard_not_running",
                "pipeline_fault_outstanding",
                "proposal_isolated",
                "orphan_body",
                "fringe_merge_refused"
            ]
        );
        // Every reason a false `ready` can carry is one of the registered codes.
        let all = ready_reasons(false, 1, true, 1, true);
        for reason in all {
            assert!(
                [
                    "shard_not_running",
                    "pipeline_fault_outstanding",
                    "proposal_isolated",
                    "orphan_body",
                    "fringe_merge_refused"
                ]
                .contains(&reason),
                "unregistered readiness reason {reason}"
            );
        }
    }

    #[test]
    fn a_not_ready_node_always_names_a_reason() {
        // Check all five inputs independently of the route's derivation from the reason list.
        for all_running in [false, true] {
            for faults in [0u64, 1] {
                for isolated in [false, true] {
                    for orphans in [0u64, 1] {
                        for refused in [false, true] {
                            let blocked =
                                !all_running || faults > 0 || isolated || orphans > 0 || refused;
                            let reasons =
                                ready_reasons(all_running, faults, isolated, orphans, refused);
                            assert_eq!(blocked, !reasons.is_empty());
                            assert_eq!(reasons.contains(&"fringe_merge_refused"), refused);
                        }
                    }
                }
            }
        }
    }
}
