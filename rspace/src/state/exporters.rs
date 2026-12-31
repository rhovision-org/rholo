//! Disk export of the tuple-space state (port of `RSpaceExporterItems.scala` +
//! `RSpaceExporterDisk.scala`).
//!
//! `get_history_and_data` combines the `TrieExporter` primitives into a resumable chunk, and
//! `write_to_disk` drains chunks into two byte stores (history + cold). The LMDB-backed stores are
//! constructed by the caller (see `rchain_shared::lmdb::LmdbStoreManager`); these functions are
//! synchronous, matching the synchronous `TrieExporter`/`KeyValueStore` abstraction.

use rchain_crypto::hash::blake2b256_hash::Blake2b256Hash;
use rchain_shared::state::TrieNode;
use rchain_shared::store::KeyValueStore;

use crate::state::{validate_state_items, EmptyHistoryException, RSpaceExporter, StoreItems};

/// Export one chunk of history + data items and the resume path (port of
/// `RSpaceExporterItems.getHistoryAndData`).
pub fn get_history_and_data<E: RSpaceExporter>(
    exporter: &E,
    start_path: &[(Blake2b256Hash, Option<u8>)],
    skip: usize,
    take: usize,
) -> Result<
    (
        StoreItems<Blake2b256Hash, Vec<u8>>,
        StoreItems<Blake2b256Hash, Vec<u8>>,
    ),
    String,
> {
    // The reads are fallible: a store that cannot be read is not "no nodes" — that flatten turned a
    // store error into `EmptyHistoryException` here (AUDIT C63).
    let nodes = exporter.get_nodes(start_path, skip, take)?;
    let last = nodes
        .last()
        .cloned()
        .ok_or_else(|| EmptyHistoryException.to_string())?;

    let (leafs, non_leafs): (Vec<TrieNode<Blake2b256Hash>>, Vec<TrieNode<Blake2b256Hash>>) =
        nodes.into_iter().partition(|n| n.is_leaf);

    // Keep the walk order: the joiner validates the received key lists against its own traversal
    // in walk order (`validate_page_items`), so sorting the keys here would refuse a valid
    // multi-leaf page whenever the hash order differs from the walk order.
    let history_keys: Vec<Blake2b256Hash> = non_leafs.into_iter().map(|n| n.hash).collect();
    let data_keys: Vec<Blake2b256Hash> = leafs.into_iter().map(|n| n.hash).collect();

    let history_items = exporter.get_history_items(&history_keys, |b: &[u8]| b.to_vec())?;
    let data_items = exporter.get_data_items(&data_keys, |b: &[u8]| b.to_vec())?;

    let mut last_path = last.path;
    last_path.push((last.hash, None));

    Ok((
        StoreItems {
            items: history_items,
            last_path: last_path.clone(),
        },
        StoreItems {
            items: data_items,
            last_path,
        },
    ))
}

/// Per-item framing overhead counted against the page byte budget (Law 134's `groupBytes` model:
/// the serialized item plus a fixed per-item cost).
pub const STORE_ITEM_OVERHEAD_BYTES: u64 = 32;

/// A byte-bounded page (Law 134/135): the history and data items, the number of walk nodes the page
/// holds (`page_take`; 0 means "the request's take"), and whether data items were deferred.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BoundedPage {
    pub history: StoreItems<Blake2b256Hash, Vec<u8>>,
    pub data: StoreItems<Blake2b256Hash, Vec<u8>>,
    pub page_take: i32,
    pub deferred: bool,
}

fn page_items_for_take<E: RSpaceExporter>(
    exporter: &E,
    start_path: &[(Blake2b256Hash, Option<u8>)],
    skip: usize,
    take: usize,
) -> Result<
    (
        u64,
        Vec<(Blake2b256Hash, Vec<u8>)>,
        Vec<(Blake2b256Hash, Vec<u8>)>,
        Vec<(Blake2b256Hash, Option<u8>)>,
    ),
    String,
> {
    let nodes = exporter.get_nodes(start_path, skip, take)?;
    let last = nodes
        .last()
        .cloned()
        .ok_or_else(|| EmptyHistoryException.to_string())?;

    let (leafs, non_leafs): (Vec<TrieNode<Blake2b256Hash>>, Vec<TrieNode<Blake2b256Hash>>) =
        nodes.into_iter().partition(|n| n.is_leaf);

    // Keep the walk order: the joiner validates the received key lists against its own traversal
    // in walk order (`validate_page_items`), so sorting the keys here would refuse a valid
    // multi-leaf page whenever the hash order differs from the walk order.
    let history_keys: Vec<Blake2b256Hash> = non_leafs.into_iter().map(|n| n.hash).collect();
    let data_keys: Vec<Blake2b256Hash> = leafs.into_iter().map(|n| n.hash).collect();

    let history_items = exporter.get_history_items(&history_keys, |b: &[u8]| b.to_vec())?;
    let data_items = exporter.get_data_items(&data_keys, |b: &[u8]| b.to_vec())?;
    let bytes: u64 = history_items
        .iter()
        .chain(data_items.iter())
        .map(|(_, v)| v.len() as u64 + STORE_ITEM_OVERHEAD_BYTES)
        .sum();

    // The continuation path exactly as `traverse_history` produced it: empty when the walk
    // finished (no continuation), the root-anchored resume path when the take cut stopped short.
    // (Appending the last hash when the path is empty turned a finished page into a non-empty
    // "continuation" the requester chased for ever.)
    let last_path = last.path;
    Ok((bytes, history_items, data_items, last_path))
}

/// **Law 134/135 — a byte-bounded export page.** The largest prefix of the walk (by the exporter's
/// own `take`, cut at a node boundary) whose bytes fit `max_bytes`, always at least one node; its
/// `page_take` is returned so the joiner validates the prefix with the page's own count (Law 134b).
/// `max_bytes == 0` keeps the legacy count-only page (`page_take == 0`, `deferred == false`).
pub fn get_history_and_data_within<E: RSpaceExporter>(
    exporter: &E,
    start_path: &[(Blake2b256Hash, Option<u8>)],
    skip: usize,
    take: usize,
    max_bytes: u64,
) -> Result<BoundedPage, String> {
    if max_bytes == 0 {
        let (_, history_items, data_items, last_path) =
            page_items_for_take(exporter, start_path, skip, take)?;
        return Ok(BoundedPage {
            history: StoreItems {
                items: history_items,
                last_path: last_path.clone(),
            },
            data: StoreItems {
                items: data_items,
                last_path,
            },
            page_take: 0,
            deferred: false,
        });
    }
    // Find the largest k in 1..=take whose page fits the budget (monotone in k: more nodes means
    // more or equal items). The first node is always included so the walk makes progress.
    let (total_bytes, h, d, lp) = page_items_for_take(exporter, start_path, skip, take)?;
    let (best, history_items, data_items, last_path) = if total_bytes <= max_bytes || take <= 1 {
        (take, h, d, lp)
    } else {
        // The first node is always included: start from the k = 1 page (even if it alone exceeds
        // the budget), then binary-search the largest k in 2..=take-1 that fits.
        let (_, mut bh, mut bd, mut blp) = page_items_for_take(exporter, start_path, skip, 1)?;
        let mut best = 1usize;
        let mut lo = 2usize;
        let mut hi = take - 1;
        while lo <= hi {
            let mid = (lo + hi) / 2;
            let (bytes, mh, md, mlp) = page_items_for_take(exporter, start_path, skip, mid)?;
            if bytes <= max_bytes {
                best = mid;
                bh = mh;
                bd = md;
                blp = mlp;
                lo = mid + 1;
            } else {
                hi = mid - 1;
            }
        }
        (best, bh, bd, blp)
    };
    Ok(BoundedPage {
        history: StoreItems {
            items: history_items,
            last_path: last_path.clone(),
        },
        data: StoreItems {
            items: data_items,
            last_path,
        },
        page_take: best as i32,
        deferred: false,
    })
}

/// **Law 135a — defer the largest data items** until the page fits `max_bytes`, recording nothing
/// implicitly: the caller marks `deferred` and the joiner derives the deferred keys from the walk
/// (every walk leaf not among the inline data items). History items are never deferred. Returns
/// whether any data item was deferred.
pub fn defer_large_values(page: &mut BoundedPage, max_bytes: u64) -> bool {
    if max_bytes == 0 {
        return false;
    }
    let item_bytes =
        |(_, v): &(Blake2b256Hash, Vec<u8>)| v.len() as u64 + STORE_ITEM_OVERHEAD_BYTES;
    let history_bytes: u64 = page.history.items.iter().map(item_bytes).sum();
    let sizes: Vec<u64> = page.data.items.iter().map(item_bytes).collect();
    let mut total = history_bytes + sizes.iter().sum::<u64>();
    if total <= max_bytes {
        return false;
    }
    // Drop the largest data items until the page fits — but keep the surviving items in **walk
    // order**: the joiner compares the received data keys against its own traversal order
    // (`validate_page_items`), so sorting the page in place would refuse a valid deferred page.
    let mut order: Vec<(usize, u64)> = sizes.into_iter().enumerate().collect();
    order.sort_by_key(|(_, b)| std::cmp::Reverse(*b));
    let mut drop = vec![false; page.data.items.len()];
    for (i, b) in order {
        if total <= max_bytes {
            break;
        }
        drop[i] = true;
        total -= b;
    }
    let mut idx = 0;
    page.data.items.retain(|_| {
        let skipped = drop[idx];
        idx += 1;
        !skipped
    });
    page.deferred = true;
    true
}

/// **Law 135b — one part of a deferred value.** Returns `(content, size)` for the part at `offset`
/// of at most `max_bytes` bytes. A missing leaf is a `MissingNode`-style error, as f1r3node's
/// `get_value_part`; an offset/size outside the value is refused by name.
pub fn get_value_part<E: RSpaceExporter>(
    exporter: &E,
    key: Blake2b256Hash,
    offset: u64,
    max_bytes: u64,
) -> Result<(Vec<u8>, u64), String> {
    let items = exporter.get_data_items(&[key], |b: &[u8]| b.to_vec())?;
    let Some((_, mut value)) = items.into_iter().next() else {
        return Err(format!("Export error: deferred value {key:#?} not found"));
    };
    let size = value.len() as u64;
    if max_bytes == 0 || offset >= size {
        return Err(format!(
            "Export error: no part of at most {max_bytes} bytes at offset {offset} of a value of {size} bytes"
        ));
    }
    let end = offset.saturating_add(max_bytes).min(size) as usize;
    let start = offset as usize;
    value.truncate(end);
    value.drain(..start);
    Ok((value, size))
}

/// Export the whole state from `root` into two byte stores in `chunk_size` chunks (port of
/// `RSpaceExporterDisk.writeToDisk`). The `history_store`/`data_store` are the LMDB-backed stores
/// (or any `KeyValueStore`) opened by the caller.
pub fn write_to_disk<E: RSpaceExporter>(
    exporter: &E,
    root: Blake2b256Hash,
    history_store: &mut dyn KeyValueStore,
    data_store: &mut dyn KeyValueStore,
    chunk_size: usize,
) -> Result<(), String> {
    let mut start_path: Vec<(Blake2b256Hash, Option<u8>)> = vec![(root, None)];
    loop {
        let (history, data) = get_history_and_data(exporter, &start_path, 0, chunk_size)?;

        // Validate the chunk against the trie (re-reads the target history store).
        {
            let hs: &dyn KeyValueStore = &*history_store;
            // A read of the *target* store: its failure must not become `None`, which the validation
            // would then report as `"History items are corrupted."` — a verdict about the peer's
            // chunk for a store that is merely unreadable (U11).
            let get_from_history = |k: &Blake2b256Hash| -> Result<Option<Vec<u8>>, String> {
                Ok(hs
                    .get(&[k.to_byte_array().to_vec()])?
                    .into_iter()
                    .next()
                    .flatten())
            };
            validate_state_items(
                &history.items,
                &data.items,
                &start_path,
                chunk_size as i32,
                0,
                &get_from_history,
            )
            .map_err(|e| e.to_string())?;
        }

        // Write history + data items (parallel in the Scala, sequential here).
        let history_pairs: Vec<(Vec<u8>, Vec<u8>)> = history
            .items
            .iter()
            .map(|(k, v)| (k.to_byte_array().to_vec(), v.clone()))
            .collect();
        history_store.put(history_pairs)?;

        let data_pairs: Vec<(Vec<u8>, Vec<u8>)> = data
            .items
            .iter()
            .map(|(k, v)| (k.to_byte_array().to_vec(), v.clone()))
            .collect();
        data_store.put(data_pairs)?;

        let received = history.items.len();
        if received < chunk_size {
            return Ok(());
        }
        start_path = history.last_path;
    }
}

/// Open the `history`/`cold` LMDB environments under `dir` and drain the exporter's whole state to
/// them (port of `RSpaceExporterDisk.writeToDisk`'s store-opening wrapper; the chunked drain is
/// [`write_to_disk`]). Gated behind the `lmdb` feature.
#[cfg(feature = "lmdb")]
pub fn write_to_disk_dir<E: RSpaceExporter>(
    exporter: &E,
    dir: &std::path::Path,
    chunk_size: usize,
) -> Result<(), String> {
    use rchain_shared::lmdb::LmdbStoreManager;

    // "No root" (an empty state) and "the roots store could not be read" were the same `None`
    // (AUDIT C63).
    let root = exporter
        .get_root()?
        .ok_or_else(|| "exporter has no root to export".to_string())?;
    let history_manager = LmdbStoreManager::new(&dir.join("history"), 10 * 1024 * 1024 * 1024)?;
    let cold_manager = LmdbStoreManager::new(&dir.join("cold"), 10 * 1024 * 1024 * 1024)?;
    let mut history_store = history_manager.store_sync("db")?;
    let mut data_store = cold_manager.store_sync("db")?;
    write_to_disk(
        exporter,
        root,
        &mut *history_store,
        &mut *data_store,
        chunk_size,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use rchain_shared::state::TrieExporter;
    use rchain_shared::store::InMemoryKeyValueStore;

    use crate::state::instances::RSpaceExporterStore;

    fn leaf_hash() -> Blake2b256Hash {
        Blake2b256Hash::from_bytes([0x42; 32])
    }
    fn root_hash() -> Blake2b256Hash {
        Blake2b256Hash::from_bytes([0x24; 32])
    }

    struct MockExporter;
    impl TrieExporter<Blake2b256Hash> for MockExporter {
        fn get_nodes(
            &self,
            _start_path: &[(Blake2b256Hash, Option<u8>)],
            _skip: usize,
            _take: usize,
        ) -> Result<Vec<TrieNode<Blake2b256Hash>>, String> {
            Ok(vec![
                TrieNode {
                    hash: leaf_hash(),
                    is_leaf: true,
                    path: vec![],
                },
                TrieNode {
                    hash: root_hash(),
                    is_leaf: false,
                    path: vec![(root_hash(), None)],
                },
            ])
        }
        fn get_history_items<Value>(
            &self,
            keys: &[Blake2b256Hash],
            from_buffer: impl Fn(&[u8]) -> Value,
        ) -> Result<Vec<(Blake2b256Hash, Value)>, String> {
            Ok(keys.iter().map(|k| (*k, from_buffer(&[1u8]))).collect())
        }
        fn get_data_items<Value>(
            &self,
            keys: &[Blake2b256Hash],
            from_buffer: impl Fn(&[u8]) -> Value,
        ) -> Result<Vec<(Blake2b256Hash, Value)>, String> {
            Ok(keys.iter().map(|k| (*k, from_buffer(&[2u8]))).collect())
        }
    }
    impl RSpaceExporter for MockExporter {
        fn get_root(&self) -> Result<Option<Blake2b256Hash>, String> {
            Ok(None)
        }

        fn is_known_root(&self, _root: &Blake2b256Hash) -> Result<bool, String> {
            Ok(true)
        }
    }

    /// A `KeyValueStore` whose every operation fails, so a store error is observable as one.
    struct FailingStore;

    impl KeyValueStore for FailingStore {
        fn get(&self, _keys: &[Vec<u8>]) -> Result<Vec<Option<Vec<u8>>>, String> {
            Err("the store is down".to_string())
        }
        fn put(&mut self, _pairs: Vec<(Vec<u8>, Vec<u8>)>) -> Result<(), String> {
            Err("the store is down".to_string())
        }
        fn delete(&mut self, _keys: &[Vec<u8>]) -> Result<usize, String> {
            Err("the store is down".to_string())
        }
        fn entries(&self) -> Result<Vec<(Vec<u8>, Vec<u8>)>, String> {
            Err("the store is down".to_string())
        }
    }

    /// **A store that cannot be read is not an empty history.**
    ///
    /// `get_history_and_data` reads its chunk through `TrieExporter::get_nodes`, whose store-backed
    /// implementation flattened a store error into "no nodes" — so the caller's `nodes.last()`
    /// answered `None` and the *verdict* named the wrong thing: `EmptyHistoryException`, i.e. "this
    /// state has no history", for a state whose store is momentarily unreadable. The oracle's
    /// exporter is `F`-shaped (`RSpaceExporter.scala:15,29`), so the port is flattening a channel
    /// that exists (AUDIT C53's class in a consumer; U11).
    ///
    /// Falsifier in its pre-fix (witnessing) form: the misleading verdict is asserted as the defect,
    /// and `exporters.rs`'s validation closure has the same shape one level down. The post-fix form
    /// asserts that the store's own error comes back.
    #[test]
    fn a_store_error_is_not_an_empty_history() {
        let exporter = RSpaceExporterStore::new(
            Box::new(FailingStore),
            Box::new(FailingStore),
            Box::new(FailingStore),
        );
        // Pre-fix the verdict here was `EmptyHistoryException` — "this state has no history" — and
        // the assertion below failed on that string, which is what made the flatten visible.
        let err = get_history_and_data(&exporter, &[(root_hash(), None)], 0, 10)
            .expect_err("a store that is down must not be reported as an empty history");
        assert!(
            err.contains("the store is down"),
            "the error names the failure, not the state: {err}"
        );
        assert!(
            !err.contains("EmptyHistoryException"),
            "…and not the empty-history verdict: {err}"
        );
    }

    /// **`write_to_disk` validates a chunk before it writes it, and reports a bad one as one.**
    ///
    /// The whole drain — the chunking loop, the validation and the two store writes — had no test at
    /// all, which is most of this file's uncovered region, and this file tops
    /// `spec/COVERAGE-LEDGER.md`'s **by-missed-fraction** ranking at 41.4% (TEST-COVERAGE item 11).
    ///
    /// The fixture is `MockExporter`, whose history bytes (`[1u8]`) do not hash to the key it
    /// declares them under — precisely the shape `validate_state_items` refuses. What the assertion
    /// pins is that the refusal *reaches the caller with its own verdict* rather than being swallowed
    /// and the mismatched chunk written to disk, which for a state-export path is the difference
    /// between a failed sync and a **corrupt one**.
    ///
    /// **What the happy path still needs, recorded rather than attempted**: a chunk that validates is
    /// one whose history bytes encode a real `TrieNode`, and this crate exposes no encoder for one —
    /// the bytes come from the RSpace trie store's own node codec. So the arm above is reachable from
    /// a hand-built fixture and the write-and-loop arm is not, which makes part of this file's
    /// thinness a **fixture gap** rather than an untested-intent gap.
    #[test]
    fn write_to_disk_refuses_a_chunk_whose_hash_does_not_match_its_bytes() {
        let mut history = InMemoryKeyValueStore::default();
        let mut data = InMemoryKeyValueStore::default();
        let err = write_to_disk(&MockExporter, root_hash(), &mut history, &mut data, 10)
            .expect_err("a chunk whose bytes do not hash to its key must be refused");
        assert!(
            err.contains("Trie hash does not match decoded trie"),
            "the verdict names the mismatch: {err}"
        );
    }

    #[test]
    fn get_history_and_data_splits_leafs_and_history() {
        let (history, data) =
            get_history_and_data(&MockExporter, &[(root_hash(), None)], 0, 10).unwrap();
        assert_eq!(history.items, vec![(root_hash(), vec![1u8])]);
        assert_eq!(data.items, vec![(leaf_hash(), vec![2u8])]);
        assert_eq!(
            history.last_path,
            vec![(root_hash(), None), (root_hash(), None)]
        );
    }
}
