//! **Law 137 — the weak-map sweep (issue #812).**
//!
//! A `rho:weak` `collect` call asks for the table to be swept at the end of the deploy that made
//! the call. The sweep is a pure function of the committed state (Law 137b):
//!
//! 1. the **strong state** is every stored term of the trie at the history root — datum leaves,
//!    continuation leaves, join leaves and every native leaf other than the weak table itself —
//!    conservatively unioned with the hot-store overlay (`to_map`) and the native overlay
//!    (`live_entries`). Deletions recorded in the overlay only remove terms, so the union
//!    over-approximates the held set: it can keep an entry alive one deploy longer but can never
//!    drop a held key;
//! 2. a weak key is **held** when one of its occurrence patterns (`weak_map::key_patterns`) occurs
//!    in a strong term, or in the value of an entry whose key is held — the ephemeron closure of
//!    `Rchain.Weak.Reach`;
//! 3. every entry whose key is not held is deleted from `PREFIX_WEAK`, as a native action of the
//!    calling deploy.
//!
//! The work is charged to the deploy by the bytes scanned (`Costs::native_store_cost`, the C301
//! precedent) **before** any delete is applied: an unaffordable collect returns `Err`, the caller
//! records it as the deploy's error, and the deploy fails and reverts as usual.

use std::collections::{BTreeMap, BTreeSet};

use rchain_crypto::hash::blake2b256_hash::Blake2b256Hash;
use rchain_models::ast::Par;
use rchain_models::runtime::{BindPattern, ListParWithRandom, TaggedContinuation};
use rchain_models::sorted::SortedProc;
use rchain_rspace::history::cold_store::PersistedData;
use rchain_rspace::i_space::ISpace;
use rchain_rspace::native_store::{InMemNativeStore, PREFIX_WEAK};
use rchain_rspace::rspace::RSpace;
use rchain_shared::serialize::Serialize;

use crate::accounting::{CostAccounting, Costs};
use crate::weak_map::{contains_any, decode_weak_leaf, key_patterns, WeakEntry};

/// The tuple-space type the node runs: the sweep walks its history and reads its overlay.
pub type RhoRSpace = RSpace<SortedProc, BindPattern, ListParWithRandom, TaggedContinuation>;

/// What a sweep deletes, and the bytes it read to decide.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SweepPlan {
    /// Slots under `PREFIX_WEAK` whose key is not held.
    pub deletes: Vec<Blake2b256Hash>,
    /// Strong-state bytes scanned (the charge base).
    pub scanned_bytes: u64,
}

fn patterns_for(key: &[u8]) -> Vec<Vec<u8>> {
    match <Par as Serialize<Par>>::decode(key) {
        Ok(par) => key_patterns(&par),
        // A key whose bytes do not decode is still compared by its own bytes — the same
        // conservative over-approximation as every other occurrence test here.
        Err(_) => vec![key.to_vec()],
    }
}

/// **The pure sweep** (Law 137a/137b): keep every entry whose key is held — occurs in a strong
/// blob, or in the value of an entry whose key is already held — and drop the rest. Order-free
/// inputs (`BTreeMap`, sorted scans) make the result a function of the state.
pub fn plan(strong_blobs: &[Vec<u8>], entries: &BTreeMap<Blake2b256Hash, WeakEntry>) -> SweepPlan {
    let scanned_bytes = strong_blobs.iter().map(|b| b.len() as u64).sum::<u64>()
        + entries.values().map(|e| e.value.len() as u64).sum::<u64>();
    let patterns: BTreeMap<Vec<u8>, Vec<Vec<u8>>> = entries
        .values()
        .map(|e| (e.key.clone(), patterns_for(&e.key)))
        .collect();

    let mut held: BTreeSet<Vec<u8>> = BTreeSet::new();
    for (key, pats) in &patterns {
        if strong_blobs.iter().any(|b| contains_any(b, pats)) {
            held.insert(key.clone());
        }
    }
    // The ephemeron closure: a value is held only while its key is. A key already held keeps its
    // value's keys alive; iterate to the fixed point (at most one new key per entry).
    loop {
        let mut newly: Vec<Vec<u8>> = Vec::new();
        for entry in entries.values() {
            if !held.contains(&entry.key) {
                continue;
            }
            for (cand, pats) in &patterns {
                if !held.contains(cand) && contains_any(&entry.value, pats) {
                    newly.push(cand.clone());
                }
            }
        }
        if newly.is_empty() {
            break;
        }
        for k in newly {
            held.insert(k);
        }
    }

    let mut deletes: Vec<Blake2b256Hash> = entries
        .values()
        .filter(|e| !held.contains(&e.key))
        .map(|e| e.slot)
        .collect();
    deletes.sort();
    SweepPlan {
        deletes,
        scanned_bytes,
    }
}

/// Gather the strong blobs and the weak entries of the post-deploy state: the committed trie walk
/// plus the hot-store and native overlays.
pub async fn collect_parts(
    space: &RhoRSpace,
    native: &InMemNativeStore,
) -> Result<(Vec<Vec<u8>>, BTreeMap<Blake2b256Hash, WeakEntry>), String> {
    let leaves = space.walk_state_leaves().await?;
    let mut blobs: Vec<Vec<u8>> = Vec::new();
    let mut entries: BTreeMap<Blake2b256Hash, WeakEntry> = BTreeMap::new();
    for (key_bytes, leaf) in leaves {
        match key_bytes.first().copied() {
            Some(PREFIX_WEAK) => {
                let slot = slot_from_key(&key_bytes)?;
                if let PersistedData::NativeLeaf(payload) = leaf {
                    let (key, value) = decode_weak_leaf(&payload)?;
                    entries.insert(slot, WeakEntry { slot, key, value });
                }
            }
            Some(_) => match leaf {
                PersistedData::DataLeaf(b)
                | PersistedData::ContinuationsLeaf(b)
                | PersistedData::JoinsLeaf(b)
                | PersistedData::NativeLeaf(b) => blobs.push(b),
            },
            None => {}
        }
    }
    // The native overlay: the last write wins per slot; a tombstone removes the base entry.
    for (slot, value) in native.overlay_slots(PREFIX_WEAK) {
        match value {
            Some(payload) => {
                let (key, value) = decode_weak_leaf(&payload)?;
                entries.insert(slot, WeakEntry { slot, key, value });
            }
            None => {
                entries.remove(&slot);
            }
        }
    }
    // The hot-store overlay: rows written this block are not in the base trie yet.
    let map = space.to_map().await;
    for (_channels, row) in map {
        for datum in &row.data {
            blobs.push(<ListParWithRandom as Serialize<ListParWithRandom>>::encode(
                &datum.a,
            ));
        }
        for wks in &row.wks {
            for pattern in &wks.patterns {
                blobs.push(<BindPattern as Serialize<BindPattern>>::encode(pattern));
            }
            blobs.push(
                <TaggedContinuation as Serialize<TaggedContinuation>>::encode(&wks.continuation),
            );
        }
    }
    // The native overlay under every other prefix (registry `Par`s, vault names, ...).
    for prefix in 0u8..=15u8 {
        if prefix == PREFIX_WEAK {
            continue;
        }
        for (_key, value) in native.live_entries(prefix) {
            blobs.push(value);
        }
    }
    Ok((blobs, entries))
}

fn slot_from_key(key_bytes: &[u8]) -> Result<Blake2b256Hash, String> {
    let slot_bytes = key_bytes
        .get(1..33)
        .ok_or_else(|| "state walk: a weak-leaf key is shorter than 33 bytes".to_string())?;
    let arr: [u8; 32] = slot_bytes
        .try_into()
        .map_err(|_| "state walk: a weak-leaf key is not 33 bytes".to_string())?;
    Ok(Blake2b256Hash::from_byte_array(&arr))
}

/// Run the sweep at the end of a deploy that called `rho:weak` `collect`: compute the plan, charge
/// the deploy for the bytes scanned, and only then apply the deletes. Returns the number of entries
/// dropped. `Err` is the deploy's error (it fails and reverts its writes as usual — no delete is
/// applied when the charge is refused).
pub async fn sweep_after_collect(
    space: &RhoRSpace,
    native: &InMemNativeStore,
    cost: &CostAccounting,
) -> Result<usize, String> {
    let (blobs, entries) = collect_parts(space, native).await?;
    let plan = plan(&blobs, &entries);
    let charge_bytes = usize::try_from(plan.scanned_bytes.max(1)).unwrap_or(usize::MAX);
    cost.charge(Costs::native_store_cost(charge_bytes))
        .map_err(|e| format!("weak collect: the sweep cannot be paid for: {e}"))?;
    for slot in &plan.deletes {
        native.delete(PREFIX_WEAK, slot);
    }
    Ok(plan.deletes.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    use rchain_crypto::hash::blake2b512_random::Blake2b512Random;
    use rchain_models::rholang::RhoType::RhoName;
    use rchain_rspace::factory::create_history_repository;
    use rchain_rspace::history::history_repository::HistoryRepository;
    use rchain_rspace::hot_store::InMemHotStore;
    use rchain_shared::store_manager::InMemoryStoreManager;

    use crate::accounting::{Cost, CostAccounting};
    use crate::runtime::RhoRuntime;

    const SET_TERM: &str = r#"new w(`rho:weak`), m, k, ret in { w!("set", *m, *k, "v", *ret) | for (_ <- ret) { Nil } }"#;
    const COLLECT_TERM: &str =
        r#"new w(`rho:weak`), ret in { w!("collect", *ret) | for (_ <- ret) { Nil } }"#;

    type Repo =
        Arc<HistoryRepository<SortedProc, BindPattern, ListParWithRandom, TaggedContinuation>>;

    async fn runtime() -> (RhoRuntime, Repo) {
        let manager = InMemoryStoreManager::default();
        let history = create_history_repository::<
            SortedProc,
            BindPattern,
            ListParWithRandom,
            TaggedContinuation,
        >(&manager, "weak-sweep")
        .await
        .expect("history repository");
        let reader = history.get_history_reader(history.root()).await;
        let hot = Arc::new(InMemHotStore::new(reader.base()));
        let (play, _replay) = RSpace::create_with_replay(
            history.clone(),
            hot,
            Arc::new(crate::storage::RhoMatch),
            rchain_rspace::rspace::JoinCleanupMode::Legacy,
        );
        let rt = RhoRuntime::create(play, history.clone(), SortedProc::default())
            .await
            .expect("rho runtime");
        (rt, history)
    }

    async fn eval(rt: &RhoRuntime, term: &str, seed: u8) -> crate::evaluate_result::EvaluateResult {
        rt.evaluate(term, &Blake2b512Random::from_init(&[seed; 32]))
            .await
            .expect("evaluate")
    }

    /// Run deploy 1 (a `set`), checkpoint and reset (a block boundary), then deploy 2 — the
    /// `collect` — and return the runtime at the moment the sweep has run.
    async fn set_then_collect(scheme: &str) -> RhoRuntime {
        let (rt, _history) = runtime().await;
        let r = eval(&rt, scheme, 7).await;
        assert!(r.succeeded(), "set: {:?}", r.errors);
        let checkpoint = rt.create_checkpoint().await.expect("checkpoint");
        // `reset` re-installs the system processes the checkpoint dropped, with the weak leaf now
        // in the committed trie (the block boundary the block path does between blocks).
        rt.reset(checkpoint.root).await.expect("reset");
        let r = eval(&rt, COLLECT_TERM, 8).await;
        assert!(r.succeeded(), "collect: {:?}", r.errors);
        rt
    }

    fn tombstones(rt: &RhoRuntime) -> usize {
        rt.native_store()
            .overlay_slots(PREFIX_WEAK)
            .into_iter()
            .filter(|(_, v)| v.is_none())
            .count()
    }

    fn name(byte: u8) -> Par {
        RhoName::apply_bytes(vec![byte; 32])
    }

    fn entry(byte: u8, value_mentions: &[u8]) -> WeakEntry {
        let key = crate::weak_map::par_bytes(&name(byte));
        let value = if value_mentions.is_empty() {
            crate::weak_map::par_bytes(&name(200))
        } else {
            value_mentions.to_vec()
        };
        let slot = crate::weak_map::weak_slot(b"map", &key);
        WeakEntry { slot, key, value }
    }

    fn entries(list: Vec<WeakEntry>) -> BTreeMap<Blake2b256Hash, WeakEntry> {
        list.into_iter().map(|e| (e.slot, e)).collect()
    }

    /// A weak entry whose key occurs nowhere else in the state is dropped by a `collect`, and its
    /// storage is gone: the base leaf is replaced by an overlay tombstone.
    #[tokio::test]
    async fn sweep_unheld_dropped() {
        let rt = set_then_collect(SET_TERM).await;
        assert_eq!(tombstones(&rt), 1, "the sweep deletes the unheld entry");
    }

    /// A key that a stored term still mentions survives a `collect`: here a waiting continuation's
    /// body sends on the key, which keeps it named by the strong state.
    #[tokio::test]
    async fn a_held_key_survives_a_collect() {
        let holding = r#"new w(`rho:weak`), m, k, ret, c in { w!("set", *m, *k, "v", *ret) | for (_ <- ret) { Nil } | for (_ <- c) { k!(0) } }"#;
        let rt = set_then_collect(holding).await;
        assert_eq!(tombstones(&rt), 0, "a held key's entry is not deleted");
        let weak_leaves = rt
            .space()
            .walk_state_leaves()
            .await
            .expect("walk")
            .into_iter()
            .filter(|(k, _)| k.first() == Some(&PREFIX_WEAK))
            .count();
        assert_eq!(weak_leaves, 1, "the entry is still in the committed trie");
    }

    /// The sweep is idempotent and changes only the weak table: planning over the entries that
    /// survived a first plan deletes nothing, and the strong blobs are untouched.
    #[test]
    fn sweep_is_idempotent_and_leaves_the_strong_state_untouched() {
        let held = entry(1, &[]);
        let unheld = entry(2, &[]);
        let blobs = vec![crate::weak_map::par_bytes(&name(1))];
        let blobs_before = blobs.clone();
        let mut table = entries(vec![held.clone(), unheld.clone()]);
        let first = plan(&blobs, &table);
        assert_eq!(
            first.deletes,
            vec![unheld.slot],
            "only the unheld entry is deleted"
        );
        assert_eq!(blobs, blobs_before, "the strong state is untouched");
        for slot in &first.deletes {
            table.remove(slot);
        }
        let second = plan(&blobs, &table);
        assert!(second.deletes.is_empty(), "a swept table is a fixed point");
        assert!(table.contains_key(&held.slot));
    }

    /// The ephemeron case (Law 137a): a value mentioning its own key does not hold the key.
    #[test]
    fn a_value_mentioning_its_own_key_does_not_hold_it() {
        let key = crate::weak_map::par_bytes(&name(3));
        let self_mentioning = WeakEntry {
            slot: crate::weak_map::weak_slot(b"map", &key),
            key: key.clone(),
            // The value is a term that mentions the key itself.
            value: key.clone(),
        };
        let p = plan(&[], &entries(vec![self_mentioning.clone()]));
        assert_eq!(
            p.deletes,
            vec![self_mentioning.slot],
            "a self-mentioning value does not hold its own key"
        );
    }

    /// The closure holds a value's keys only while its key is held: once the first key is held by
    /// a strong term, the second is held through the first entry's value.
    #[test]
    fn ephemeron_closure_holds_a_value_key_only_while_its_key_is_held() {
        let key1 = crate::weak_map::par_bytes(&name(4));
        let key2 = crate::weak_map::par_bytes(&name(5));
        let e1 = WeakEntry {
            slot: crate::weak_map::weak_slot(b"map", &key1),
            key: key1.clone(),
            value: key2.clone(),
        };
        let e2 = WeakEntry {
            slot: crate::weak_map::weak_slot(b"map", &key2),
            key: key2.clone(),
            value: crate::weak_map::par_bytes(&name(201)),
        };
        let table = entries(vec![e1.clone(), e2.clone()]);
        let held_by_strong = vec![key1.clone()];
        let kept = plan(&held_by_strong, &table);
        assert!(kept.deletes.is_empty(), "key2 is held through key1's value");
        let unheld = plan(&[], &table);
        let mut expected = vec![e1.slot, e2.slot];
        expected.sort();
        assert_eq!(
            unheld.deletes, expected,
            "with nothing held, both entries go"
        );
    }

    /// A key mentioned by any kind of strong term survives: a datum, a receive pattern, a
    /// continuation body, a join channel, and a registry `Par` leaf each contain the name's bytes
    /// in their serialized form.
    #[test]
    fn sweep_held_survives_for_each_holder_kind() {
        let mut table_entries = Vec::new();
        let mut blobs: Vec<Vec<u8>> = Vec::new();
        let random = Blake2b512Random::from_init(&[1u8; 32]);
        for (i, byte) in [11u8, 12, 13, 14, 15].iter().enumerate() {
            let key = name(*byte);
            let entry = WeakEntry {
                slot: crate::weak_map::weak_slot(b"map", &crate::weak_map::par_bytes(&key)),
                key: crate::weak_map::par_bytes(&key),
                value: crate::weak_map::par_bytes(&name(202)),
            };
            let blob = match i {
                0 => <ListParWithRandom as Serialize<ListParWithRandom>>::encode(
                    &ListParWithRandom {
                        pars: vec![SortedProc::new(key.clone())],
                        random_state: random.clone(),
                    },
                ),
                1 => <BindPattern as Serialize<BindPattern>>::encode(&BindPattern {
                    patterns: vec![SortedProc::new(key.clone())],
                    remainder: None,
                    free_count: 0,
                }),
                2 => <TaggedContinuation as Serialize<TaggedContinuation>>::encode(
                    &TaggedContinuation::ParBody(rchain_models::runtime::ParWithRandom {
                        body: SortedProc::new(key.clone()),
                        random_state: random.clone(),
                    }),
                ),
                3 => <SortedProc as Serialize<SortedProc>>::encode(&SortedProc::new(key.clone())),
                _ => crate::weak_map::par_bytes(&key),
            };
            assert!(
                crate::weak_map::contains_any(&blob, &crate::weak_map::key_patterns(&key)),
                "holder kind {i} contains the key's pattern"
            );
            blobs.push(blob);
            table_entries.push(entry);
        }
        let p = plan(&blobs, &entries(table_entries));
        assert!(p.deletes.is_empty(), "every holder kind keeps its entry");
    }

    /// A holder of a key reads the same value after a sweep (Law 137b): the held entry is not in
    /// the delete list, its value bytes are untouched.
    #[test]
    fn holder_read_unchanged_by_sweep() {
        let key = crate::weak_map::par_bytes(&name(21));
        let value = crate::weak_map::par_bytes(&name(203));
        let held = WeakEntry {
            slot: crate::weak_map::weak_slot(b"map", &key),
            key: key.clone(),
            value: value.clone(),
        };
        let unheld = entry(22, &[]);
        let p = plan(&[key.clone()], &entries(vec![held.clone(), unheld.clone()]));
        assert_eq!(p.deletes, vec![unheld.slot]);
        assert!(!p.deletes.contains(&held.slot));
        let (decoded_key, decoded_value) = crate::weak_map::decode_weak_leaf(
            &crate::weak_map::encode_weak_leaf(&held.key, &held.value),
        )
        .expect("decode");
        assert_eq!((decoded_key, decoded_value), (key, value));
    }

    /// A `collect` the deploy cannot pay for applies no deletes: the charge is checked before any
    /// entry is removed (Law 137a — the caller turns the `Err` into the deploy's failure).
    #[tokio::test]
    async fn an_unaffordable_collect_applies_no_deletes() {
        let (rt, _history) = runtime().await;
        let r = eval(&rt, SET_TERM, 7).await;
        assert!(r.succeeded());
        let checkpoint = rt.create_checkpoint().await.expect("checkpoint");
        rt.reset(checkpoint.root).await.expect("reset");
        let broke = CostAccounting::from_initial(Cost::new(1, "test"));
        let outcome = sweep_after_collect(rt.space().as_ref(), &rt.native_store(), &broke).await;
        assert!(
            outcome.is_err(),
            "the sweep refuses when it cannot be paid for"
        );
        assert_eq!(tombstones(&rt), 0, "and no entry is removed");
    }

    /// The sweep is a function of the state (Law 137b): two runtimes driven through the same set,
    /// checkpoint, collect reach the same state hash and the same native delete actions.
    #[tokio::test]
    async fn two_runtimes_from_one_state_sweep_to_one_state_hash() {
        async fn run(
            rt: &RhoRuntime,
        ) -> (
            Blake2b256Hash,
            Vec<rchain_rspace::native_store::NativeStoreAction>,
        ) {
            let r = eval(rt, SET_TERM, 30).await;
            assert!(r.succeeded(), "set: {:?}", r.errors);
            let checkpoint = rt.create_checkpoint().await.expect("checkpoint");
            rt.reset(checkpoint.root).await.expect("reset");
            let r = eval(rt, COLLECT_TERM, 31).await;
            assert!(r.succeeded(), "collect: {:?}", r.errors);
            let checkpoint = rt.create_checkpoint().await.expect("checkpoint");
            (checkpoint.root, rt.last_native_changes())
        }
        let (a, _) = runtime().await;
        let (b, _) = runtime().await;
        let (root_a, actions_a) = run(&a).await;
        let (root_b, actions_b) = run(&b).await;
        assert_eq!(root_a, root_b, "the sweep is deterministic across runtimes");
        assert_eq!(actions_a, actions_b, "and its delete actions are identical");
        assert!(
            actions_a
                .iter()
                .any(|a| matches!(a, rchain_rspace::native_store::NativeStoreAction::Delete { prefix, .. } if *prefix == PREFIX_WEAK)),
            "the collect produced a weak-table delete"
        );
    }
}
