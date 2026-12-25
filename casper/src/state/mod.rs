//! Block state management (port of `casper/state/`).

use std::sync::Arc;

use async_trait::async_trait;

use rchain_block_storage::block_store::BlockStore;
use rchain_block_storage::dag::dag_storage::BlockDagStorage;
use rchain_models::casper::protocol::casper_message::BlockMessage;

use crate::blocks::proposer::propose_result::ProposeResult;

/// Empty block-state status (port of `BlockStateStatus`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BlockStateStatus;

/// Block state manager (port of `BlockStateManager`).
#[async_trait]
pub trait BlockStateManager: Send + Sync {
    async fn is_empty(&self) -> bool;
}

/// RNode state manager (port of `RNodeStateManager`).
#[async_trait]
pub trait RNodeStateManager: Send + Sync {
    /// Whether the whole node state is empty.
    ///
    /// Fallible because the rspace half is: "there is no root" and "the roots store could not be
    /// read" were the same answer, and a caller acting on "the state is empty" would be acting on an
    /// unreadable store (AUDIT C63's residue).
    async fn is_empty(&self) -> Result<bool, String>;
}

/// The latest + in-progress proposal results (port of `ProposerState`).
///
/// **Law 132 slice.** The slot fields are private. A result is recorded through
/// [`Self::record_result`], a proposal in flight through [`Self::begin_proposal`], and a completed
/// one through [`Self::finish_proposal`]; the API reads the current receiver through
/// [`Self::take_current_proposal`]. The old public fields allowed a caller to set the "latest"
/// result without clearing an in-flight slot (or the reverse), so the state and the proposal it
/// described could disagree.
#[derive(Default)]
pub struct ProposerState {
    latest_propose_result: Option<(ProposeResult, Option<BlockMessage>)>,
    curr_propose_result:
        Option<tokio::sync::oneshot::Receiver<(ProposeResult, Option<BlockMessage>)>>,
}

impl ProposerState {
    /// Record an already-finished outcome when no proposal is in flight.
    pub fn record_result(&mut self, result: (ProposeResult, Option<BlockMessage>)) {
        self.latest_propose_result = Some(result);
    }

    /// Install the receiver for a proposal now starting. The latest result remains readable while
    /// the current one is in flight.
    pub fn begin_proposal(
        &mut self,
        receiver: tokio::sync::oneshot::Receiver<(ProposeResult, Option<BlockMessage>)>,
    ) {
        self.curr_propose_result = Some(receiver);
    }

    /// Complete the in-flight proposal: the result becomes latest and the current slot is cleared
    /// in one transition.
    pub fn finish_proposal(&mut self, result: (ProposeResult, Option<BlockMessage>)) {
        self.latest_propose_result = Some(result);
        self.curr_propose_result = None;
    }

    /// Take the in-flight receiver, if any. Taking it transfers the wait to the caller; the
    /// proposal no longer has a current slot until the caller records its result.
    pub fn take_current_proposal(
        &mut self,
    ) -> Option<tokio::sync::oneshot::Receiver<(ProposeResult, Option<BlockMessage>)>> {
        self.curr_propose_result.take()
    }

    /// The latest finished result, for the API fallback when no proposal is in flight.
    pub fn latest_result_cloned(&self) -> Option<(ProposeResult, Option<BlockMessage>)> {
        self.latest_propose_result.clone()
    }

    /// Whether a proposal is currently in flight.
    pub fn proposal_in_flight(&self) -> bool {
        self.curr_propose_result.is_some()
    }
}

/// The concrete block state manager (port of `BlockStateManagerImpl`).
pub struct BlockStateManagerImpl {
    #[allow(dead_code)] // reserved for the remaining StateManager methods
    block_store: BlockStore,
    block_dag_storage: Arc<dyn BlockDagStorage>,
}

impl BlockStateManagerImpl {
    pub fn new(block_store: BlockStore, block_dag_storage: Arc<dyn BlockDagStorage>) -> Self {
        BlockStateManagerImpl {
            block_store,
            block_dag_storage,
        }
    }
}

#[async_trait]
impl BlockStateManager for BlockStateManagerImpl {
    async fn is_empty(&self) -> bool {
        let dag = self.block_dag_storage.get_representation().await;
        dag.topo_sort(0, Some(1))
            .map(|v| v.is_empty())
            .unwrap_or(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn block_state_status_is_unit() {
        assert_eq!(BlockStateStatus::default(), BlockStateStatus);
    }

    #[test]
    fn proposer_state_defaults_to_none() {
        let state = ProposerState::default();
        assert!(state.latest_result_cloned().is_none());
        assert!(!state.proposal_in_flight());
    }
}
