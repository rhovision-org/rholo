//! The outbox worker's window onto **finalized consensus state** (#688 A6/D6).
//!
//! The native history reader is keyed-read only — there is no prefix iteration — so discovery is
//! driven by the per-block index leaf the system process writes. The worker scans the trailing
//! `window` heights of the finalized tip, takes every block at those heights that is in the tip's
//! `seen` closure, and reads that block's index at the **tip's** post-state root. Native state
//! accumulates and outbox leaves are never deleted, so an ancestor's index leaf is readable there.
//!
//! Scanning a window rather than advancing a monotone cursor is deliberate: finality here is
//! monotone at the *block* level, not at the height level, and a block below the current tip can be
//! finalized later when two branches merge. Re-scanning is safe because the delivery ledger is keyed
//! by operation key.

use std::collections::BTreeMap;
use std::sync::Arc;

use async_trait::async_trait;

use rchain_block_storage::dag::dag_storage::BlockDagStorage;
use rchain_crypto::hash::blake2b256_hash::Blake2b256Hash;
use rchain_models::block_hash::BlockHash;
use rchain_rholang::outbox::{decode_entry, decode_index, entry_key, index_key};
use rchain_rspace::native_store::PREFIX_OUTBOX;
use rchain_shared::refined::BlockHeight;

use crate::outbox::{CommittedIntent, OutboxScan, OutboxSource};
use crate::runtime_manager::RuntimeManager;

/// The real source: the primary shard's runtime manager and DAG.
pub struct RuntimeOutboxSource {
    runtime: Arc<RuntimeManager>,
    dag: Arc<dyn BlockDagStorage>,
}

impl RuntimeOutboxSource {
    pub fn new(runtime: Arc<RuntimeManager>, dag: Arc<dyn BlockDagStorage>) -> Self {
        RuntimeOutboxSource { runtime, dag }
    }
}

#[async_trait]
impl OutboxSource for RuntimeOutboxSource {
    async fn scan(&self, window: usize) -> Result<OutboxScan, String> {
        let representation = self.dag.get_representation().await;
        let Some(tip) = representation.last_finalized_block_hash() else {
            return Ok(OutboxScan {
                tip_height: -1,
                tip_block: [0u8; 32],
                entries: Vec::new(),
            });
        };
        let tip_msg = representation
            .dag_message_state
            .msg_map
            .get(&tip)
            .ok_or_else(|| "outbox scan: the finalized tip has no DAG message".to_string())?;
        let tip_height = i64::from(tip_msg.height);
        let metadata = self
            .dag
            .lookup(&tip)
            .await?
            .ok_or_else(|| "outbox scan: the finalized tip has no metadata".to_string())?;
        let root = Blake2b256Hash::from_byte_array(metadata.post_state_hash.as_bytes());
        let reader = self
            .runtime
            .get_history_repo()
            .get_history_reader(root)
            .await;

        let window = i64::try_from(window).unwrap_or(i64::MAX);
        let start = tip_height.saturating_sub(window).max(0);
        let mut entries: BTreeMap<[u8; 32], CommittedIntent> = BTreeMap::new();

        for height in start..=tip_height {
            let Ok(height) = BlockHeight::try_from(height) else {
                continue;
            };
            let Some(blocks) = representation.height_map.get(&height) else {
                continue;
            };
            for block in blocks {
                // `seen` includes the tip and every ancestor. A block outside it is not finalized,
                // whatever its height.
                if !tip_msg.seen.contains(block) {
                    continue;
                }
                let Some(msg) = representation.dag_message_state.msg_map.get(block) else {
                    continue;
                };
                let block_height = i64::from(msg.height);
                let sender = msg.sender.as_bytes();
                let seq = i64::from(msg.sender_seq);
                let Some(bytes) = reader
                    .get_native(PREFIX_OUTBOX, index_key(block_height, sender, seq))
                    .await
                    .map_err(|e| e.to_string())?
                else {
                    continue;
                };
                let index = decode_index(&bytes, block_height, sender, seq)?;
                for op_key in index.ops {
                    let Some(entry_bytes) = reader
                        .get_native(PREFIX_OUTBOX, entry_key(&op_key))
                        .await
                        .map_err(|e| e.to_string())?
                    else {
                        return Err(format!(
                            "outbox scan: block {} lists an operation with no entry",
                            block.to_hex()
                        ));
                    };
                    let entry = decode_entry(&entry_bytes, &op_key)?;
                    entries.insert(
                        op_key,
                        CommittedIntent {
                            op_key,
                            block_hash: *block.as_bytes(),
                            entry,
                        },
                    );
                }
            }
        }

        Ok(OutboxScan {
            tip_height,
            tip_block: *tip.as_bytes(),
            entries: entries.into_values().collect(),
        })
    }

    async fn is_finalized(&self, block_hash: &[u8; 32]) -> Result<bool, String> {
        let representation = self.dag.get_representation().await;
        let Some(tip) = representation.last_finalized_block_hash() else {
            return Ok(false);
        };
        let Some(tip_msg) = representation.dag_message_state.msg_map.get(&tip) else {
            return Ok(false);
        };
        Ok(tip_msg.seen.contains(&BlockHash::from_slice(block_hash)))
    }
}
