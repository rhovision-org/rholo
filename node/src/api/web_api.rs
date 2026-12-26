//! Web API interface (port of the `WebApi[F]` trait in `api/WebApi.scala`).

use async_trait::async_trait;

use rchain_casper::api::block_api::DeployerInfo;
use rchain_models::casper::protocol::checkpoint::{
    Checkpoint, CheckpointAttestation, CheckpointCertificate,
};
use rchain_models::casper::protocol::deploy_service::{
    BlockInfo, FinalityAttestation, LightBlockInfo, RawBlock,
};

use super::dto::{
    BlockApiException, DataAtNameByBlockHashRequest, DataAtNameRequest, DataAtNameResponse,
    DeployExecStatus, DeployRequest, DeploySubmission, ExploratoryDeployResponse, FaucetResponse,
    NodeCapabilities, PooledDeploys, RhoDataResponse,
};
use crate::web::transaction::TransactionResponse;

/// The web API contract (port of `WebApi[F]`; the `F[_]` effect becomes `async` + `Result`).
#[async_trait]
pub trait WebApi: Send + Sync {
    /// **The public status.** No operator state: see [`super::dto::PublicStatus`] for why the two
    /// halves are two types rather than one type with two serializers (W-N3-01). Peer liveness is the
    /// narrow exception on the `/health` route, not a field of this status.
    async fn status(&self) -> Result<super::dto::PublicStatus, BlockApiException>;

    /// **The primary shard's proposer health**, read by `/health` for the counted self-validation
    /// refusal (#485). The default is the empty snapshot so a test double need not implement it; the
    /// real node forwards to the block API's `proposer_health`.
    async fn proposer_health(&self) -> rchain_casper::api::block_api::ProposerHealth {
        rchain_casper::api::block_api::ProposerHealth::default()
    }

    async fn deploy(&self, request: &DeployRequest) -> Result<DeploySubmission, BlockApiException>;

    async fn deploy_status(&self, deploy_id: &str) -> Result<DeployExecStatus, BlockApiException>;

    /// **The rejecting block for a deploy id**, when the node has a rejection index. A default
    /// refusal makes settlement fail closed on a surface that cannot answer (issue #803).
    async fn deploy_rejection(
        &self,
        _deploy_id: &str,
    ) -> Result<Option<LightBlockInfo>, BlockApiException> {
        Err(BlockApiException::client(
            "this surface holds no rejected-deploy index".to_string(),
        ))
    }

    async fn pooled_deploys(&self) -> Result<PooledDeploys, BlockApiException>;

    async fn capabilities(&self) -> Result<NodeCapabilities, BlockApiException>;

    async fn faucet(&self, address: &str) -> Result<FaucetResponse, BlockApiException>;

    async fn listen_for_data_at_name(
        &self,
        request: &DataAtNameRequest,
    ) -> Result<DataAtNameResponse, BlockApiException>;

    async fn get_data_at_par(
        &self,
        request: &DataAtNameByBlockHashRequest,
    ) -> Result<RhoDataResponse, BlockApiException>;

    async fn last_finalized_block(&self) -> Result<BlockInfo, BlockApiException>;

    async fn get_block(&self, hash: &str) -> Result<BlockInfo, BlockApiException>;

    async fn get_blocks(&self, depth: i32) -> Result<Vec<LightBlockInfo>, BlockApiException>;

    async fn find_deploy(&self, deploy_id: &str) -> Result<LightBlockInfo, BlockApiException>;

    /// `GET /api/v1/deployer/{key}` — whether a key has signed a deploy in a block. `key` is the hex
    /// `blake2b256` hash of the public key, or the 65-byte public key itself. The default refuses, so
    /// a test double that does not care need not implement it.
    async fn find_deployer(&self, _key: &str) -> Result<DeployerInfo, BlockApiException> {
        Err(BlockApiException::client(
            "this node keeps no deployer index".to_string(),
        ))
    }

    async fn exploratory_deploy(
        &self,
        term: &str,
        block_hash: Option<&str>,
        use_pre_state_hash: bool,
    ) -> Result<ExploratoryDeployResponse, BlockApiException>;

    async fn get_blocks_by_heights(
        &self,
        start_block_number: i64,
        end_block_number: i64,
    ) -> Result<Vec<LightBlockInfo>, BlockApiException>;

    async fn is_finalized(&self, hash: &str) -> Result<bool, BlockApiException>;

    /// `GET /api/v1/block/{hash}/raw` — the preimage of the block's own hash, so a client can verify
    /// what it was given rather than take this node's word for the fields a `LightBlockInfo` reports
    /// (AUDIT C261's missing artefact). The default refuses, so a double need not implement it.
    async fn raw_block(&self, _hash: &str) -> Result<RawBlock, BlockApiException> {
        Err(BlockApiException::client(
            "this surface serves no raw block".to_string(),
        ))
    }

    /// `GET /api/v1/block/{hash}/header` — the block's pre/post/fringe state roots. The fringe root
    /// is not in a body, so a validation-window audit reads it here. The default refuses.
    async fn block_header(
        &self,
        _hash: &str,
    ) -> Result<rchain_models::casper::protocol::deploy_service::HeaderCommitment, BlockApiException>
    {
        Err(BlockApiException::client(
            "this surface serves no block header commitment".to_string(),
        ))
    }

    /// `GET /api/v1/finality-attestation` — this node's finalised block, signed by its validator key,
    /// bound to the caller's nonce. The default refuses: a surface with no identity attests for no one.
    async fn finality_attestation(
        &self,
        _nonce: &str,
    ) -> Result<FinalityAttestation, BlockApiException> {
        Err(BlockApiException::client(
            "this surface holds no validator identity to attest with".to_string(),
        ))
    }

    /// `GET /api/v1/checkpoint` — the finalised checkpoint this node would serve to a joiner.
    async fn current_checkpoint(&self) -> Result<Checkpoint, BlockApiException> {
        Err(BlockApiException::client(
            "this surface serves no checkpoint".to_string(),
        ))
    }

    /// `GET /api/v1/checkpoint[/{digest}]` — the certificate a joiner accepts. `None` is this
    /// node's current checkpoint; `Some(digest)` is the stored certificate for that exact statement.
    async fn checkpoint_certificate(
        &self,
        _digest: Option<&str>,
    ) -> Result<CheckpointCertificate, BlockApiException> {
        Err(BlockApiException::client(
            "this surface holds no checkpoint certificate".to_string(),
        ))
    }

    /// `GET /api/v1/checkpoint/anchor/{anchor}` — the stored certificate for a named anchor block.
    /// A validator restarting behind its peers names an anchor from its own accepted fringe.
    async fn checkpoint_certificate_at_anchor(
        &self,
        _anchor: &str,
    ) -> Result<CheckpointCertificate, BlockApiException> {
        Err(BlockApiException::client(
            "this surface holds no checkpoint certificate by anchor".to_string(),
        ))
    }

    /// `POST /api/v1/checkpoint/verify` — this node's verifier applied to a caller-supplied
    /// certificate. A refusal is an error; a verdict names the recomputed digest and the stake that
    /// signed it.
    async fn verify_checkpoint_certificate(
        &self,
        _certificate: &CheckpointCertificate,
    ) -> Result<
        rchain_models::casper::protocol::deploy_service::VerifiedCertificate,
        BlockApiException,
    > {
        Err(BlockApiException::client(
            "this surface cannot verify checkpoint certificates".to_string(),
        ))
    }

    /// `GET /api/v1/history/challenge` — a deterministic sample of bodies at the caller's nonce
    /// (the archive tier's proof of possession). The default refuses: a surface with no history
    /// tier cannot answer for one.
    async fn history_challenge(
        &self,
        _nonce: &str,
        _count: usize,
        _max_height: Option<i64>,
    ) -> Result<super::dto::HistoryChallenge, BlockApiException> {
        Err(BlockApiException::client(
            "this surface keeps no history to challenge".to_string(),
        ))
    }

    /// `POST /api/v1/history/range` — the bodies at a bounded window of heights. The default
    /// refuses: a surface with no history tier cannot answer for one.
    async fn history_range(
        &self,
        _request: &super::dto::HistoryRangeRequest,
    ) -> Result<super::dto::HistoryRange, BlockApiException> {
        Err(BlockApiException::client(
            "this surface keeps no history to serve".to_string(),
        ))
    }

    /// `GET /api/v1/checkpoint-attestation` — this node's signature over its **own** current
    /// checkpoint digest. It never signs a caller-chosen digest; that would be a signing oracle.
    async fn checkpoint_attestation(&self) -> Result<CheckpointAttestation, BlockApiException> {
        Err(BlockApiException::client(
            "this surface holds no validator identity to attest with".to_string(),
        ))
    }

    /// **The checkpoint surfaces with an explicit shard selector.** The HTTP routes pass the
    /// caller's `?shardId=`; a single-shard surface ignores it, and a multi-shard router uses it to
    /// reach the named member instead of answering with the primary's statement. The defaults keep
    /// every existing implementation's behaviour.
    async fn current_checkpoint_for(
        &self,
        _shard: Option<&str>,
    ) -> Result<Checkpoint, BlockApiException> {
        self.current_checkpoint().await
    }

    async fn checkpoint_certificate_for(
        &self,
        _shard: Option<&str>,
        digest: Option<&str>,
    ) -> Result<CheckpointCertificate, BlockApiException> {
        self.checkpoint_certificate(digest).await
    }

    async fn checkpoint_certificate_at_anchor_for(
        &self,
        _shard: Option<&str>,
        anchor: &str,
    ) -> Result<CheckpointCertificate, BlockApiException> {
        self.checkpoint_certificate_at_anchor(anchor).await
    }

    async fn checkpoint_attestation_for(
        &self,
        _shard: Option<&str>,
    ) -> Result<CheckpointAttestation, BlockApiException> {
        self.checkpoint_attestation().await
    }

    async fn get_transaction(&self, hash: &str) -> Result<TransactionResponse, BlockApiException>;
}
