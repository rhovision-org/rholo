//! Web API protobuf conversion functions (port of the conversion fns in `api/WebApi.scala`).

use rchain_casper::api::block_api::{
    Capabilities, DeployPoolStats, DivergenceHaltObservation, DurableStateSurfaces, FinalityHealth,
    ProposerHealth, SelfValidationRefusal, ShardHealthEntry, SyncHealth,
};
use rchain_casper::runtime_manager::CapturedReply;
use rchain_crypto::public_key::PublicKey;
use rchain_crypto::signatures::signatures_alg::from_algorithm;
use rchain_crypto::signatures::signed::Signed;
use rchain_models::ast::Par;
use rchain_models::casper::protocol::casper_message::{DeployData, SignedDeployData};
use rchain_models::casper::protocol::deploy_service::{
    DataWithBlockInfo, DeployExecStatus as CasperDeployExecStatus, LightBlockInfo, Status,
};
use rchain_shared::base16;

use super::dto::{
    DataAtNameResponse, DeployExecStatus as ApiDeployExecStatus, DeployPoolStatus, DeployRequest,
    DivergenceHaltDto, EquivocationEvidenceStatusDto, ExploratoryDeployResponse, FinalityHealthDto,
    GatewayTxnStatusDto, HaltStatusDto, NodeCapabilities, OperatorStatus,
    OwnSequenceRecordStatusDto, PipelineGates, PooledDeploy, ProposerHealthDto, PublicStatus,
    ResourceStatusDto, RhoDataResponse, RhoExprWithBlock, RspaceRootStatusDto,
    SelfValidationRefusalDto, ShardHealthDto, SignatureException, SyncStatus, VersionInfo,
};
use super::rho_expr::{expr_from_par, RhoExpr};
use crate::resources::admission::{effective_available_mb, threshold_mb};
use crate::resources::{AdmissionPolicy, ResourceSnapshot};

/// **The scope of a counter that is the process's own running total** (W-N10-02). A string on the wire
/// rather than a boolean, because it names *what* the number counts — a reader comparing it with the
/// shard-history counters beside it does not have to guess why one restarts at zero and the other does
/// not.
pub const SINCE_PROCESS_START: &str = "SinceProcessStart";

/// Map the proposer's last counted refusal (#485). The code is a closed vocabulary; the DTO owns
/// its own `String` because it is serialized.
fn to_self_validation_refusal_dto(
    refusal: Option<SelfValidationRefusal>,
) -> Option<SelfValidationRefusalDto> {
    refusal.map(|r| SelfValidationRefusalDto {
        code: r.code,
        block_number: r.block_number,
        seq_num: r.seq_num,
        at_unix_ms: r.at_unix_ms,
        initial_cost: r.initial_cost,
        replay_cost: r.replay_cost,
        deploy_ids: r.deploy_ids,
        deploy_count: r.deploy_count,
        attempts: r.attempts,
        excluded: r.excluded,
        state_hash_matched: r.state_hash_matched,
        replayed_state_hash: r.replayed_state_hash,
        refused_body_available: r.refused_body_available,
        refused_body_len: r.refused_body_len,
        reset_attempted: r.reset_attempted,
        reset_anchor: r.reset_anchor,
    })
}

/// Map a casper divergence-halt observation to its DTO (F-U26-02/F-U26-04, #658).
fn to_divergence_halt_dto(status: DivergenceHaltObservation) -> DivergenceHaltDto {
    match status {
        DivergenceHaltObservation::Clear => DivergenceHaltDto::Clear,
        DivergenceHaltObservation::Halted(status) => DivergenceHaltDto::Halted {
            at: status.at_ms,
            block: status.block,
            seq_num: status.seq_num,
            episodes: status.episodes,
            durable: status.durable,
        },
        DivergenceHaltObservation::Unreadable { reason } => {
            DivergenceHaltDto::Unreadable { reason }
        }
    }
}

/// Map the four durable-state surfaces (D26-02/13/14/15, F-U26-01, #658).
fn to_own_sequence_record_status(
    status: rchain_casper::api::block_api::OwnSequenceRecordStatus,
) -> OwnSequenceRecordStatusDto {
    OwnSequenceRecordStatusDto {
        record: status
            .record
            .map(|record| super::dto::OwnSequenceRecordDto {
                height: record.height,
                seq_num: record.seq_num,
                block: record.block,
            }),
        error: status.error,
    }
}

fn to_equivocation_evidence_status(
    status: rchain_casper::api::block_api::EquivocationEvidenceStatus,
) -> EquivocationEvidenceStatusDto {
    EquivocationEvidenceStatusDto {
        validators: status.validators,
        error: status.error,
    }
}

fn to_rspace_root_status(
    status: rchain_casper::api::block_api::RspaceRootStatus,
) -> RspaceRootStatusDto {
    RspaceRootStatusDto {
        root: status.root,
        error: status.error,
    }
}

fn to_gateway_txn_status(
    status: rchain_casper::api::block_api::GatewayTxnStatus,
) -> GatewayTxnStatusDto {
    GatewayTxnStatusDto {
        total: status.total,
        in_flight: status.in_flight,
        error: status.error,
    }
}

/// Map one casper [`ShardHealthEntry`] to its DTO (W-N10-04).
fn to_shard_health_dto(entry: &ShardHealthEntry) -> ShardHealthDto {
    ShardHealthDto {
        proposer: ProposerHealthDto {
            consecutive_self_validation_failures: entry
                .proposer
                .consecutive_self_validation_failures,
            self_validation_refusal: to_self_validation_refusal_dto(
                entry.proposer.self_validation_refusal.clone(),
            ),
            pool_quarantined: entry.proposer.pool_quarantined,
            self_replay_fault_halted: entry.proposer.self_replay_fault_halted,
            self_replay_fault_reason: entry.proposer.self_replay_fault_reason.clone(),
            key_equivocation_halted: entry.proposer.key_equivocation_halted,
            key_equivocation_reason: entry.proposer.key_equivocation_reason.clone(),
            divergence_halt: to_divergence_halt_dto(entry.proposer.divergence_halt.clone()),
            autopropose_timer_halted: entry.proposer.autopropose_timer_halted,
            autopropose_timer_halt_episodes: entry.proposer.autopropose_halt.episodes,
            autopropose_halt: HaltStatusDto {
                at: entry.proposer.autopropose_halt.at,
                durable: entry.proposer.autopropose_halt.durable,
            },
            autopropose_tap_suppressed: entry.proposer.autopropose_tap_suppressed,
            stale_snapshot_self_equivocations: entry.proposer.stale_snapshot_self_equivocations,
        },
        finality: FinalityHealthDto {
            stall_reason: entry.finality.stall_reason.clone(),
            stall_sustained: entry.finality.stall_sustained,
            stall_episodes: entry.finality.stall_episodes,
            non_quiet_merge_reports: entry.finality.non_quiet_merge_reports,
            unrestorable_records: entry.finality.unrestorable_records,
            unrestorable_block: entry.finality.unrestorable_block.clone(),
            counters_durable: entry.finality.counters_durable,
        },
    }
}

/// **The public half, and it takes no operator data — which is the point of the split** (W-N3-01).
///
/// There is no `health`, `finality`, `reset_marker` or reporter argument here. A field added to one of
/// those cannot appear on the public port because this function could not read it: the leak that a
/// single struct with two serializers invites is a *compile error* rather than a review miss.
pub fn to_public_status(
    status: &Status,
    caps: &Capabilities,
    resource: &ResourceSnapshot,
    pool: &DeployPoolStats,
) -> PublicStatus {
    PublicStatus {
        version: VersionInfo {
            api: status.version.api.clone(),
            node: status.version.node.clone(),
        },
        address: status.address.clone(),
        network_id: status.network_id.clone(),
        shard_id: status.shard_id.clone(),
        peers: status.peers,
        nodes: status.nodes,
        min_phlo_price: status.min_phlo_price,
        latest_block_number: status.latest_block_number,
        autopropose: caps.autopropose,
        propose_on_deploy: caps.propose_on_deploy,
        manual_propose: caps.manual_propose,
        dev_mode: caps.dev_mode,
        proposer: caps.proposer,
        degraded: resource.fallback.as_str().to_string(),
        // **The pool's capacity, not the advisory resource word** (Law 86a). A throttled node with a
        // free slot accepts; a node whose pool is full refuses with 429 until work drains or relays.
        accepts_deploys: pool.has_room(),
        pool: DeployPoolStatus {
            deploys: pool.deploys,
            bytes: pool.bytes,
            max_deploys: pool.max_deploys,
            max_bytes: pool.max_bytes,
        },
        history_availability: status.history_availability.clone(),
        checkpoint_age: status.checkpoint_age,
        sync_phase: status.sync_phase.clone(),
        checkpoint: status.checkpoint.clone(),
        audit: status.audit.clone(),
    }
}

/// The operator half, on top of the public core the caller already built.
#[allow(clippy::too_many_arguments)]
pub fn to_operator_status(
    core: PublicStatus,
    caps: &Capabilities,
    health: &ProposerHealth,
    finality: &FinalityHealth,
    // The process gates `/health` uses to decide `ready`; the operator surface must carry the
    // same seven values or it cannot explain a readiness it already publishes.
    gates: &PipelineGates,
    sync: Option<&SyncHealth>,
    // F-U12-02: the reset marker's own reading, threaded in like `sync` rather than fetched here, so a
    // caller that has no store still maps a status deterministically.
    reset_marker: Option<String>,
    poison_recoveries: u64,
    tasks_panicked: u64,
    tasks_exited: u64,
    undelivered_sends: u64,
    // **Every member shard's health** (W-N10-04), gathered by the caller from `health_by_shard`. Threaded
    // like `sync` rather than fetched here, so a caller that has no members maps a status deterministically.
    shards: Option<std::collections::BTreeMap<String, ShardHealthEntry>>,
    // **The four durable-state surfaces the U26 census owed** (D26-02/13/14/15, F-U26-01, #658).
    // Threaded like `sync` and `shards`: a caller with no stores maps a status deterministically.
    surfaces: &DurableStateSurfaces,
    resource: &ResourceSnapshot,
) -> OperatorStatus {
    OperatorStatus {
        core,
        admin_http: caps.admin_http,
        consecutive_self_validation_failures: health.consecutive_self_validation_failures,
        self_validation_refusal: to_self_validation_refusal_dto(
            health.self_validation_refusal.clone(),
        ),
        divergence_halt: to_divergence_halt_dto(health.divergence_halt.clone()),
        own_sequence_record: to_own_sequence_record_status(surfaces.own_sequence_record.clone()),
        equivocation_evidence: to_equivocation_evidence_status(
            surfaces.equivocation_evidence.clone(),
        ),
        rspace_root: to_rspace_root_status(surfaces.rspace_root.clone()),
        gateway_txn: to_gateway_txn_status(surfaces.gateway_txn.clone()),
        pool_quarantined: health.pool_quarantined,
        autopropose_timer_halted: health.autopropose_timer_halted,
        // The durable count, which is what the key always claimed to be (W-N10-01): it was an
        // in-memory count when this line was written, and a restart reset it.
        autopropose_timer_halt_episodes: health.autopropose_halt.episodes,
        autopropose_halt: HaltStatusDto {
            at: health.autopropose_halt.at,
            durable: health.autopropose_halt.durable,
        },
        autopropose_tap_suppressed: health.autopropose_tap_suppressed,
        stale_snapshot_self_equivocations: health.stale_snapshot_self_equivocations,
        pipeline_faults: gates.pipeline_faults,
        pipeline_faults_outstanding: gates.pipeline_faults_outstanding,
        last_pipeline_fault: gates.last_pipeline_fault.clone(),
        orphan_bodies: gates.orphan_bodies,
        orphan_detections: gates.orphan_detections,
        proposal_halted: gates.proposal_halted,
        proposal_halt_reason: gates.proposal_halt_reason.clone(),
        finality_stall: finality.stall_reason.clone(),
        finality_stalled: finality.stall_sustained,
        finality_stall_episodes: finality.stall_episodes,
        finality_counters_durable: finality.counters_durable,
        reset_marker,
        non_quiet_merge_reports: finality.non_quiet_merge_reports,
        // Law 69's other half: the sync task's own state, threaded in by the caller exactly as
        // `finality` is. **`None` travels as `null` rather than as a zeroed object** — a reader must be
        // able to tell "this node is not syncing" from "this node is syncing and its first attempt has
        // not failed yet", and only the absence of the object says the first.
        sync: sync.map(|s| SyncStatus {
            attempts: s.attempts,
            attempts_scope: SINCE_PROCESS_START.to_string(),
            last_failure: s.last_failure.clone(),
        }),
        poison_recoveries,
        poison_recoveries_scope: SINCE_PROCESS_START.to_string(),
        unrestorable_records: finality.unrestorable_records,
        unrestorable_block: finality.unrestorable_block.clone(),
        tasks_panicked,
        tasks_panicked_scope: SINCE_PROCESS_START.to_string(),
        tasks_exited,
        tasks_exited_scope: SINCE_PROCESS_START.to_string(),
        undelivered_sends,
        undelivered_sends_scope: SINCE_PROCESS_START.to_string(),
        shards: shards.map(|m| {
            m.iter()
                .map(|(k, v)| (k.clone(), to_shard_health_dto(v)))
                .collect()
        }),
        resources: {
            let available = effective_available_mb(resource);
            let critical = crate::resources::fallback::critical_floor_mb(resource);
            let throttle = crate::resources::fallback::throttle_floor_mb(resource);
            let recovery = crate::resources::fallback::recovery_floor_mb(resource);
            let cap = std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(1)
                .min(8);
            let total = rchain_casper::budget::permits_for(
                effective_available_mb(resource),
                threshold_mb(resource, &AdmissionPolicy::default()),
                rchain_casper::budget::DEFAULT_PER_EXECUTION_MB,
                cap,
            );
            let permits =
                rchain_casper::budget::split(total, rchain_casper::budget::DEFAULT_MAX_EXPLORE);
            ResourceStatusDto {
                state: resource.state.to_string(),
                fallback_state: resource.fallback.as_str().to_string(),
                fallback_reason: resource.fallback_reason.to_string(),
                fallback_since_ms: resource.fallback_since_ms,
                mem_available_mb: resource.mem_available_mb,
                mem_total_mb: resource.mem_total_mb,
                cgroup_version: resource.cgroup_version.to_string(),
                cgroup_limit_mb: resource.cgroup_limit_mb,
                cgroup_current_mb: resource.cgroup_current_mb,
                cgroup_oom_kills: resource.cgroup_oom_kills,
                cpu_quota: resource.cpu_quota,
                data_dir_free_mb: resource.data_dir_free_mb,
                rnode_processes: u64::try_from(resource.rnode_processes).unwrap_or(u64::MAX),
                sampled_at_ms: resource.sampled_at_ms,
                sample_age_ms: now_ms().saturating_sub(resource.sampled_at_ms),
                source: resource.source.clone(),
                execution_permits: permits.exec,
                explore_permits: permits.explore,
                rss_mb: resource.rss_mb,
                headroom_mb: available,
                critical_floor_mb: critical,
                throttle_floor_mb: throttle,
                recovery_floor_mb: recovery,
            }
        },
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

/// Map a casper `Capabilities` + the faucet availability flag to the app-facing `NodeCapabilities`.
pub fn to_node_capabilities(
    caps: &Capabilities,
    faucet: bool,
    faucet_remaining: i64,
    node_list: bool,
    history: super::dto::HistoryCapabilities,
) -> NodeCapabilities {
    NodeCapabilities {
        autopropose: caps.autopropose,
        propose_on_deploy: caps.propose_on_deploy,
        manual_propose: caps.manual_propose,
        admin_http: caps.admin_http,
        dev_mode: caps.dev_mode,
        proposer: caps.proposer,
        node_list,
        faucet,
        faucet_remaining,
        history,
    }
}

/// Map a pooled `SignedDeployData` to a `PooledDeploy` (an entry in the `/api/v1/deploys` response).
pub fn to_pooled_deploy(signed: &SignedDeployData) -> PooledDeploy {
    PooledDeploy {
        deploy_id: base16::encode(&signed.sig),
        signature: base16::encode(&signed.sig),
        sig_algorithm: signed.sig_algorithm.clone(),
        attachments: signed
            .data
            .attachments
            .iter()
            .map(|a| base16::encode(a))
            .collect(),
        timestamp: signed.data.timestamp,
        deployer: base16::encode(&signed.deployer),
        term: signed.data.term.clone(),
        phlo_price: signed.data.phlo_price,
        phlo_limit: signed.data.phlo_limit,
        valid_after_block_number: signed.data.valid_after_block_number,
        shard_id: signed.data.shard_id.clone(),
    }
}

/// Map a casper `DeployExecStatus` to the API `DeployExecStatus` (port of `toDeployExecStatus`).
pub fn to_deploy_exec_status(status: &CasperDeployExecStatus) -> Option<ApiDeployExecStatus> {
    match status {
        CasperDeployExecStatus::ProcessedWithSuccess {
            deploy_result,
            block,
        } => {
            let result: Vec<RhoExpr> = deploy_result.iter().filter_map(expr_from_par).collect();
            Some(ApiDeployExecStatus::ProcessedWithSuccess {
                deploy_result: result,
                block: block.clone(),
            })
        }
        CasperDeployExecStatus::ProcessedWithError {
            deploy_error,
            block,
        } => Some(ApiDeployExecStatus::ProcessedWithError {
            deploy_error: deploy_error.clone(),
            block: block.clone(),
        }),
        CasperDeployExecStatus::NotProcessed { status } => {
            Some(ApiDeployExecStatus::NotProcessed {
                status: status.clone(),
            })
        }
    }
}

/// Map post-block `Par`s plus a block to a `RhoDataResponse` (port of `toRhoDataResponse`).
pub fn to_rho_data_response(pars: &[Par], block: &LightBlockInfo) -> RhoDataResponse {
    RhoDataResponse {
        expr: pars.iter().filter_map(expr_from_par).collect(),
        block: block.clone(),
    }
}

/// Map an exploratory deploy's reply — its data *and* the channel it was read from — to an
/// `ExploratoryDeployResponse`. `to_rho_data_response` is for the endpoints where the *client* names
/// the channel (`/data-at-name-by-block-hash`), so no source is needed there.
pub fn to_exploratory_deploy_response(
    reply: &CapturedReply,
    block: &LightBlockInfo,
) -> ExploratoryDeployResponse {
    ExploratoryDeployResponse {
        expr: reply.data.iter().filter_map(expr_from_par).collect(),
        block: block.clone(),
        reply_source: reply.source.as_str().to_string(),
    }
}

/// Map post-block data plus a length to a `DataAtNameResponse` (port of `toDataAtNameResponse`).
pub fn to_data_at_name_response(dbs: &[DataWithBlockInfo], length: i32) -> DataAtNameResponse {
    let mut exprs_with_block = Vec::new();
    for data in dbs {
        let exprs: Vec<RhoExpr> = data
            .post_block_data
            .iter()
            .filter_map(expr_from_par)
            .collect();
        // Implements the semantic of Par with Unit: P | Nil ==> P.
        let expr = if let [single] = exprs.as_slice() {
            single.clone()
        } else {
            RhoExpr::ExprPar(exprs)
        };
        exprs_with_block.insert(
            0,
            RhoExprWithBlock {
                expr,
                block: data.block.clone(),
            },
        );
    }
    DataAtNameResponse {
        exprs: exprs_with_block,
        length,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resources::ResourceState;
    use rchain_casper::api::block_api::HaltStatus;
    use rchain_models::ast::Expr;
    use rchain_models::casper::protocol::deploy_service::{
        BondInfo, Status, VersionInfo as CasperVersionInfo,
    };

    /// **`degraded` follows the fallback word; `acceptsDeploys` follows the pool** (Law 86a).
    ///
    /// The two answer different questions. A throttled node with a free slot accepts work: memory
    /// pressure is an execution budget now, not an ingress verdict (issue #477). Only a pool at its
    /// count or byte bound makes `acceptsDeploys` false.
    #[test]
    fn degraded_is_advisory_and_accepts_deploys_is_pool_capacity() {
        let status = Status {
            version: CasperVersionInfo {
                api: "1".to_string(),
                node: "n".to_string(),
            },
            address: "a".to_string(),
            network_id: "root".to_string(),
            shard_id: "root".to_string(),
            genesis_hash: String::new(),
            peers: 0,
            nodes: 0,
            min_phlo_price: 0,
            latest_block_number: 0,
            history_availability: "available".to_string(),
            checkpoint_age: None,
            sync_phase: None,
            checkpoint: None,
            audit: None,
        };
        let caps = Capabilities {
            autopropose: false,
            propose_on_deploy: false,
            manual_propose: false,
            admin_http: false,
            dev_mode: false,
            proposer: false,
        };
        let roomy = DeployPoolStats {
            deploys: 1,
            max_deploys: 10,
            bytes: 10,
            max_bytes: 100,
        };
        let full = DeployPoolStats {
            deploys: 10,
            max_deploys: 10,
            bytes: 100,
            max_bytes: 100,
        };
        for (state, word) in [
            (ResourceState::Normal, "normal"),
            (ResourceState::Throttled, "throttled"),
            (ResourceState::Critical, "critical"),
            (ResourceState::Unavailable, "unavailable"),
        ] {
            let snapshot = ResourceSnapshot {
                fallback: state,
                ..ResourceSnapshot::default()
            };
            let public = to_public_status(&status, &caps, &snapshot, &roomy);
            assert_eq!(public.degraded, word);
            assert!(
                public.accepts_deploys,
                "{word} with a free pool must accept; memory is not an ingress verdict"
            );
        }
        let snap = ResourceSnapshot::default();
        let public = to_public_status(&status, &caps, &snap, &full);
        assert!(!public.accepts_deploys, "a full pool refuses");
    }

    fn light_block_info() -> LightBlockInfo {
        LightBlockInfo {
            version: 1,
            shard_id: "root".to_string(),
            block_hash: "h".to_string(),
            block_number: 1,
            sender: "s".to_string(),
            seq_num: 1,
            pre_state_hash: "pre".to_string(),
            post_state_hash: "post".to_string(),
            justifications: vec![],
            bonds: vec![BondInfo {
                validator: "v".to_string(),
                stake: 100,
            }],
            sig_algorithm: "secp256k1".to_string(),
            sig: "sig".to_string(),
            block_size: "0".to_string(),
            deploy_count: 0,
            rejected_deploys: vec![],
            timestamp: 0,
        }
    }

    fn par_int(n: i64) -> Par {
        Par {
            exprs: vec![Expr::GInt(n)],
            ..Default::default()
        }
    }

    #[test]
    fn to_api_status_maps_fields() {
        let status = Status {
            version: CasperVersionInfo {
                api: "1.0".to_string(),
                node: "2.0".to_string(),
            },
            address: "addr".to_string(),
            network_id: "testnet".to_string(),
            shard_id: "root".to_string(),
            genesis_hash: String::new(),
            peers: 1,
            nodes: 2,
            min_phlo_price: 3,
            latest_block_number: 4,
            history_availability: "available".to_string(),
            checkpoint_age: None,
            sync_phase: None,
            checkpoint: None,
            audit: None,
        };
        let caps = Capabilities {
            autopropose: true,
            propose_on_deploy: true,
            manual_propose: false,
            admin_http: true,
            dev_mode: true,
            proposer: false,
        };
        let health = ProposerHealth {
            consecutive_self_validation_failures: 3,
            divergence_halt: DivergenceHaltObservation::Clear,
            self_validation_refusal: Some(rchain_casper::api::block_api::SelfValidationRefusal {
                code: "justification-regression".to_string(),
                block_number: 3122,
                seq_num: 3122,
                at_unix_ms: 1_700_000_000_000,
                initial_cost: None,
                replay_cost: None,
                deploy_ids: Vec::new(),
                deploy_count: 0,
                attempts: 1,
                excluded: false,
                state_hash_matched: Some(false),
                replayed_state_hash: Some("deadbeef".to_string()),
                refused_body_available: true,
                refused_body_len: 4096,
                reset_attempted: true,
                reset_anchor: Some("ab".repeat(32)),
            }),
            pool_quarantined: 0,
            self_replay_fault_halted: false,
            self_replay_fault_reason: None,
            key_equivocation_halted: false,
            key_equivocation_reason: None,
            autopropose_timer_halted: true,
            autopropose_halt: HaltStatus {
                at: Some(1_700_000_000_000),
                episodes: 1,
                durable: true,
            },
            autopropose_tap_suppressed: 4,
            stale_snapshot_self_equivocations: 5,
        };
        let finality = FinalityHealth {
            stall_reason: Some(
                "a layer exists but its supporting stake is not a supermajority".to_string(),
            ),
            stall_sustained: true,
            stall_episodes: 7,
            non_quiet_merge_reports: 2,
            unrestorable_records: 1,
            unrestorable_block: Some("ab12 (seq 9)".to_string()),
            counters_durable: true,
        };
        // The sync reading is a parameter like `finality`, and the `None` arm is the ordinary one:
        // this process's sync task has returned.
        // **Two constructors, and which one a field lives on is the subject of the split** (W-N3-01):
        // `to_public_status` cannot see the health, the finality counters or the reporter counts, so a
        // field moved into the operator half by mistake is a compile error rather than a leak.
        let core = to_public_status(
            &status,
            &caps,
            &ResourceSnapshot::default(),
            &DeployPoolStats::default(),
        );
        let api = to_operator_status(
            core.clone(),
            &caps,
            &health,
            &finality,
            &PipelineGates::default(),
            None,
            None,
            11,
            2,
            40,
            7,
            None,
            &DurableStateSurfaces::default(),
            &ResourceSnapshot::default(),
        );
        assert_eq!(core.version.api, "1.0");
        assert_eq!(core.address, "addr");
        assert_eq!(core.min_phlo_price, 3);
        assert!(core.autopropose);
        assert!(!core.manual_propose);
        // The operator half is a **superset** — `#[serde(flatten)]` on the wire and the same `core` in
        // the struct — so a client can move between the two routes without a shape change.
        assert_eq!(api.core, core);
        // …and `adminHttp` is the one field that *moved* rather than being added: it tells an
        // unauthenticated caller that the actuator port is published.
        assert!(api.admin_http);
        // #157: the health is carried through, and it is the third source rather than a capability —
        // the configured mode above says nothing about whether the proposer is failing.
        assert_eq!(api.consecutive_self_validation_failures, 3);
        // #485: the reason beside the count — the operator surface carries what the log line used
        // to be the only carrier of.
        let refusal = api
            .self_validation_refusal
            .as_ref()
            .expect("the refusal is carried");
        assert_eq!(refusal.code, "justification-regression");
        assert_eq!(refusal.block_number, 3122);
        assert_eq!(refusal.seq_num, 3122);
        assert_eq!(refusal.at_unix_ms, 1_700_000_000_000);
        // #564, C359/C365: the refused body and the reset attempt reach the operator surface, and
        // the serde names are the camelCase ones the operator reads.
        assert!(refusal.refused_body_available);
        assert_eq!(refusal.refused_body_len, 4096);
        assert!(refusal.reset_attempted);
        assert_eq!(refusal.reset_anchor, Some("ab".repeat(32)));
        let wired = serde_json::to_value(refusal).expect("the refusal serializes");
        assert_eq!(wired["refusedBodyAvailable"], true);
        assert_eq!(wired["refusedBodyLen"], 4096);
        assert_eq!(wired["resetAttempted"], true);
        assert_eq!(wired["resetAnchor"], "ab".repeat(32));
        assert!(api.autopropose_timer_halted);
        // W-N10-01: the **episode count** beside the sticky flag, counted on the transition. It is the
        // durable count now — seeded from the store at boot — so unlike the flag it does not start at
        // zero on a node that restarted after halting.
        assert_eq!(api.autopropose_timer_halt_episodes, 1);
        // …and the halt on record: *when* it happened and whether the record is trustworthy. `at` is a
        // different fact from the flag — `null` means no halt on record, which a restarted node with a
        // lost record reads as `durable: false` rather than as "never halted".
        assert_eq!(api.autopropose_halt.at, Some(1_700_000_000_000));
        assert!(api.autopropose_halt.durable);
        // W-N4-08: and what the halt cost, counted where it was refused. Without the tap's count the
        // halt was a flag the tap ignored.
        assert_eq!(api.autopropose_tap_suppressed, 4);
        // #156: the stale-snapshot count is carried too, distinct from the halt.
        assert_eq!(api.stale_snapshot_self_equivocations, 5);
        // C249's F-U10-01: the *reason* finality is not advancing reaches the surface rather than only
        // the log. It is a `String` and not a flag because the diagnosis is in the numbers it carries
        // ("400 of 800", "4 full partitions among 4 candidates") — which is why the log line was worth
        // having and why a probe could not ask for it.
        assert_eq!(
            api.finality_stall.as_deref(),
            Some("a layer exists but its supporting stake is not a supermajority")
        );
        // …with the sustained flag and the episode count beside it, so "stalled now" is
        // distinguishable from "recovered" — and, since #318, from the ordinary per-round refusal a
        // healthy producing chain reports through the reason above.
        assert!(api.finality_stalled);
        assert_eq!(api.finality_stall_episodes, 7);
        // #280's ledger, counted: the number the live incident would have moved, and now a fifth source
        // rather than the third — the merge's own report, not the proposer's health.
        assert_eq!(api.non_quiet_merge_reports, 2);
        // F-U9-03: a poisoned-lock recovery is reported rather than absorbed.
        assert_eq!(api.poison_recoveries, 11);
        // C249's R3 gap: a node that has given up on a block says so, and says *which* one. Nothing
        // acts on it yet — the surface exists so the reset that later does act on it is reviewable
        // against a real denominator.
        assert_eq!(api.unrestorable_records, 1);
        assert_eq!(api.unrestorable_block.as_deref(), Some("ab12 (seq 9)"));
        // C254: the supervisor's two counters, carried through as their own source. A panic and a
        // return are different facts — the return is the one nothing else reports.
        assert_eq!(api.tasks_panicked, 2);
        assert_eq!(api.tasks_exited, 40);
        // C254's other residual: the closed-channel door's count reaches the surface. The door has
        // counted every undelivered send since it landed and nothing published the count, so this is
        // the increment its own module doc named — the assertion is that the parameter travels.
        assert_eq!(api.undelivered_sends, 7);
        // Law 69's other half: a `None` reading travels as a null `sync`, which is what an operator
        // sees on a node that is not syncing — the ordinary reading, and the one that must not be
        // confused with "synced fine". The `Some` shape needs a running sync task, and its decision is
        // pinned in `node_syncing`'s own test where the statics live.
        assert_eq!(api.sync, None);
        // W-N10-02: the durable flag travels with the shard-history counters, so a node whose store
        // could not be reached says its counts are this process's rather than the shard's.
        assert!(api.finality_counters_durable);
        // …and the four counters that are the process's own are **labelled** rather than left to read
        // as though they shared the counters' lifetime.
        assert_eq!(api.poison_recoveries_scope, "SinceProcessStart");
        assert_eq!(api.tasks_panicked_scope, "SinceProcessStart");
        assert_eq!(api.tasks_exited_scope, "SinceProcessStart");
        assert_eq!(api.undelivered_sends_scope, "SinceProcessStart");
        // W-N10-04: the per-shard map travels, and `None` here is the caller's choice — the `Some`
        // shape is pinned by `admin_web_api_impl`'s own test, where the router supplies the members.
        assert_eq!(api.shards, None);
    }

    /// **The sync reading names its scope** (W-N10-02).
    ///
    /// The `Some` arm is the one an operator sees on a node latched in `NodeSyncing`, and it is the
    /// arm the durable-counter question does *not* apply to: the count is the sync task's own and the
    /// task restarts with the process. This pins that the label travels, so a later change cannot drop
    /// it silently — the counter beside three shard-history counters with no label would read as though
    /// it shared their lifetime.
    #[test]
    fn the_sync_reading_labels_its_scope() {
        let core = PublicStatus {
            version: VersionInfo {
                api: "1.0".into(),
                node: "n".into(),
            },
            address: "addr".into(),
            network_id: "testnet".into(),
            shard_id: "/root".into(),
            peers: 0,
            nodes: 0,
            min_phlo_price: 0,
            latest_block_number: 0,
            history_availability: "available".to_string(),
            checkpoint_age: None,
            sync_phase: None,
            checkpoint: None,
            audit: None,
            autopropose: false,
            propose_on_deploy: false,
            manual_propose: true,
            dev_mode: false,
            proposer: false,
            degraded: "normal".to_string(),
            accepts_deploys: true,
            pool: DeployPoolStatus::default(),
        };
        let sync = SyncHealth {
            attempts: 4,
            last_failure: Some("no peers answered".to_string()),
        };
        let api = to_operator_status(
            core,
            &Capabilities {
                autopropose: false,
                propose_on_deploy: false,
                manual_propose: true,
                admin_http: false,
                dev_mode: false,
                proposer: false,
            },
            &ProposerHealth::default(),
            &FinalityHealth::default(),
            &PipelineGates::default(),
            Some(&sync),
            None,
            0,
            0,
            0,
            0,
            None,
            &DurableStateSurfaces::default(),
            &ResourceSnapshot::default(),
        );
        let s = api.sync.expect("the reading travels");
        assert_eq!(s.attempts, 4);
        assert_eq!(s.last_failure.as_deref(), Some("no peers answered"));
        assert_eq!(
            s.attempts_scope, "SinceProcessStart",
            "the count is the sync task's own, and the task restarts with the process"
        );
    }

    /// **The anchor and audit reading reaches the public status.** A client deciding whether to ask
    /// this node for history needs the anchor kind, the validation-window size and whether the
    /// certificate committed to it; an auditor needs the tier's availability and last verdict.
    #[test]
    fn the_public_status_carries_the_anchor_and_audit_reading() {
        use rchain_models::casper::protocol::deploy_service::{
            AuditAvailability, CheckpointStatus,
        };

        let status = Status {
            version: rchain_models::casper::protocol::deploy_service::VersionInfo {
                api: "1.0".into(),
                node: "n".into(),
            },
            address: "addr".into(),
            network_id: "testnet".into(),
            shard_id: "/root".into(),
            genesis_hash: String::new(),
            peers: 0,
            nodes: 0,
            min_phlo_price: 0,
            latest_block_number: 10,
            history_availability: "available".to_string(),
            checkpoint_age: Some(3),
            sync_phase: Some("running".to_string()),
            checkpoint: Some(CheckpointStatus {
                kind: "checkpoint".to_string(),
                digest: Some("digest".to_string()),
                anchor: "anchor".to_string(),
                anchor_height: 7,
                age_blocks: Some(3),
                validation_window_heights: 14,
                validation_window_committed: true,
                metadata_committed: true,
            }),
            audit: Some(AuditAvailability {
                available: true,
                running: false,
                last_verdict: Some("AGREE".to_string()),
                last_checkpoint: Some("digest".to_string()),
                last_run_at_unix_ms: Some(1_700_000_000_000),
            }),
        };
        let public = to_public_status(
            &status,
            &Capabilities {
                autopropose: false,
                propose_on_deploy: false,
                manual_propose: true,
                admin_http: false,
                dev_mode: false,
                proposer: false,
            },
            &ResourceSnapshot::default(),
            &DeployPoolStats::default(),
        );
        assert_eq!(public.sync_phase.as_deref(), Some("running"));
        let anchor = public.checkpoint.expect("the anchor travels");
        assert_eq!(anchor.kind, "checkpoint");
        assert_eq!(anchor.validation_window_heights, 14);
        assert!(anchor.validation_window_committed);
        let audit = public.audit.expect("the audit reading travels");
        assert!(audit.available);
        assert_eq!(audit.last_verdict.as_deref(), Some("AGREE"));
    }

    /// **The shard's history reaches the wire under the names the row uses** (W-N10-02).
    ///
    /// The row states its defect by wire name — `finalityStallEpisodes`, `nonQuietMergeReports` — because
    /// that is what an operator reads and what the row's evidence quotes. Making the counters durable
    /// changes nothing anyone can see unless the counting value *arrives*, so this pins the last link in
    /// a chain the other falsifiers pin in pieces: `casper/tests/reset.rs` pins store → cell, and the
    /// live arm in `node/tests/gateway.rs` pins cell → surface on a running node. This one reads the
    /// **serialized** form, because a *key name* is not a property of the struct: a dropped field, a
    /// rename, or a lost `rename_all` shows up here and nowhere else.
    ///
    /// Falsified by moving any of the three keys or the durability flag: the assertions below are the
    /// operator's reading, and a counter no surface names is not a report.
    #[test]
    fn the_shard_history_counts_reach_the_wire_under_the_rows_names() {
        let core = PublicStatus {
            version: VersionInfo {
                api: "1.0".into(),
                node: "n".into(),
            },
            address: "addr".into(),
            network_id: "testnet".into(),
            shard_id: "/root".into(),
            peers: 0,
            nodes: 0,
            min_phlo_price: 0,
            latest_block_number: 0,
            history_availability: "available".to_string(),
            checkpoint_age: None,
            sync_phase: None,
            checkpoint: None,
            audit: None,
            autopropose: true,
            propose_on_deploy: false,
            manual_propose: false,
            dev_mode: false,
            proposer: false,
            degraded: "normal".to_string(),
            accepts_deploys: true,
            pool: DeployPoolStatus::default(),
        };
        // The shard's history as a restarted node reads it back: non-zero, and the store answered.
        let finality = FinalityHealth {
            stall_episodes: 9,
            non_quiet_merge_reports: 4,
            unrestorable_records: 1,
            counters_durable: true,
            ..FinalityHealth::default()
        };
        let api = to_operator_status(
            core,
            &Capabilities {
                autopropose: true,
                propose_on_deploy: false,
                manual_propose: false,
                admin_http: false,
                dev_mode: false,
                proposer: false,
            },
            &ProposerHealth::default(),
            &finality,
            &PipelineGates::default(),
            None,
            None,
            0,
            0,
            0,
            0,
            None,
            &DurableStateSurfaces::default(),
            &ResourceSnapshot::default(),
        );
        let json = serde_json::to_value(&api).expect("the operator status serializes");
        for (key, want) in [
            ("finalityStallEpisodes", 9u64),
            ("nonQuietMergeReports", 4),
            ("unrestorableRecords", 1),
        ] {
            assert_eq!(
                json[key].as_u64(),
                Some(want),
                "the row's own name for this count, carrying the shard's history: {key} in {json}"
            );
        }
        assert_eq!(
            json["finalityCountersDurable"].as_bool(),
            Some(true),
            "and the flag that says the counts are the shard's travels beside them: {json}"
        );
    }

    /// **The per-shard map carries a non-primary shard's halt** (W-N10-04).
    ///
    /// The row: `ShardRoutingBlockApi::proposer_health` reads `primary_api()` alone, so a non-primary
    /// shard whose timer has halted is invisible — the top-level `autoproposeTimerHalted` is the
    /// primary's, and on a healthy primary it says `false` while another member is stopped. This drives
    /// the conversion with two members, one halted, and asserts the map says which.
    #[test]
    fn the_per_shard_map_carries_each_members_halt() {
        use std::collections::BTreeMap;
        let core = PublicStatus {
            version: VersionInfo {
                api: "1.0".into(),
                node: "n".into(),
            },
            address: "addr".into(),
            network_id: "testnet".into(),
            shard_id: "/root".into(),
            peers: 0,
            nodes: 0,
            min_phlo_price: 0,
            latest_block_number: 0,
            history_availability: "available".to_string(),
            checkpoint_age: None,
            sync_phase: None,
            checkpoint: None,
            audit: None,
            autopropose: true,
            propose_on_deploy: false,
            manual_propose: false,
            dev_mode: false,
            proposer: false,
            degraded: "normal".to_string(),
            accepts_deploys: true,
            pool: DeployPoolStatus::default(),
        };
        let caps = Capabilities {
            autopropose: true,
            propose_on_deploy: false,
            manual_propose: false,
            admin_http: true,
            dev_mode: false,
            proposer: false,
        };
        let halted = ProposerHealth {
            autopropose_timer_halted: true,
            autopropose_halt: HaltStatus {
                at: Some(1_700_000_000_000),
                episodes: 2,
                durable: true,
            },
            ..ProposerHealth::default()
        };
        let shards = BTreeMap::from([
            (
                "/root".to_string(),
                ShardHealthEntry {
                    proposer: ProposerHealth::default(),
                    finality: FinalityHealth::default(),
                },
            ),
            (
                "/root/child".to_string(),
                ShardHealthEntry {
                    proposer: halted,
                    finality: FinalityHealth {
                        stall_episodes: 9,
                        counters_durable: true,
                        ..FinalityHealth::default()
                    },
                },
            ),
        ]);
        let api = to_operator_status(
            core,
            &caps,
            &ProposerHealth::default(),
            &FinalityHealth::default(),
            &PipelineGates::default(),
            None,
            None,
            0,
            0,
            0,
            0,
            Some(shards),
            &DurableStateSurfaces::default(),
            &ResourceSnapshot::default(),
        );
        // The flat field is the **primary's**, and the primary is healthy.
        assert!(
            !api.autopropose_timer_halted,
            "the flat field is the primary's reading, which is the row's whole point"
        );
        let map = api.shards.expect("the map travels");
        assert_eq!(map.len(), 2, "**total** over the node's members");
        assert!(!map["/root"].proposer.autopropose_timer_halted);
        assert!(
            map["/root/child"].proposer.autopropose_timer_halted,
            "the non-primary's halt is visible here and nowhere else"
        );
        assert_eq!(
            map["/root/child"].proposer.autopropose_halt.at,
            Some(1_700_000_000_000)
        );
        assert_eq!(map["/root/child"].finality.stall_episodes, 9);
    }

    /// **The public status carries no operator key** (W-N3-01), asserted on the *serialized* form
    /// rather than on the struct: a `#[serde(flatten)]` mistake, a rename, or a field added to
    /// `PublicStatus` that belongs on the other half would all show up as a key here and nowhere else
    /// in the type system.
    ///
    /// The keys are the ones the row names. Falsified by moving any of them back: this is the test
    /// that fails, and the compiler is what fails first for the two the constructors separate.
    #[test]
    fn the_public_status_serializes_no_operator_key() {
        let status = Status {
            version: CasperVersionInfo {
                api: "1".to_string(),
                node: "2".to_string(),
            },
            address: "addr".to_string(),
            network_id: "testnet".to_string(),
            shard_id: "root".to_string(),
            genesis_hash: String::new(),
            peers: 0,
            nodes: 0,
            min_phlo_price: 0,
            latest_block_number: 0,
            history_availability: "available".to_string(),
            checkpoint_age: None,
            sync_phase: None,
            checkpoint: None,
            audit: None,
        };
        let caps = Capabilities {
            autopropose: false,
            propose_on_deploy: false,
            manual_propose: false,
            admin_http: true,
            dev_mode: false,
            proposer: false,
        };
        let json = serde_json::to_value(to_public_status(
            &status,
            &caps,
            &ResourceSnapshot::default(),
            &DeployPoolStats::default(),
        ))
        .expect("serializes");
        let keys: Vec<&str> = json
            .as_object()
            .expect("an object")
            .keys()
            .map(String::as_str)
            .collect();
        for forbidden in [
            "adminHttp",
            "resetMarker",
            "unrestorableBlock",
            "unrestorableRecords",
            "autoproposeTimerHalted",
            "autoproposeTimerHaltEpisodes",
            "autoproposeHalt",
            "autoproposeTapSuppressed",
            "finalityCountersDurable",
            "poisonRecoveriesScope",
            "tasksPanickedScope",
            "tasksExitedScope",
            "undeliveredSendsScope",
            "shards",
            "consecutiveSelfValidationFailures",
            "selfValidationRefusal",
            "staleSnapshotSelfEquivocations",
            "finalityStall",
            "finalityStalled",
            "finalityStallEpisodes",
            "nonQuietMergeReports",
            "sync",
            "poisonRecoveries",
            "tasksPanicked",
            "tasksExited",
            "undeliveredSends",
            // The readiness gates are process state, not a client's business.
            "pipelineFaults",
            "pipelineFaultsOutstanding",
            "lastPipelineFault",
            "orphanBodies",
            "orphanDetections",
            "proposalHalted",
            "proposalHaltReason",
        ] {
            assert!(
                !keys.contains(&forbidden),
                "the public status must not carry operator state: {forbidden} is in {keys:?}"
            );
        }
        // And the public fields *are* there, so the assertion above is not passing on an empty object.
        for expected in ["version", "address", "networkId", "shardId", "devMode"] {
            assert!(
                keys.contains(&expected),
                "the public status must still carry {expected}: {keys:?}"
            );
        }
    }

    /// **The operator surface carries the gates `/health` uses to decide `ready`.** They were
    /// public-route-only, so an operator could see `ready` but not what withheld it.
    #[test]
    fn the_operator_status_carries_every_readiness_gate() {
        let status = Status {
            version: CasperVersionInfo {
                api: "1".to_string(),
                node: "2".to_string(),
            },
            address: "addr".to_string(),
            network_id: "testnet".to_string(),
            shard_id: "root".to_string(),
            genesis_hash: String::new(),
            peers: 0,
            nodes: 0,
            min_phlo_price: 0,
            latest_block_number: 0,
            history_availability: "available".to_string(),
            checkpoint_age: None,
            sync_phase: None,
            checkpoint: None,
            audit: None,
        };
        let caps = Capabilities {
            autopropose: false,
            propose_on_deploy: false,
            manual_propose: true,
            admin_http: false,
            dev_mode: false,
            proposer: false,
        };
        let core = to_public_status(
            &status,
            &caps,
            &ResourceSnapshot::default(),
            &DeployPoolStats::default(),
        );
        let gates = PipelineGates {
            pipeline_faults: 3,
            pipeline_faults_outstanding: 1,
            last_pipeline_fault: Some("missing justification".to_string()),
            orphan_bodies: 2,
            orphan_detections: 5,
            proposal_halted: true,
            proposal_halt_reason: Some("height gap".to_string()),
        };
        let api = to_operator_status(
            core,
            &caps,
            &ProposerHealth::default(),
            &FinalityHealth::default(),
            &gates,
            None,
            None,
            0,
            0,
            0,
            0,
            None,
            &DurableStateSurfaces::default(),
            &ResourceSnapshot::default(),
        );
        let json = serde_json::to_value(api).expect("serializes");
        assert_eq!(json["pipelineFaults"], 3);
        assert_eq!(json["pipelineFaultsOutstanding"], 1);
        assert_eq!(json["lastPipelineFault"], "missing justification");
        assert_eq!(json["orphanBodies"], 2);
        assert_eq!(json["orphanDetections"], 5);
        assert_eq!(json["proposalHalted"], true);
        assert_eq!(json["proposalHaltReason"], "height gap");
        // The test used to hardcode the seven names, so a constant drift could pass while the
        // envelope and the declared gate set diverged. Pin the set itself.
        for key in crate::diagnostics::health_contract::OPERATOR_GATE_KEYS {
            assert!(
                json.get(*key).is_some(),
                "{key} is declared as a gate but the operator envelope omits it"
            );
        }
        // **The seam is the opposite claim, and it is tested too.** The operator envelope is a
        // superset of `PublicStatus`, not of `/health`: the health-only diagnostic fields are not
        // here, and this asserts the documented difference rather than a superset that does not
        // exist.
        for health_only in [
            "diagVersion",
            "ready",
            "readyReasons",
            "finalizedHeight",
            "finalizedHeightError",
            "finalizedLag",
            "maxObservedHeight",
        ] {
            assert!(
                json.get(health_only).is_none(),
                "the operator envelope is not a /health superset; {health_only} must not be here"
            );
        }
    }

    #[test]
    fn to_deploy_exec_status_maps_oneof() {
        let not_processed = to_deploy_exec_status(&CasperDeployExecStatus::NotProcessed {
            status: "pending".to_string(),
        })
        .unwrap();
        assert_eq!(
            not_processed,
            ApiDeployExecStatus::NotProcessed {
                status: "pending".to_string()
            }
        );

        let err = to_deploy_exec_status(&CasperDeployExecStatus::ProcessedWithError {
            deploy_error: "boom".to_string(),
            block: light_block_info(),
        })
        .unwrap();
        assert!(matches!(
            err,
            ApiDeployExecStatus::ProcessedWithError { .. }
        ));
    }

    #[test]
    fn to_rho_data_response_maps_pars() {
        let resp = to_rho_data_response(&[par_int(42)], &light_block_info());
        assert_eq!(resp.expr, vec![RhoExpr::ExprInt(42)]);
        assert_eq!(resp.block.block_hash, "h");
    }

    #[test]
    fn to_data_at_name_response_maps_data() {
        let db = DataWithBlockInfo {
            post_block_data: vec![par_int(1)],
            block: light_block_info(),
        };
        let resp = to_data_at_name_response(&[db], 5);
        assert_eq!(resp.length, 5);
        assert_eq!(resp.exprs.len(), 1);
        assert_eq!(resp.exprs[0].expr, RhoExpr::ExprInt(1));
    }
}

/// Build a signed deploy from a deploy request (port of `toSignedDeploy`).
pub fn to_signed_deploy(sd: &DeployRequest) -> Result<Signed<DeployData>, SignatureException> {
    let pk_bytes = base16::decode(&sd.deployer)
        .ok_or_else(|| SignatureException("Public key is not valid base16 format.".to_string()))?;
    let sig_bytes = base16::decode(&sd.signature)
        .ok_or_else(|| SignatureException("Signature is not valid base16 format.".to_string()))?;
    let pk = PublicKey::new(pk_bytes);
    let sig_alg = from_algorithm(&sd.sig_algorithm)
        .ok_or_else(|| SignatureException("Signature algorithm not supported.".to_string()))?;
    Signed::from_signed_data(sd.data.clone(), pk, sig_bytes, sig_alg)
        .ok_or_else(|| SignatureException("Invalid signature.".to_string()))
}

#[cfg(test)]
mod to_signed_deploy_tests {
    use super::*;

    fn deploy_request(deployer: &str, sig_algorithm: &str) -> DeployRequest {
        DeployRequest {
            data: DeployData {
                attachments: Vec::new(),
                term: "Nil".to_string(),
                timestamp: 0,
                phlo_price: 1,
                phlo_limit: 1,
                valid_after_block_number: 0,
                shard_id: "root".to_string(),
            },
            deployer: deployer.to_string(),
            signature: "00".to_string(),
            sig_algorithm: sig_algorithm.to_string(),
        }
    }

    #[test]
    fn rejects_invalid_deployer_hex() {
        let err = to_signed_deploy(&deploy_request("zz", "secp256k1"))
            .err()
            .unwrap();
        assert_eq!(err.to_string(), "Public key is not valid base16 format.");
    }

    #[test]
    fn rejects_unsupported_algorithm() {
        let err = to_signed_deploy(&deploy_request("00", "unknown"))
            .err()
            .unwrap();
        assert_eq!(err.to_string(), "Signature algorithm not supported.");
    }

    /// **The pool DTO must carry everything `recover-pool` needs to reconstruct the signed deploy**
    /// (#564). The old shape dropped `sigAlgorithm`, the attachments and the shard, so a tool could
    /// not rebuild the bytes the client signed.
    #[test]
    fn a_pooled_deploy_carries_the_signed_fields_a_repost_needs() {
        let signed = SignedDeployData {
            data: DeployData {
                attachments: vec![vec![0xaa, 0xbb]],
                term: "Nil".to_string(),
                timestamp: 7,
                phlo_price: 1,
                phlo_limit: 100,
                valid_after_block_number: 3,
                shard_id: "root".to_string(),
            },
            deployer: vec![0x11; 65],
            sig: vec![0x22; 65],
            sig_algorithm: "secp256k1".to_string(),
        };
        let dto = to_pooled_deploy(&signed);
        assert_eq!(dto.deploy_id, base16::encode(&signed.sig));
        assert_eq!(dto.signature, base16::encode(&signed.sig));
        assert_eq!(dto.sig_algorithm, "secp256k1");
        assert_eq!(dto.attachments, vec!["aabb".to_string()]);
        assert_eq!(dto.shard_id, "root");
        assert_eq!(dto.term, "Nil");
        assert_eq!(dto.valid_after_block_number, 3);
    }

    #[test]
    fn the_divergence_halt_observation_has_three_distinct_states() {
        assert_eq!(
            to_divergence_halt_dto(DivergenceHaltObservation::Clear),
            DivergenceHaltDto::Clear
        );
        let halted = to_divergence_halt_dto(DivergenceHaltObservation::Halted(
            rchain_casper::api::block_api::DivergenceHaltStatus {
                at_ms: 1,
                block: "aa".to_string(),
                seq_num: 9,
                episodes: 2,
                durable: false,
            },
        ));
        assert_eq!(
            halted,
            DivergenceHaltDto::Halted {
                at: 1,
                block: "aa".to_string(),
                seq_num: 9,
                episodes: 2,
                durable: false,
            }
        );
        assert_eq!(
            to_divergence_halt_dto(DivergenceHaltObservation::Unreadable {
                reason: "the boot read failed".to_string(),
            }),
            DivergenceHaltDto::Unreadable {
                reason: "the boot read failed".to_string(),
            }
        );
    }

    #[test]
    fn the_four_census_surfaces_map_with_their_errors() {
        use rchain_casper::api::block_api::{
            EquivocationEvidenceStatus, GatewayTxnStatus, OwnSequenceRecord,
            OwnSequenceRecordStatus, RspaceRootStatus,
        };
        let surfaces = DurableStateSurfaces {
            own_sequence_record: OwnSequenceRecordStatus {
                record: Some(OwnSequenceRecord {
                    height: 7,
                    seq_num: 6,
                    block: "ab".to_string(),
                }),
                error: None,
            },
            equivocation_evidence: EquivocationEvidenceStatus {
                validators: vec!["cd".to_string()],
                error: None,
            },
            rspace_root: RspaceRootStatus {
                root: Some("ef".to_string()),
                error: None,
            },
            gateway_txn: GatewayTxnStatus {
                total: 3,
                in_flight: 1,
                error: Some("unreadable".to_string()),
            },
        };
        let own = to_own_sequence_record_status(surfaces.own_sequence_record.clone());
        assert_eq!(own.record.expect("the record").height, 7);
        assert!(own.error.is_none());
        let evidence = to_equivocation_evidence_status(surfaces.equivocation_evidence.clone());
        assert_eq!(evidence.validators, vec!["cd".to_string()]);
        let root = to_rspace_root_status(surfaces.rspace_root.clone());
        assert_eq!(root.root.as_deref(), Some("ef"));
        let txn = to_gateway_txn_status(surfaces.gateway_txn.clone());
        assert_eq!((txn.total, txn.in_flight), (3, 1));
        assert_eq!(txn.error.as_deref(), Some("unreadable"));
    }
}
