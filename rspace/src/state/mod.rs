//! Tuple-space state export/import (port of `rspace/.../state/`).
//!
//! Ported here are the data types, the pure algorithms (`RSpaceExporter.traverseHistory` over
//! `RadixTree.sequentialExport`, and `RSpaceImporter.validateStateItems`), the store-backed
//! instances (`RSpaceExporterStore`/`RSpaceImporterStore`/`RSpaceStateManagerImpl`), and the disk
//! exporter (`RSpaceExporterDisk.writeToDisk` in `exporters`). The foundational
//! `TrieExporter`/`TrieNode`/`TrieImporter`/`StateManager` abstractions live in `rchain_shared::state`.

use std::collections::BTreeMap;
use std::fmt;

use rchain_crypto::hash::blake2b256_hash::Blake2b256Hash;
use rchain_shared::state::{StateManager, TrieExporter, TrieImporter, TrieNode};

use crate::history::export::{sequential_export, ExportDataSettings};
use crate::history::key_segment::KeySegment;

pub mod exporters;
pub mod instances;

/// Export skip/take counters (port of `RSpaceExporter.Counter`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Counter {
    pub skip: usize,
    pub take: usize,
}

/// Raised when the history is empty (port of `RSpaceExporter.EmptyHistoryException`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EmptyHistoryException;

impl fmt::Display for EmptyHistoryException {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "EmptyHistoryException")
    }
}

impl std::error::Error for EmptyHistoryException {}

/// A state-validation failure (port of `RSpaceImporter.StateValidationError`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StateValidationError(pub String);

impl fmt::Display for StateValidationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "StateValidationError: {}", self.0)
    }
}

impl std::error::Error for StateValidationError {}

/// A chunk of exported items plus the path of the last item (port of
/// `RSpaceExporterItems.StoreItems`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoreItems<KeyHash, Value> {
    pub items: Vec<(KeyHash, Value)>,
    pub last_path: Vec<(KeyHash, Option<u8>)>,
}

/// Format a `(hash, index)` path for pretty printing (port of `RSpaceExporter.pathPretty`).
pub fn path_pretty(path: &(Blake2b256Hash, Option<u8>)) -> String {
    let (hash, idx) = path;
    let idx_str = match idx {
        None => "--".to_string(),
        Some(i) => format!("{:02x}", i & 0xff),
    };
    let hash_hex: String = hash
        .as_bytes()
        .iter()
        .take(4)
        .map(|b| format!("{:02x}", b))
        .collect();
    format!("{}:{}", idx_str, hash_hex)
}

/// Decode the last-exported prefix from its 5-hash encoding (port of `createLastPrefix`).
///
/// The input is a peer-supplied resume path, so malformed shapes are an `Err`, not a panic.
fn create_last_prefix(prefix_seq: &[Blake2b256Hash]) -> Result<Option<KeySegment>, String> {
    if prefix_seq.is_empty() {
        return Ok(None);
    }
    if prefix_seq.len() < 5 {
        return Err("Invalid path during export: expected 5 prefix hashes.".to_string());
    }
    let size_prefix = prefix_seq[0].as_bytes()[0] as usize;
    let mut prefix128 = Vec::with_capacity(128);
    for i in 0..4 {
        prefix128.extend_from_slice(prefix_seq[1 + i].as_bytes());
    }
    // The **checked constructor** is the boundary here, not a hand-written bound. A `KeySegment` is
    // at most 127 bytes — the Scala's own `require(bv.size <= 127)` on `KeySegment.apply`, and the
    // radix encoder's 7-bit size field (`radix_tree.rs:121`'s `second & 0x7F`) — and this port of
    // `KeySegment(prefix128.take(sizePrefix))` used to accept a peer-supplied 128: one byte over,
    // which the encoder then silently truncates to *zero*, dropping the whole prefix and
    // desynchronizing the restored tree. `get` bounds the slice too, so a size past `prefix128` is
    // refused rather than sliced out of range. Refused, not panicked, because that is this input's
    // documented stance ("the input is a peer-supplied resume path, so malformed shapes are an `Err`,
    // not a panic") — where the Scala reaches its `require` and throws.
    let Some(bytes) = prefix128.get(..size_prefix) else {
        return Err(format!(
            "Invalid path during export: prefix size {size_prefix} exceeds 127."
        ));
    };
    Ok(Some(
        KeySegment::try_from(bytes.to_vec())
            .map_err(|e| format!("Invalid path during export: {e}"))?,
    ))
}

/// Build leaf/history `TrieNode`s from their hashes (port of `constructNodes`).
fn construct_nodes(
    leaf_keys: Vec<Blake2b256Hash>,
    node_keys: Vec<Blake2b256Hash>,
) -> Vec<TrieNode<Blake2b256Hash>> {
    let mut out = Vec::with_capacity(leaf_keys.len() + node_keys.len());
    for k in leaf_keys {
        out.push(TrieNode {
            hash: k,
            is_leaf: true,
            path: Vec::new(),
        });
    }
    for k in node_keys {
        out.push(TrieNode {
            hash: k,
            is_leaf: false,
            path: Vec::new(),
        });
    }
    out
}

/// Encode the last-exported prefix as the 6-hash path used to resume export (port of
/// `constructLastPath`).
fn construct_last_path(
    last_prefix: &[u8],
    root_hash: Blake2b256Hash,
) -> Vec<(Blake2b256Hash, Option<u8>)> {
    let prefix_size = last_prefix.len();
    let mut size_array = [0u8; 32];
    size_array[0] = prefix_size as u8;
    let mut prefix128_array = [0u8; 128];
    prefix128_array[..prefix_size].copy_from_slice(last_prefix);

    vec![
        (root_hash, None),
        (Blake2b256Hash::from_byte_array(&size_array), None),
        (
            Blake2b256Hash::from_byte_array(&prefix128_array[0..32]),
            None,
        ),
        (
            Blake2b256Hash::from_byte_array(&prefix128_array[32..64]),
            None,
        ),
        (
            Blake2b256Hash::from_byte_array(&prefix128_array[64..96]),
            None,
        ),
        (
            Blake2b256Hash::from_byte_array(&prefix128_array[96..128]),
            None,
        ),
    ]
}

/// Walk the trie and convert the exported nodes into path-indexed `TrieNode`s (port of
/// `RSpaceExporter.traverseHistory`).
pub fn traverse_history(
    start_path: &[(Blake2b256Hash, Option<u8>)],
    skip: i32,
    take: i32,
    get_from_history: &dyn Fn(&Blake2b256Hash) -> Result<Option<Vec<u8>>, String>,
) -> Result<Vec<TrieNode<Blake2b256Hash>>, String> {
    let settings = ExportDataSettings {
        flag_node_prefixes: false,
        flag_node_keys: true,
        flag_node_values: false,
        flag_leaf_prefixes: false,
        flag_leaf_values: true,
    };

    if start_path.is_empty() {
        return Ok(Vec::new());
    }

    let path_seq: Vec<Blake2b256Hash> = start_path.iter().map(|(h, _)| *h).collect();
    let root_hash = path_seq[0];
    let last_prefix = create_last_prefix(&path_seq[1..])?;

    let (data, new_last_prefix_opt) = sequential_export(
        root_hash,
        last_prefix,
        skip,
        take,
        get_from_history,
        &settings,
    )?;

    let node_keys = data.node_keys.clone();
    let leaf_keys = data.leaf_values.clone();
    let mut nodes = construct_nodes(leaf_keys, node_keys);
    // **Lossless (Law 134a).** The old construction popped the last entry unconditionally and
    // re-added the last history node only when `node_keys` was non-empty: a walk ending in leaves
    // lost its last leaf (the shared port bug f1r3node tracks as #1335). Keep every emitted node
    // and attach the continuation path to the last one — the last history node when there is one,
    // otherwise the last leaf.
    let last_path = match new_last_prefix_opt {
        Some(prefix) => construct_last_path(prefix.as_bytes(), root_hash),
        None => Vec::new(),
    };
    if let Some(last) = nodes.last_mut() {
        last.path = last_path;
    }
    Ok(nodes)
}

/// Resolve the page's own node count (Law 134b). `page_take == 0` means "the request's take"
/// (f1r3node `RSpaceImporterInstance::page_take`); a value outside `1..=request_take` is refused.
pub fn resolve_page_take(request_take: i32, page_take: i32) -> Result<i32, StateValidationError> {
    match page_take {
        0 => Ok(request_take),
        t if (1..=request_take).contains(&t) => Ok(t),
        _ => Err(StateValidationError(format!(
            "Page take {page_take} is outside the requested page size {request_take}."
        ))),
    }
}

/// Validate a chunk of exported history/data items against the trie (port of
/// `RSpaceImporter.validateStateItems`).
/// The oracle's `validateStateItems` takes `getFromHistory: KeyHash => F[Option[ByteVector]]`
/// (`RSpaceImporter.scala`), so "the target store could not be read" and "the node is absent" are
/// different inputs — and without the distinction a store error makes the traversal come up short and
/// the verdict names the peer's data: `"History items are corrupted."` (AUDIT C63). The reader is
/// therefore fallible here too.
pub fn validate_state_items(
    history_items: &[(Blake2b256Hash, Vec<u8>)],
    data_items: &[(Blake2b256Hash, Vec<u8>)],
    start_path: &[(Blake2b256Hash, Option<u8>)],
    chunk_size: i32,
    skip: i32,
    get_from_history: &dyn Fn(&Blake2b256Hash) -> Result<Option<Vec<u8>>, String>,
) -> Result<(), StateValidationError> {
    validate_page_items(
        history_items,
        data_items,
        start_path,
        chunk_size,
        0,
        skip,
        get_from_history,
        false,
    )
    .map(|_| ())
}

/// **Law 134b / 135a.** Validate a page with its own node count (`page_take`; 0 = the request's
/// `take`) and, when `deferred_data` is set, accept a page whose inline data items are a subset of
/// the walk's leaves — returning the missing leaf keys as the deferred list. Without the flag the
/// inline data keys must equal the walk's leaf keys exactly (the legacy rule).
///
/// Returns the deferred data keys (empty unless `deferred_data` is set).
#[allow(clippy::too_many_arguments)]
pub fn validate_page_items(
    history_items: &[(Blake2b256Hash, Vec<u8>)],
    data_items: &[(Blake2b256Hash, Vec<u8>)],
    start_path: &[(Blake2b256Hash, Option<u8>)],
    chunk_size: i32,
    page_take: i32,
    skip: i32,
    get_from_history: &dyn Fn(&Blake2b256Hash) -> Result<Option<Vec<u8>>, String>,
    deferred_data: bool,
) -> Result<Vec<Blake2b256Hash>, StateValidationError> {
    let take = resolve_page_take(chunk_size, page_take)?;
    let received = history_items.len() as i32;
    let is_end = received < chunk_size;
    if !(received == chunk_size || is_end) {
        return Err(StateValidationError(format!(
            "Input size of history items is not valid. Expected chunk size {chunk_size}, received {received}."
        )));
    }

    // Validate tries from the received history items, building the received-node map.
    let mut trie_map: BTreeMap<Blake2b256Hash, Vec<u8>> = BTreeMap::new();
    for (hash, trie_bytes) in history_items {
        let trie_hash = Blake2b256Hash::create(trie_bytes);
        if hash != &trie_hash {
            return Err(StateValidationError(format!(
                "Trie hash does not match decoded trie, key: {}, decoded: {}.",
                hash.to_hex(),
                trie_hash.to_hex()
            )));
        }
        trie_map.insert(trie_hash, trie_bytes.clone());
    }

    let get_node = |hash: &Blake2b256Hash| -> Result<Option<Vec<u8>>, String> {
        match trie_map.get(hash) {
            Some(bytes) => Ok(Some(bytes.clone())),
            None => get_from_history(hash),
        }
    };

    let nodes =
        traverse_history(start_path, skip, take, &get_node).map_err(StateValidationError)?;

    let mut data_keys = Vec::new();
    let mut history_keys = Vec::new();
    for node in &nodes {
        if node.is_leaf {
            data_keys.push(node.hash);
        } else {
            history_keys.push(node.hash);
        }
    }

    let history_items_keys: Vec<Blake2b256Hash> = history_items.iter().map(|(h, _)| *h).collect();
    if history_items_keys != history_keys {
        return Err(StateValidationError(
            "History items are corrupted.".to_string(),
        ));
    }
    let data_items_keys: Vec<Blake2b256Hash> = data_items.iter().map(|(h, _)| *h).collect();
    if deferred_data {
        // Every inline data key must be a leaf of the walk; the rest are deferred (Law 135a).
        if !data_items_keys.iter().all(|k| data_keys.contains(k)) {
            return Err(StateValidationError(
                "Data items are corrupted.".to_string(),
            ));
        }
    } else if data_items_keys != data_keys {
        return Err(StateValidationError(
            "Data items are corrupted.".to_string(),
        ));
    }

    // Validate data (leaf) item hashes (the passing ones validate the page; a deferred key is
    // validated when its reassembled value arrives — Law 135b).
    for (hash, value_bytes) in data_items {
        let data_hash = Blake2b256Hash::create(value_bytes);
        if hash != &data_hash {
            return Err(StateValidationError(format!(
                "Data hash does not match decoded data, key: {}, decoded: {}.",
                hash.to_hex(),
                data_hash.to_hex()
            )));
        }
    }

    let mut deferred = Vec::new();
    if deferred_data {
        for k in &data_keys {
            if !data_items_keys.contains(k) && !deferred.contains(k) {
                deferred.push(*k);
            }
        }
    }
    Ok(deferred)
}

/// The rspace exporter (port of `RSpaceExporter`).
pub trait RSpaceExporter: TrieExporter<Blake2b256Hash> {
    /// The current root, if set (port of `getRoot`; `Ok(None)` is the `NoRootError` case).
    ///
    /// **Fallible, because the oracle is**: `def getRoot: F[KeyHash]` (`RSpaceExporter.scala:15`), so
    /// *absence* is `Ok(None)` and an unreadable roots store is `Err`. Flattening them made
    /// `StateManager::is_empty` answer "the state is empty" for a store that merely failed to answer
    /// (AUDIT C63).
    fn get_root(&self) -> Result<Option<Blake2b256Hash>, String>;

    /// **Whether this store holds the trie root `root` and could export it.**
    ///
    /// A multi-shard node fans a `StoreItemsMessageRequest` out to every member, and an export over
    /// a root the member does not hold is an *empty page* (`sequential_export` treats a missing
    /// root as the absence of a state, not as an error). An empty page is exactly what the
    /// requester's validation reads as the end of the walk, so a member answering for a root it
    /// does not own can mark another shard's chunk complete with no state imported. The server
    /// therefore asks this first and drops a request it cannot answer — a state-export answer is a
    /// claim, and a 0-item claim about someone else's root is false.
    ///
    /// The check is **the root node's presence in the history store**, not the roots index: the
    /// lazy empty root and a checkpoint root the trie does not hold can be "known" while the export
    /// over them is empty.
    ///
    /// Fallible for the same reason as [`Self::get_root`]: an unreadable store is `Err`, and must
    /// not be answered as "does not hold it" (which would silently drop a legitimate request) any
    /// more than as "holds it".
    fn is_known_root(&self, root: &Blake2b256Hash) -> Result<bool, String>;
}

/// The rspace state manager (port of `RSpaceStateManager`).
pub trait RSpaceStateManager: StateManager {
    type Exporter: RSpaceExporter;
    type Importer: RSpaceImporter;

    fn exporter(&self) -> &Self::Exporter;
    fn importer(&self) -> &Self::Importer;
}

/// The rspace importer (port of `RSpaceImporter`).
pub trait RSpaceImporter: TrieImporter<Blake2b256Hash> {
    /// One history item, or `Ok(None)` for a hash that is genuinely absent — an unreadable store is
    /// an `Err`. The Scala's is in `F` (`RSpaceImporter.getHistoryItem`), so the port keeps the same
    /// distinction `TrieExporter::get_nodes` states (AUDIT C63).
    fn get_history_item(&self, hash: Blake2b256Hash) -> Result<Option<Vec<u8>>, String>;
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    use crate::history::radix_tree::{empty_node, hash_node, Item};

    /// The resume path is peer-supplied and its `sizePrefix` is a *raw byte*: the segment invariant
    /// caps it at 127 (the encoder writes the size in 7 bits — `radix_tree.rs:121`'s `second & 0x7F` —
    /// so a 128-byte segment is silently truncated to *zero* on the way back out, dropping the prefix
    /// and desynchronizing the restored tree). The port of the Scala's `KeySegment(prefix128.take(sizePrefix))`
    /// bounded it at `> 128`, one byte over: a value the Scala's own `require(bv.size <= 127)`
    /// refuses, and that this port's documented stance refuses with an `Err` rather than a panic.
    ///
    /// Falsifier: with the `> 128` bound restored, this fails — a 128-byte segment comes back `Ok`.
    /// (It once also named putting the total `KeySegment::new` back in place of the checked
    /// constructor; that half is unreachable by construction now — see the type — since the total
    /// constructor no longer exists to put back.)
    #[test]
    fn a_128_byte_resume_prefix_is_refused() {
        let mut hashes = vec![Blake2b256Hash::from_bytes([0u8; 32]); 5];
        hashes[0] = Blake2b256Hash::from_bytes([128u8; 32]);
        assert!(
            create_last_prefix(&hashes).is_err(),
            "a prefix size of 128 is one byte over the segment invariant"
        );

        hashes[0] = Blake2b256Hash::from_bytes([127u8; 32]);
        let segment = create_last_prefix(&hashes)
            .expect("127 fits")
            .expect("a segment of one byte is still a segment");
        assert_eq!(segment.len(), 127);
    }

    fn single_leaf_store() -> (
        HashMap<Blake2b256Hash, Vec<u8>>,
        Blake2b256Hash,
        Blake2b256Hash,
    ) {
        let mut root = empty_node();
        let leaf_hash = Blake2b256Hash::from_bytes([0x42; 32]);
        root[0] = Item::Leaf {
            prefix: KeySegment::try_from(vec![1]).expect("1 byte is at most 127"),
            value: leaf_hash,
        };
        let (root_hash, root_bytes) = hash_node(&root);
        let store = HashMap::from([(root_hash, root_bytes)]);
        (store, root_hash, leaf_hash)
    }

    #[test]
    fn traverse_history_emits_leaf_and_last_node() {
        let (store, root_hash, leaf_hash) = single_leaf_store();
        let get = |h: &Blake2b256Hash| Ok(store.get(h).cloned());
        let nodes = traverse_history(&[(root_hash, None)], 0, 10, &get).unwrap();
        assert_eq!(nodes.len(), 2);
        assert!(nodes[0].is_leaf);
        assert_eq!(nodes[0].hash, leaf_hash);
        assert!(!nodes[1].is_leaf);
        assert_eq!(nodes[1].hash, root_hash);
    }

    /// A single-leaf trie whose leaf value is the hash of `data_value` (so the export/import
    /// round-trip can be validated end-to-end).
    fn leaf_trie(
        data_value: Vec<u8>,
    ) -> (
        HashMap<Blake2b256Hash, Vec<u8>>,
        Blake2b256Hash,
        Vec<u8>,
        Blake2b256Hash,
    ) {
        let data_hash = Blake2b256Hash::create(&data_value);
        let mut root = empty_node();
        root[0] = Item::Leaf {
            prefix: KeySegment::try_from(vec![1]).expect("1 byte is at most 127"),
            value: data_hash,
        };
        let (root_hash, root_bytes) = hash_node(&root);
        let store = HashMap::from([(root_hash, root_bytes.clone())]);
        (store, root_hash, root_bytes, data_hash)
    }

    #[test]
    fn validate_state_items_accepts_valid_round_trip() {
        let data_value = vec![1, 2, 3];
        let (store, root_hash, root_bytes, data_hash) = leaf_trie(data_value.clone());
        let get = |h: &Blake2b256Hash| Ok(store.get(h).cloned());

        let history_items = vec![(root_hash, root_bytes)];
        let data_items = vec![(data_hash, data_value)];
        validate_state_items(
            &history_items,
            &data_items,
            &[(root_hash, None)],
            10,
            0,
            &get,
        )
        .unwrap();
    }

    #[test]
    fn validate_state_items_rejects_corrupted_data() {
        let data_value = vec![1, 2, 3];
        let (store, root_hash, root_bytes, data_hash) = leaf_trie(data_value);
        let get = |h: &Blake2b256Hash| Ok(store.get(h).cloned());

        // The data bytes no longer hash to the claimed `data_hash`.
        let history_items = vec![(root_hash, root_bytes)];
        let data_items = vec![(data_hash, vec![9, 9, 9])];
        assert!(validate_state_items(
            &history_items,
            &data_items,
            &[(root_hash, None)],
            10,
            0,
            &get
        )
        .is_err());
    }
    /// **Law 134a (`a_page_ending_in_leaves_is_lossless`)** — the #1335 shape. A page that resumes
    /// inside the trie and walks only leaves has no history node; the old construction popped the
    /// last entry and re-added a history node only when there was one, dropping the leaf. The walk
    /// must keep it.
    #[test]
    fn a_page_ending_in_leaves_is_lossless() {
        let leaf_hash = Blake2b256Hash::from_bytes([0x42; 32]);
        let mut inner = empty_node();
        inner[0] = Item::Leaf {
            prefix: KeySegment::try_from(vec![2]).expect("1 byte"),
            value: leaf_hash,
        };
        let (inner_hash, inner_bytes) = hash_node(&inner);
        let mut root = empty_node();
        root[0] = Item::NodePtr {
            prefix: KeySegment::try_from(vec![1]).expect("1 byte"),
            ptr: inner_hash,
        };
        let (root_hash, root_bytes) = hash_node(&root);
        let store: HashMap<Blake2b256Hash, Vec<u8>> =
            HashMap::from([(root_hash, root_bytes), (inner_hash, inner_bytes)]);
        let get = |h: &Blake2b256Hash| Ok(store.get(h).cloned());

        // Resume at the inner node's prefix `[0, 1]`: this page visits leaves and no history node.
        let start = construct_last_path(&[0u8, 1u8], root_hash);
        let nodes = traverse_history(&start, 0, 10, &get).unwrap();
        assert_eq!(nodes.len(), 1, "the leaf-only page keeps its leaf");
        assert!(nodes[0].is_leaf);
        assert_eq!(nodes[0].hash, leaf_hash);
    }

    fn trie_for_bounded_pages() -> (
        HashMap<Blake2b256Hash, Vec<u8>>,
        HashMap<Blake2b256Hash, Vec<u8>>,
        Blake2b256Hash,
        Vec<Blake2b256Hash>,
    ) {
        // root (slot 0 -> inner); inner holds two leaves (slot 0 and slot 1). Group 1 = root (no
        // leaves); group 2 = inner with the two leaves.
        let leaf_a = Blake2b256Hash::create(&[1u8, 2, 3]);
        let leaf_b = Blake2b256Hash::create(&[4u8, 5, 6]);
        let mut inner = empty_node();
        inner[0] = Item::Leaf {
            prefix: KeySegment::try_from(vec![0]).expect("1 byte"),
            value: leaf_a,
        };
        inner[1] = Item::Leaf {
            prefix: KeySegment::try_from(vec![1]).expect("1 byte"),
            value: leaf_b,
        };
        let (inner_hash, inner_bytes) = hash_node(&inner);
        let mut root = empty_node();
        root[0] = Item::NodePtr {
            prefix: KeySegment::try_from(vec![9]).expect("1 byte"),
            ptr: inner_hash,
        };
        let (root_hash, root_bytes) = hash_node(&root);
        let history = HashMap::from([(root_hash, root_bytes), (inner_hash, inner_bytes)]);
        let data = HashMap::from([(leaf_a, vec![1u8, 2, 3]), (leaf_b, vec![4u8, 5, 6])]);
        (history, data, root_hash, vec![leaf_a, leaf_b])
    }

    /// **Law 134a/134b (`a_bounded_page_cut_keeps_the_stream_and_the_cursor`)** — a page cut by the
    /// byte budget is a prefix of the walk, its cursor continues strictly after the last included
    /// node, the pages concatenate to the unbounded walk, and the cut page validates only with its
    /// own count.
    #[test]
    fn a_bounded_page_cut_keeps_the_stream_and_the_cursor() {
        use crate::state::exporters::get_history_and_data_within;
        use crate::state::instances::RSpaceExporterStore;
        use rchain_shared::store::{InMemoryKeyValueStore, KeyValueStore};

        let (history_map, data_map, root_hash, leaves) = trie_for_bounded_pages();
        let mut history = InMemoryKeyValueStore::default();
        history
            .put(
                history_map
                    .iter()
                    .map(|(h, v)| (h.to_byte_array().to_vec(), v.clone()))
                    .collect(),
            )
            .unwrap();
        let mut data = InMemoryKeyValueStore::default();
        data.put(
            data_map
                .iter()
                .map(|(h, v)| (h.to_byte_array().to_vec(), v.clone()))
                .collect(),
        )
        .unwrap();
        let roots = InMemoryKeyValueStore::default();
        let exporter = RSpaceExporterStore::new(Box::new(history), Box::new(data), Box::new(roots));

        // A budget that fits the root node alone (page_take = 1).
        let page1 = get_history_and_data_within(&exporter, &[(root_hash, None)], 0, 10, 64)
            .expect("bounded page");
        assert_eq!(page1.page_take, 1, "the cut lands after the root node");
        assert_eq!(page1.history.items.len(), 1);
        assert!(
            page1.data.items.is_empty(),
            "no leaf is emitted with the root alone"
        );
        assert!(
            !page1.history.last_path.is_empty(),
            "the page has a continuation"
        );

        // Resume from the cursor: the rest of the walk carries the inner node and both leaves.
        let page2 =
            get_history_and_data_within(&exporter, &page1.history.last_path, 0, 10, u64::MAX)
                .expect("resumed page");
        assert!(
            page2.history.last_path.is_empty(),
            "a page that finished the walk has no continuation (an appended last hash would make \
             the requester chase a non-existent next page for ever)"
        );
        let mut seen_history: Vec<Blake2b256Hash> =
            page1.history.items.iter().map(|(h, _)| *h).collect();
        seen_history.extend(page2.history.items.iter().map(|(h, _)| *h));
        let mut seen_data: Vec<Blake2b256Hash> = page1.data.items.iter().map(|(h, _)| *h).collect();
        seen_data.extend(page2.data.items.iter().map(|(h, _)| *h));
        assert_eq!(
            seen_data.len(),
            leaves.len(),
            "every leaf is delivered once"
        );
        for l in &leaves {
            assert!(seen_data.contains(l));
        }
        assert_eq!(seen_history.len(), 2, "root and inner node, once each");

        // The cut page validates with its own count (page_take = 1), not with the request's take.
        let get = |h: &Blake2b256Hash| Ok(history_map.get(h).cloned());
        validate_page_items(
            &page1.history.items,
            &page1.data.items,
            &[(root_hash, None)],
            10,
            page1.page_take,
            0,
            &get,
            false,
        )
        .expect("a cut page validates with its own count");
        assert!(
            validate_page_items(
                &page1.history.items,
                &page1.data.items,
                &[(root_hash, None)],
                10,
                0, // the request's take: the mutant validateWithRequestTake
                0,
                &get,
                false,
            )
            .is_err(),
            "validating with the request take rejects the cut page"
        );
    }

    /// **Law 135a (`a_deferred_page_validates_a_data_subset`)** — deferring over-budget data items
    /// keeps the page valid under the deferred rule and returns exactly the removed keys; without
    /// the deferred flag the same page is refused.
    #[test]
    fn a_deferred_page_validates_a_data_subset() {
        use crate::state::exporters::{
            defer_large_values, get_history_and_data_within, STORE_ITEM_OVERHEAD_BYTES,
        };
        use crate::state::instances::RSpaceExporterStore;
        use rchain_shared::store::{InMemoryKeyValueStore, KeyValueStore};

        let (history_map, data_map, root_hash, leaves) = trie_for_bounded_pages();
        let mut history = InMemoryKeyValueStore::default();
        history
            .put(
                history_map
                    .iter()
                    .map(|(h, v)| (h.to_byte_array().to_vec(), v.clone()))
                    .collect(),
            )
            .unwrap();
        let mut data = InMemoryKeyValueStore::default();
        data.put(
            data_map
                .iter()
                .map(|(h, v)| (h.to_byte_array().to_vec(), v.clone()))
                .collect(),
        )
        .unwrap();
        let roots = InMemoryKeyValueStore::default();
        let exporter = RSpaceExporterStore::new(Box::new(history), Box::new(data), Box::new(roots));

        let mut page =
            get_history_and_data_within(&exporter, &[(root_hash, None)], 0, 10, u64::MAX)
                .expect("full page");
        assert_eq!(page.data.items.len(), 2);

        // Budget fits the history items and no data item.
        let history_bytes: u64 = page
            .history
            .items
            .iter()
            .map(|(_, v)| v.len() as u64 + STORE_ITEM_OVERHEAD_BYTES)
            .sum();
        // Fits the short item (4 + 32 overhead = 36) but not the long one (40 + 32 = 72).
        assert!(defer_large_values(&mut page, history_bytes + 50));
        assert!(page.deferred);
        assert!(page.data.items.len() < 2, "over-budget data was deferred");

        let get = |h: &Blake2b256Hash| Ok(history_map.get(h).cloned());
        let deferred = validate_page_items(
            &page.history.items,
            &page.data.items,
            &[(root_hash, None)],
            10,
            0,
            0,
            &get,
            true,
        )
        .expect("deferred page validates with a data subset");
        assert_eq!(
            deferred.len() + page.data.items.len(),
            leaves.len(),
            "every leaf is inline or named deferred"
        );
        for k in &deferred {
            assert!(leaves.contains(k));
        }
        assert!(
            validate_page_items(
                &page.history.items,
                &page.data.items,
                &[(root_hash, None)],
                10,
                0,
                0,
                &get,
                false,
            )
            .is_err(),
            "without the deferred flag a missing data item is corruption"
        );
    }
    /// **Law 134b (`a_cut_page_validates_with_its_own_count`)**: a byte-cut page validates with its
    /// own node count (`page_take`) and is refused when validated with the request's take.
    #[test]
    fn a_cut_page_validates_with_its_own_count() {
        use crate::state::exporters::get_history_and_data_within;
        use crate::state::instances::RSpaceExporterStore;
        use rchain_shared::store::{InMemoryKeyValueStore, KeyValueStore};

        let (history_map, data_map, root_hash, _leaves) = trie_for_bounded_pages();
        let mut history = InMemoryKeyValueStore::default();
        history
            .put(
                history_map
                    .iter()
                    .map(|(h, v)| (h.to_byte_array().to_vec(), v.clone()))
                    .collect(),
            )
            .unwrap();
        let mut data = InMemoryKeyValueStore::default();
        data.put(
            data_map
                .iter()
                .map(|(h, v)| (h.to_byte_array().to_vec(), v.clone()))
                .collect(),
        )
        .unwrap();
        let roots = InMemoryKeyValueStore::default();
        let exporter = RSpaceExporterStore::new(Box::new(history), Box::new(data), Box::new(roots));
        let page = get_history_and_data_within(&exporter, &[(root_hash, None)], 0, 10, 64)
            .expect("bounded page");
        assert_eq!(page.page_take, 1);
        let get = |h: &Blake2b256Hash| Ok(history_map.get(h).cloned());
        validate_page_items(
            &page.history.items,
            &page.data.items,
            &[(root_hash, None)],
            10,
            page.page_take,
            0,
            &get,
            false,
        )
        .expect("the cut page validates with its own count");
        assert!(
            validate_page_items(
                &page.history.items,
                &page.data.items,
                &[(root_hash, None)],
                10,
                0,
                0,
                &get,
                false,
            )
            .is_err(),
            "the request take rejects the cut page"
        );
    }
    /// **Key order follows the walk, not the hash order**: two leaves whose hashes sort in the
    /// opposite order to their trie slots still produce a page `validate_page_items` accepts; the
    /// joiner compares the received key lists against its own traversal in walk order.
    #[test]
    fn a_multi_leaf_page_keeps_the_walk_key_order() {
        use crate::state::exporters::get_history_and_data_within;
        use crate::state::instances::RSpaceExporterStore;
        use rchain_shared::store::{InMemoryKeyValueStore, KeyValueStore};

        // Two valid data items whose keys sort in the opposite order to their trie slots.
        let value_a = vec![0u8; 4];
        let value_b = vec![1u8; 4];
        let hash_a = Blake2b256Hash::create(&value_a);
        let hash_b = Blake2b256Hash::create(&value_b);
        let (leaf_high, value_high, leaf_low, value_low) = if hash_a.as_bytes() > hash_b.as_bytes()
        {
            (hash_a, value_a, hash_b, value_b)
        } else {
            (hash_b, value_b, hash_a, value_a)
        };
        let mut root = empty_node();
        root[0] = Item::Leaf {
            prefix: KeySegment::try_from(vec![0]).expect("1 byte"),
            value: leaf_high,
        };
        root[1] = Item::Leaf {
            prefix: KeySegment::try_from(vec![1]).expect("1 byte"),
            value: leaf_low,
        };
        let (root_hash, root_bytes) = hash_node(&root);
        let history_map = HashMap::from([(root_hash, root_bytes.clone())]);
        let data_map = HashMap::from([(leaf_high, value_high), (leaf_low, value_low)]);
        let mut history = InMemoryKeyValueStore::default();
        history
            .put(vec![(root_hash.to_byte_array().to_vec(), root_bytes)])
            .unwrap();
        let mut data = InMemoryKeyValueStore::default();
        data.put(
            data_map
                .iter()
                .map(|(h, v)| (h.to_byte_array().to_vec(), v.clone()))
                .collect(),
        )
        .unwrap();
        let roots = InMemoryKeyValueStore::default();
        let exporter = RSpaceExporterStore::new(Box::new(history), Box::new(data), Box::new(roots));
        let page = get_history_and_data_within(&exporter, &[(root_hash, None)], 0, 10, u64::MAX)
            .expect("full page");
        assert!(page.history.last_path.is_empty(), "the walk finished");
        let get = |h: &Blake2b256Hash| Ok(history_map.get(h).cloned());
        validate_page_items(
            &page.history.items,
            &page.data.items,
            &[(root_hash, None)],
            10,
            page.page_take,
            0,
            &get,
            false,
        )
        .expect("a walk-ordered multi-leaf page validates");
    }
    /// **Law 135a (`defer_large_values_keeps_the_walk_order`)**: deferring (or checking) a page must
    /// not reorder the data items — the joiner compares a non-deferred page's keys against its own
    /// traversal in walk order, and the walk order of a page whose values have different lengths is
    /// not its length order.
    #[test]
    fn defer_large_values_keeps_the_walk_order() {
        use crate::state::exporters::{
            defer_large_values, get_history_and_data_within, STORE_ITEM_OVERHEAD_BYTES,
        };
        use crate::state::instances::RSpaceExporterStore;
        use rchain_shared::store::{InMemoryKeyValueStore, KeyValueStore};

        // Two valid leaves with different value lengths: the first is longer than the second.
        let value_long = vec![7u8; 40];
        let value_short = vec![9u8; 4];
        let hash_long = Blake2b256Hash::create(&value_long);
        let hash_short = Blake2b256Hash::create(&value_short);
        let mut root = empty_node();
        root[0] = Item::Leaf {
            prefix: KeySegment::try_from(vec![0]).expect("1 byte"),
            value: hash_long,
        };
        root[1] = Item::Leaf {
            prefix: KeySegment::try_from(vec![1]).expect("1 byte"),
            value: hash_short,
        };
        let (root_hash, root_bytes) = hash_node(&root);
        let history_map = HashMap::from([(root_hash, root_bytes.clone())]);
        let mut history = InMemoryKeyValueStore::default();
        history
            .put(vec![(root_hash.to_byte_array().to_vec(), root_bytes)])
            .unwrap();
        let mut data = InMemoryKeyValueStore::default();
        data.put(vec![
            (hash_long.to_byte_array().to_vec(), value_long),
            (hash_short.to_byte_array().to_vec(), value_short),
        ])
        .unwrap();
        let roots = InMemoryKeyValueStore::default();
        let exporter = RSpaceExporterStore::new(Box::new(history), Box::new(data), Box::new(roots));
        let mut page =
            get_history_and_data_within(&exporter, &[(root_hash, None)], 0, 10, u64::MAX)
                .expect("full page");
        let original: Vec<Blake2b256Hash> = page.data.items.iter().map(|(h, _)| *h).collect();
        assert_eq!(original.len(), 2);

        // Nothing to defer: the check must not reorder the page.
        assert!(!defer_large_values(&mut page, u64::MAX));
        let after: Vec<Blake2b256Hash> = page.data.items.iter().map(|(h, _)| *h).collect();
        assert_eq!(after, original, "a fitting page keeps its walk order");
        let get = |h: &Blake2b256Hash| Ok(history_map.get(h).cloned());
        validate_page_items(
            &page.history.items,
            &page.data.items,
            &[(root_hash, None)],
            10,
            0,
            0,
            &get,
            false,
        )
        .expect("the non-deferred page validates in walk order");

        // Deferring the largest item keeps the remaining items in walk order too.
        let history_bytes: u64 = page
            .history
            .items
            .iter()
            .map(|(_, v)| v.len() as u64 + STORE_ITEM_OVERHEAD_BYTES)
            .sum();
        // Fits the short item (4 + 32 overhead = 36) but not the long one (40 + 32 = 72).
        assert!(defer_large_values(&mut page, history_bytes + 50));
        assert!(page.deferred);
        let remaining: Vec<Blake2b256Hash> = page.data.items.iter().map(|(h, _)| *h).collect();
        assert_eq!(remaining.len(), 1);
        assert!(
            original.contains(&remaining[0]),
            "a dropped item leaves the survivors in walk order"
        );
        let deferred = validate_page_items(
            &page.history.items,
            &page.data.items,
            &[(root_hash, None)],
            10,
            0,
            0,
            &get,
            true,
        )
        .expect("the deferred page validates");
        assert_eq!(deferred.len(), 1);
    }
}
