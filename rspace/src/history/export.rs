//! Sequential trie export (port of `RadixTree.sequentialExport`).
//!
//! Walks the radix trie from `root_hash`, resuming at `last_prefix` if provided, and emits up to
//! `take_size` nodes/leaves after skipping `skip_size`. The `ExportDataSettings` flags control
//! which of the five streams are collected.

use rchain_crypto::hash::blake2b256_hash::Blake2b256Hash;

use crate::history::key_segment::KeySegment;
use crate::history::radix_tree::{decode, Item, Node, SerializedNode};

/// The exported node/leaf streams (port of `RadixTree.ExportData`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExportData {
    pub node_prefixes: Vec<KeySegment>,
    pub node_keys: Vec<Blake2b256Hash>,
    pub node_values: Vec<Vec<u8>>,
    pub leaf_prefixes: Vec<KeySegment>,
    pub leaf_values: Vec<Blake2b256Hash>,
}

/// Which `ExportData` streams to collect (port of `RadixTree.ExportDataSettings`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExportDataSettings {
    pub flag_node_prefixes: bool,
    pub flag_node_keys: bool,
    pub flag_node_values: bool,
    pub flag_leaf_prefixes: bool,
    pub flag_leaf_values: bool,
}

/// The `getNodeDataFromStore` callback: reads the serialized bytes of a node, or `None` if absent.
/// Reads one serialized node by hash.
///
/// `Result<Option<..>, String>` rather than a bare `Option`: `None` is the *absence* of a node (which
/// this module treats as "not found" or, for the root, as "nothing to export"), and a store that
/// cannot be read is a different fact — the oracle's counterpart is
/// `getFromHistory: Blake2b256Hash => F[Option[ByteVector]]` (`RSpaceExporter.scala:28`). Flattening
/// the two made a store error read as an empty export, or as a short traversal that the validation
/// then called corruption (AUDIT C53's class in a consumer; U11).
pub type NodeDataReader<'a> = &'a dyn Fn(&Blake2b256Hash) -> Result<Option<Vec<u8>>, String>;

#[derive(Clone)]
struct NodeData {
    prefix: KeySegment,
    decoded: Node,
    last_item_index: Option<u8>,
}

struct StepData {
    path: Vec<NodeData>,
    skip: i32,
    take: i32,
    exp_data: ExportData,
}

fn err_not_found(prefix: &KeySegment) -> String {
    format!(
        "Export error: node with prefix {} not found.",
        prefix.to_hex()
    )
}

/// Build the path from `root_hash` down to the node at `last_prefix` (port of `initNodePath`).
fn init_node_path(
    root_hash: Blake2b256Hash,
    last_prefix: &KeySegment,
    get_node_data: NodeDataReader,
) -> Result<Vec<NodeData>, String> {
    let mut hash = root_hash;
    let mut node_prefix = KeySegment::empty();
    let mut rest_prefix = last_prefix.clone();
    let mut path: Vec<NodeData> = Vec::new();

    loop {
        let node_bytes = get_node_data(&hash)?
            .ok_or_else(|| format!("Export error: node with key {} not found.", hash.to_hex()))?;
        let node = decode(&SerializedNode::try_from(node_bytes.as_slice())?);
        if rest_prefix.is_empty() {
            path.insert(
                0,
                NodeData {
                    prefix: node_prefix,
                    decoded: node,
                    last_item_index: None,
                },
            );
            return Ok(path);
        }
        let item_idx = rest_prefix.head() as usize;
        match node[item_idx].clone() {
            Item::NodePtr {
                prefix: ptr_prefix,
                ptr,
            } => {
                let (prefix_common, prefix_rest, ptr_prefix_rest) =
                    KeySegment::common_prefix(&rest_prefix.tail(), &ptr_prefix);
                // The diagnostic's prefix is itself a growth operation, so it is rendered fallibly
                // rather than unwrapped: an over-long path must still report *which* prefix was not
                // found, not panic while formatting the message.
                let expected_prefix = node_prefix
                    .concat(&rest_prefix)
                    .map(|s| s.to_hex())
                    .unwrap_or_else(|e| format!("<over-long prefix: {e}>"));
                assert!(
                    ptr_prefix_rest.is_empty(),
                    "Export error: node with prefix {expected_prefix} not found."
                );
                path.insert(
                    0,
                    NodeData {
                        prefix: node_prefix.clone(),
                        decoded: node,
                        last_item_index: Some(rest_prefix.head()),
                    },
                );
                hash = ptr;
                node_prefix = node_prefix
                    .append(rest_prefix.head())?
                    .concat(&prefix_common)?;
                rest_prefix = prefix_rest;
            }
            _ => {
                let full_prefix = node_prefix
                    .concat(&rest_prefix)
                    .map_err(|e| format!("Export error: {e}"))?;
                return Err(err_not_found(&full_prefix));
            }
        }
    }
}

/// Find the next non-empty item at or after `last_idx` (port of `findNextNonEmptyItem`).
fn find_next_non_empty_item(
    node: &Node,
    last_idx: Option<u8>,
    settings: &ExportDataSettings,
) -> Option<(u8, Item)> {
    if last_idx == Some(0xFF) {
        return None;
    }
    let cur_idx_int = match last_idx {
        Some(idx) => idx as usize + 1,
        None => 0,
    };
    let cur_item = node[cur_idx_int].clone();
    let cur_idx = cur_idx_int as u8;
    match &cur_item {
        Item::Empty => find_next_non_empty_item(node, Some(cur_idx), settings),
        Item::Leaf { .. } => {
            if settings.flag_leaf_prefixes || settings.flag_leaf_values {
                Some((cur_idx, cur_item))
            } else {
                find_next_non_empty_item(node, Some(cur_idx), settings)
            }
        }
        Item::NodePtr { .. } => Some((cur_idx, cur_item)),
    }
}

/// Record a leaf in the export data: the running node prefix grows by the item index and then by
/// the leaf's own prefix.
///
/// Fallible because it **grows** — `cur_node_prefix ++ index ++ leaf_prefix` can pass 127 bytes, and
/// the growth constructors refuse that rather than mint a segment the radix encoder would truncate
/// (C61's mechanism). The refusal propagates to the export's existing `Result` channel.
fn add_leaf(
    p: &StepData,
    leaf_prefix: &KeySegment,
    leaf_hash: Blake2b256Hash,
    item_index: u8,
    cur_node_prefix: &KeySegment,
    new_path: Vec<NodeData>,
    settings: &ExportDataSettings,
) -> Result<StepData, String> {
    if p.skip > 0 {
        return Ok(StepData {
            path: new_path,
            skip: p.skip,
            take: p.take,
            exp_data: p.exp_data.clone(),
        });
    }
    let mut leaf_prefixes = p.exp_data.leaf_prefixes.clone();
    let mut leaf_values = p.exp_data.leaf_values.clone();
    if settings.flag_leaf_prefixes {
        leaf_prefixes.push(cur_node_prefix.append(item_index)?.concat(leaf_prefix)?);
    }
    if settings.flag_leaf_values {
        leaf_values.push(leaf_hash);
    }
    Ok(StepData {
        path: new_path,
        skip: p.skip,
        take: p.take,
        exp_data: ExportData {
            node_prefixes: p.exp_data.node_prefixes.clone(),
            node_keys: p.exp_data.node_keys.clone(),
            node_values: p.exp_data.node_values.clone(),
            leaf_prefixes,
            leaf_values,
        },
    })
}

fn add_node_ptr(
    p: &StepData,
    ptr_prefix: &KeySegment,
    ptr: Blake2b256Hash,
    item_index: u8,
    cur_node_prefix: &KeySegment,
    new_path: Vec<NodeData>,
    get_node_data: NodeDataReader,
    settings: &ExportDataSettings,
) -> Result<StepData, String> {
    let child_bytes = get_node_data(&ptr)?
        .ok_or_else(|| format!("Export error: Node with key {} not found", ptr.to_hex()))?;
    let child_decoded = decode(&SerializedNode::try_from(child_bytes.as_slice())?);
    let child_np = cur_node_prefix.append(item_index)?.concat(ptr_prefix)?;
    let child_node_data = NodeData {
        prefix: child_np.clone(),
        decoded: child_decoded,
        last_item_index: None,
    };
    let mut child_path = new_path;
    child_path.insert(0, child_node_data);

    if p.skip > 0 {
        return Ok(StepData {
            path: child_path,
            skip: p.skip - 1,
            take: p.take,
            exp_data: p.exp_data.clone(),
        });
    }

    let mut node_prefixes = p.exp_data.node_prefixes.clone();
    let mut node_keys = p.exp_data.node_keys.clone();
    let mut node_values = p.exp_data.node_values.clone();
    if settings.flag_node_prefixes {
        node_prefixes.push(child_np);
    }
    if settings.flag_node_keys {
        node_keys.push(ptr);
    }
    if settings.flag_node_values {
        node_values.push(child_bytes);
    }
    Ok(StepData {
        path: child_path,
        skip: p.skip,
        take: p.take - 1,
        exp_data: ExportData {
            node_prefixes,
            node_keys,
            node_values,
            leaf_prefixes: p.exp_data.leaf_prefixes.clone(),
            leaf_values: p.exp_data.leaf_values.clone(),
        },
    })
}

fn add_element(
    p: &StepData,
    item_index: u8,
    item: &Item,
    cur_node: &Node,
    cur_node_prefix: &KeySegment,
    get_node_data: NodeDataReader,
    settings: &ExportDataSettings,
) -> Result<StepData, String> {
    let new_cur_node_data = NodeData {
        prefix: cur_node_prefix.clone(),
        decoded: cur_node.clone(),
        last_item_index: Some(item_index),
    };
    let mut new_path = Vec::with_capacity(p.path.len());
    new_path.push(new_cur_node_data);
    new_path.extend_from_slice(&p.path[1..]);

    match item {
        Item::Empty => Ok(StepData {
            path: new_path,
            skip: p.skip,
            take: p.take,
            exp_data: p.exp_data.clone(),
        }),
        Item::Leaf { prefix, value } => add_leaf(
            p,
            prefix,
            *value,
            item_index,
            cur_node_prefix,
            new_path,
            settings,
        ),
        Item::NodePtr { prefix, ptr } => add_node_ptr(
            p,
            prefix,
            *ptr,
            item_index,
            cur_node_prefix,
            new_path,
            get_node_data,
            settings,
        ),
    }
}

enum ExportStep {
    Continue(StepData),
    Done(ExportData, Option<KeySegment>),
}

fn export_step(
    p: StepData,
    get_node_data: NodeDataReader,
    settings: &ExportDataSettings,
) -> Result<ExportStep, String> {
    if p.path.is_empty() {
        return Ok(ExportStep::Done(p.exp_data, None));
    }
    let cur_node_data = &p.path[0];
    let cur_node_prefix = cur_node_data.prefix.clone();
    let cur_node = cur_node_data.decoded.clone();
    if p.skip == 0 && p.take == 0 {
        return Ok(ExportStep::Done(p.exp_data, Some(cur_node_prefix)));
    }
    match find_next_non_empty_item(&cur_node, cur_node_data.last_item_index, settings) {
        Some((item_index, item)) => {
            let next = add_element(
                &p,
                item_index,
                &item,
                &cur_node,
                &cur_node_prefix,
                get_node_data,
                settings,
            )?;
            Ok(ExportStep::Continue(next))
        }
        None => Ok(ExportStep::Continue(StepData {
            path: p.path[1..].to_vec(),
            skip: p.skip,
            take: p.take,
            exp_data: p.exp_data,
        })),
    }
}

/// Walk the trie and export nodes/leaves (port of `RadixTree.sequentialExport`).
pub fn sequential_export(
    root_hash: Blake2b256Hash,
    last_prefix: Option<KeySegment>,
    skip_size: i32,
    take_size: i32,
    get_node_data: NodeDataReader,
    settings: &ExportDataSettings,
) -> Result<(ExportData, Option<KeySegment>), String> {
    if skip_size == 0 && take_size == 0 {
        return Err(
            "Export error: invalid initial conditions (skipSize, takeSize)==(0,0).".to_string(),
        );
    }
    // `None` is the *absence* of the root — an empty export, as before. An unreadable store is not
    // that, and does not hide behind it.
    let root_node_ser = match get_node_data(&root_hash)? {
        Some(bytes) => bytes,
        None => return Ok((ExportData::default(), None)),
    };

    let empty_export_data = ExportData::default();
    let no_root_start = (empty_export_data.clone(), skip_size, take_size);
    let skipped_start = (empty_export_data.clone(), skip_size - 1, take_size);

    let root_export_data = {
        let mut node_prefixes = Vec::new();
        let mut node_keys = Vec::new();
        let mut node_values = Vec::new();
        if settings.flag_node_prefixes {
            node_prefixes.push(KeySegment::empty());
        }
        if settings.flag_node_keys {
            node_keys.push(root_hash);
        }
        if settings.flag_node_values {
            node_values.push(root_node_ser);
        }
        ExportData {
            node_prefixes,
            node_keys,
            node_values,
            leaf_prefixes: Vec::new(),
            leaf_values: Vec::new(),
        }
    };
    let root_start = (root_export_data, skip_size, take_size - 1);

    let (init_export_data, init_skip_size, init_take_size) = if last_prefix.is_some() {
        no_root_start
    } else if skip_size > 0 {
        skipped_start
    } else {
        root_start
    };

    let path = init_node_path(
        root_hash,
        &last_prefix.unwrap_or_else(KeySegment::empty),
        get_node_data,
    )?;
    let mut step = StepData {
        path,
        skip: init_skip_size,
        take: init_take_size,
        exp_data: init_export_data,
    };
    loop {
        match export_step(step, get_node_data, settings)? {
            ExportStep::Continue(next) => step = next,
            ExportStep::Done(data, prefix) => return Ok((data, prefix)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    use crate::history::radix_tree::{empty_node, empty_root_hash, hash_node};

    fn all_settings() -> ExportDataSettings {
        ExportDataSettings {
            flag_node_prefixes: true,
            flag_node_keys: true,
            flag_node_values: true,
            flag_leaf_prefixes: true,
            flag_leaf_values: true,
        }
    }

    #[test]
    fn export_empty_root() {
        let root_hash = empty_root_hash();
        let store: HashMap<Blake2b256Hash, Vec<u8>> = HashMap::from([(root_hash, Vec::new())]);
        // A map read is total, so the reader answers `Ok(...)`: the `Result` carries a *store*
        // failure, and there is none here.
        let get = |h: &Blake2b256Hash| Ok(store.get(h).cloned());

        let (data, last_prefix) =
            sequential_export(root_hash, None, 0, 10, &get, &all_settings()).unwrap();
        assert_eq!(data.node_keys, vec![root_hash]);
        assert!(data.leaf_values.is_empty());
        assert_eq!(last_prefix, None);
    }

    /// **The traversal's second level.** The two tests below export an empty root and a root holding
    /// one leaf, so the arms that walk *into* a pointer node — `add_node_ptr`, `add_element` and the
    /// path bookkeeping in `init_node_path` — had never run. A radix export that stopped at the root
    /// would hand a state-sync peer a store with nothing under it, and the peer would then rebuild a
    /// different tree from the same chunk.
    ///
    /// The store is two nodes: a root pointing at an inner node that holds a leaf. Both halves are
    /// asserted — the node keys include the *pointer's* node (so the walk descended), and the leaf's
    /// value and path come back (so it descended with the right path).
    #[test]
    fn export_walks_into_a_pointer_node() {
        let leaf_hash = Blake2b256Hash::from_bytes([0x42; 32]);
        let mut inner = empty_node();
        inner[0] = Item::Leaf {
            prefix: KeySegment::try_from(vec![2]).expect("one byte"),
            value: leaf_hash,
        };
        let (inner_hash, inner_bytes) = hash_node(&inner);

        let mut root = empty_node();
        root[0] = Item::NodePtr {
            prefix: KeySegment::try_from(vec![1]).expect("one byte"),
            ptr: inner_hash,
        };
        let (root_hash, root_bytes) = hash_node(&root);

        let store: HashMap<Blake2b256Hash, Vec<u8>> =
            HashMap::from([(root_hash, root_bytes), (inner_hash, inner_bytes)]);
        let (data, last_prefix) = sequential_export(
            root_hash,
            None,
            0,
            10,
            &|h| Ok(store.get(h).cloned()),
            &all_settings(),
        )
        .unwrap();

        assert_eq!(
            data.node_keys.first(),
            Some(&root_hash),
            "the export starts at the root"
        );
        assert!(
            data.node_keys.contains(&inner_hash),
            "and descends into the pointer's node: {:?}",
            data.node_keys
        );
        assert_eq!(
            data.leaf_values,
            vec![leaf_hash],
            "the leaf below it is collected"
        );
        assert_eq!(last_prefix, None, "and the walk completed");
        // The *full* DFS path, not the leaf's own prefix: slot then prefix at each level, so `[0, 1]`
        // is "root slot 0, prefix 1" and `[0, 1, 0, 2]` continues "inner slot 0, prefix 2". That is
        // what lets a reader place the leaf in the tree from the chunk alone — and it is the single
        // level's `[0, 1]` extended by exactly the level below it, which is why this assertion is the
        // one the single-leaf test cannot make.
        assert_eq!(
            data.leaf_prefixes,
            vec![KeySegment::try_from(vec![0, 1, 0, 2]).expect("four bytes")],
            "the path the walk took, with the slot index recorded at each level"
        );
    }

    #[test]
    fn export_single_leaf() {
        let mut root = empty_node();
        let leaf_hash = Blake2b256Hash::from_bytes([0x42; 32]);
        root[0] = Item::Leaf {
            prefix: KeySegment::try_from(vec![1]).expect("1 byte is at most 127"),
            value: leaf_hash,
        };
        let (root_hash, root_bytes) = hash_node(&root);
        let store: HashMap<Blake2b256Hash, Vec<u8>> = HashMap::from([(root_hash, root_bytes)]);

        let (data, last_prefix) = sequential_export(
            root_hash,
            None,
            0,
            10,
            &|h| Ok(store.get(h).cloned()),
            &all_settings(),
        )
        .unwrap();

        assert_eq!(data.node_keys, vec![root_hash]);
        assert_eq!(data.leaf_values, vec![leaf_hash]);
        assert_eq!(
            data.leaf_prefixes,
            vec![KeySegment::try_from(vec![0, 1]).expect("2 bytes is at most 127")]
        );
        assert_eq!(last_prefix, None);
    }
    /// **Law 134a (`a_bounded_export_is_a_partition_of_the_unbounded_walk`)** — the walk cut at a
    /// node boundary and resumed from its cursor emits exactly the same history nodes and leaves as
    /// the uncut walk: the page partition changes only the boundaries, never the stream.
    #[test]
    fn a_bounded_export_is_a_partition_of_the_unbounded_walk() {
        let leaf_a = Blake2b256Hash::from_bytes([0x42; 32]);
        let leaf_b = Blake2b256Hash::from_bytes([0x43; 32]);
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
        let store: HashMap<Blake2b256Hash, Vec<u8>> =
            HashMap::from([(root_hash, root_bytes), (inner_hash, inner_bytes)]);
        let get = |h: &Blake2b256Hash| Ok(store.get(h).cloned());

        let (full, full_prefix) =
            sequential_export(root_hash, None, 0, 10, &get, &all_settings()).unwrap();
        assert!(full_prefix.is_none(), "the uncut walk finishes");

        // Page 1 takes the root node only; the cursor tells page 2 where to resume.
        let (page1, cursor) =
            sequential_export(root_hash, None, 0, 1, &get, &all_settings()).unwrap();
        assert!(cursor.is_some(), "the cut leaves a continuation");
        let (page2, end) =
            sequential_export(root_hash, cursor, 0, 10, &get, &all_settings()).unwrap();
        assert!(end.is_none(), "the resumed walk finishes");

        let mut node_keys = page1.node_keys.clone();
        node_keys.extend(page2.node_keys);
        let mut leaf_values = page1.leaf_values.clone();
        leaf_values.extend(page2.leaf_values);
        assert_eq!(
            node_keys, full.node_keys,
            "the history stream is partitioned"
        );
        assert_eq!(
            leaf_values, full.leaf_values,
            "the leaf stream is partitioned"
        );
    }
}
