//! Property tests for RSpace Laws 7–11 (A7).
//!
//! Randomized (`proptest`) invariants: join commutativity (Law 7), deterministic COMM (Law 8),
//! and Merkle determinism under insertion reordering (Law 10).

use crate::errors::RSpaceError;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use proptest::prelude::*;

use rchain_crypto::hash::blake2b256_hash::Blake2b256Hash;
use rchain_shared::store::{InMemoryKeyValueStore, KeyValueStore};
use rchain_shared::typed_store::{BytesCodec, KeyValueTypedStoreCodec};

use crate::concurrent::channel_queue::{ChannelClaimQueue, WriteRecord};
use crate::hashing::stable_hash_provider::hash_channels;
use crate::history::codecs::Blake2b256HashCodec;
use crate::history::history_action::HistoryAction;
use crate::history::key_segment::KeySegment;
use crate::history::radix_tree::{empty_node, RadixTreeImpl};
use crate::internal::{ConsumeCandidate, Datum};
use crate::merger::channel_change::ChannelChange;
use crate::merger::state_change::StateChange;
use crate::trace::event::{Comm, Consume, Produce};

fn in_memory_tree() -> RadixTreeImpl {
    let shared: rchain_shared::typed_store::SharedStore = Arc::new(tokio::sync::Mutex::new(
        Box::new(InMemoryKeyValueStore::default()) as Box<dyn KeyValueStore + Send + Sync>,
    ));
    let typed = Arc::new(KeyValueTypedStoreCodec::new(
        shared,
        Arc::new(Blake2b256HashCodec),
        Arc::new(BytesCodec),
    ));
    RadixTreeImpl::new(typed)
}

/// A strategy producing an arbitrary `ChannelChange<Vec<u8>>`.
fn arb_channel_change() -> impl Strategy<Value = ChannelChange<Vec<u8>>> {
    (
        prop::collection::vec(prop::collection::vec(any::<u8>(), 0..4), 0..4),
        prop::collection::vec(prop::collection::vec(any::<u8>(), 0..4), 0..4),
    )
        .prop_map(|(added, removed)| ChannelChange { added, removed })
}

/// Build a `StateChange` (datums-only) from `(byte-key, change)` pairs.
fn state_change_from(items: &[(u8, ChannelChange<Vec<u8>>)]) -> StateChange {
    StateChange {
        datums_changes: items
            .iter()
            .map(|(k, v)| (Blake2b256Hash::from_bytes([*k; 32]), v.clone()))
            .collect(),
        ..Default::default()
    }
}

/// A strategy producing an arbitrary `StateChange` over a small key space, **including the join map** —
/// the half where the merge is a right-biased overwrite rather than a concatenation, which is what makes
/// associativity worth testing instead of obvious.
fn arb_state_change() -> impl Strategy<Value = StateChange> {
    let key = || prop::collection::vec(any::<u8>(), 0..3);
    (
        prop::collection::btree_map(any::<u8>(), arb_channel_change(), 0..5),
        prop::collection::btree_map(key(), arb_channel_change(), 0..5),
        prop::collection::btree_map(key(), any::<u8>(), 0..5),
    )
        .prop_map(|(datums, konts, joins)| StateChange {
            datums_changes: datums
                .into_iter()
                .map(|(k, v)| (Blake2b256Hash::from_bytes([k; 32]), v))
                .collect(),
            kont_changes: konts.into_iter().map(|(k, v)| (hashes(&k), v)).collect(),
            consume_channels_to_join_serialized_map: joins
                .into_iter()
                .map(|(k, v)| (hashes(&k), vec![v]))
                .collect(),
        })
}

/// The `Vec<Blake2b256Hash>` a `StateChange`'s multi-channel keys are made of.
fn hashes(bytes: &[u8]) -> Vec<Blake2b256Hash> {
    bytes
        .iter()
        .map(|b| Blake2b256Hash::from_bytes([*b; 32]))
        .collect()
}

proptest! {
    /// Law 7: a join's hash is independent of channel order.
    #[test]
    fn law7_join_hash_commutes(channels in prop::collection::vec(".*", 0..16)) {
        let mut shuffled = channels.clone();
        shuffled.reverse();
        prop_assert_eq!(hash_channels(&channels), hash_channels(&shuffled));
    }

    /// Law 8: `Comm::apply` produces a deterministic (sorted) produce order.
    #[test]
    fn law8_comm_sorts_produces(
        triples in prop::collection::vec(
            (any::<[u8; 32]>(), any::<[u8; 32]>(), any::<bool>()),
            1..32,
        )
    ) {
        let candidates: Vec<ConsumeCandidate<String, String>> = triples
            .iter()
            .map(|(ch, h, persist)| {
                let source = Produce::from_hash(
                    Blake2b256Hash::from_bytes(*ch),
                    Blake2b256Hash::from_bytes(*h),
                    *persist,
                );
                ConsumeCandidate {
                    channel: "c".to_string(),
                    datum: Datum {
                        a: "a".to_string(),
                        persist: *persist,
                        source,
                    },
                    removed_datum: "a".to_string(),
                    datum_index: 0,
                }
            })
            .collect();
        let consume = Consume::from_hash(vec![], Blake2b256Hash::from_bytes([0u8; 32]), false);
        let comm = Comm::apply(&candidates, consume, BTreeSet::new(), |_| BTreeMap::new());
        let sorted = comm.produces.windows(2).all(|w| {
            (w[0].channels_hash, w[0].hash, w[0].persistent)
                <= (w[1].channels_hash, w[1].hash, w[1].persistent)
        });
        prop_assert!(sorted);
    }

    /// Law 23: **read-determinism** — an effect's commit outcome and event trace are a function of the
    /// state it *reads*, not of the order that state happened to be presented in. `Comm::apply`
    /// receives its candidates in whatever order the space produced them, so the whole event must
    /// depend only on the multiset: permute the input and the event is the same event. That is what
    /// makes a commit reproducible on another node and on replay.
    ///
    /// This is the stronger sibling of the law 8 property above, and the pair is the point: law 8
    /// checks that the *produces come out sorted* (the mechanism), law 23 checks that permuting the
    /// *input* leaves the event unchanged (the property the mechanism exists for). A `Comm::apply`
    /// that sorted nothing would pass neither; one that sorted only for display would pass law 8 and
    /// fail here.
    #[test]
    fn law23_read_state_determines_outcome(
        triples in prop::collection::vec(
            (any::<[u8; 32]>(), any::<[u8; 32]>(), any::<bool>()),
            1..32,
        ),
        rotation in any::<prop::sample::Index>(),
    ) {
        let candidates: Vec<ConsumeCandidate<String, String>> = triples
            .iter()
            .map(|(ch, h, persist)| {
                let source = Produce::from_hash(
                    Blake2b256Hash::from_bytes(*ch),
                    Blake2b256Hash::from_bytes(*h),
                    *persist,
                );
                ConsumeCandidate {
                    channel: "c".to_string(),
                    datum: Datum {
                        a: "a".to_string(),
                        persist: *persist,
                        source,
                    },
                    removed_datum: "a".to_string(),
                    datum_index: 0,
                }
            })
            .collect();
        // The same state, read in a different order: a rotation is a permutation, and it keeps any
        // duplicate candidates in place relative to each other.
        let mut permuted = candidates.clone();
        permuted.rotate_left(rotation.index(candidates.len()));

        let consume = Consume::from_hash(vec![], Blake2b256Hash::from_bytes([0u8; 32]), false);
        let event = Comm::apply(
            &candidates,
            consume.clone(),
            BTreeSet::new(),
            |_| BTreeMap::new(),
        );
        let rotated = Comm::apply(&permuted, consume, BTreeSet::new(), |_| BTreeMap::new());
        prop_assert_eq!(
            event,
            rotated,
            "the commit outcome must be the same for the same state read, whatever order it arrived in"
        );
    }

    /// Law 10: the radix-tree root hash is independent of insertion order. Keys are fixed-length
    /// (the Scala asserts every prefix in a subtree has equal length, so variable-length keys are
    /// out of contract).
    #[test]
    fn law10_merkle_root_is_insertion_order_independent(
        pairs in prop::collection::btree_map(
            prop::collection::vec(any::<u8>(), 4),
            any::<[u8; 32]>(),
            1..32,
        )
    ) {
        let actions: Vec<HistoryAction> = pairs
            .iter()
            .map(|(k, v)| HistoryAction::Insert {
                key: KeySegment::try_from(k.clone()).expect("test keys are short"),
                hash: Blake2b256Hash::from_bytes(*v),
            })
            .collect();
        let mut reversed = actions.clone();
        reversed.reverse();

        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let (h1, h2) = rt.block_on(async {
            let root = empty_node();
            let (_, h1) = in_memory_tree()
                .save_and_commit(&root, &actions)
                .await
                .unwrap()
                .unwrap();
            let (_, h2) = in_memory_tree()
                .save_and_commit(&root, &reversed)
                .await
                .unwrap()
                .unwrap();
            (h1, h2)
        });
        prop_assert_eq!(h1, h2);
    }

    /// Law 9: `ChannelChange.combine` is a monoid (associative + identity).
    #[test]
    fn law9_channel_change_is_monoid(
        a in arb_channel_change(),
        b in arb_channel_change(),
        c in arb_channel_change(),
    ) {
        prop_assert_eq!(
            ChannelChange::combine(&ChannelChange::combine(&a, &b), &c),
            ChannelChange::combine(&a, &ChannelChange::combine(&b, &c))
        );
        prop_assert_eq!(ChannelChange::combine(&a, &ChannelChange::empty()), a.clone());
        prop_assert_eq!(ChannelChange::combine(&ChannelChange::empty(), &a), a);
    }

    /// Law 9: non-conflicting (disjoint) `StateChange`s commute.
    #[test]
    fn law9_disjoint_state_changes_commute(
        left in prop::collection::btree_map(any::<u8>(), arb_channel_change(), 0..8),
        right in prop::collection::btree_map(any::<u8>(), arb_channel_change(), 0..8),
    ) {
        let right_disjoint: Vec<(u8, ChannelChange<Vec<u8>>)> = right
            .into_iter()
            .filter(|(k, _)| !left.contains_key(k))
            .collect();
        let left_items: Vec<(u8, ChannelChange<Vec<u8>>)> = left.into_iter().collect();
        let a = state_change_from(&left_items);
        let b = state_change_from(&right_disjoint);
        prop_assert_eq!(StateChange::combine(&a, &b), StateChange::combine(&b, &a));
    }

    /// Law 9: `StateChange::combine` is **associative** — the law `casper/src/merging.rs`'s merge fold
    /// relies on (`to_merge.iter().fold(StateChange::empty(), |acc, b| StateChange::combine(&acc, …))`).
    /// It had no test: the unit test *named* `combine_is_associative` (`state_change.rs:203-238`) pins
    /// empty-is-identity and a sorted-multiset agreement instead, by its own comment (AUDIT C43). The
    /// join map is what makes this worth asserting rather than assuming — it is a right-biased
    /// overwrite, so a contested key is decided by the last operand in both groupings, and the property
    /// exercises overlapping keys deliberately.
    #[test]
    fn law9_state_change_combine_is_associative(
        a in arb_state_change(),
        b in arb_state_change(),
        c in arb_state_change(),
    ) {
        prop_assert_eq!(
            StateChange::combine(&StateChange::combine(&a, &b), &c),
            StateChange::combine(&a, &StateChange::combine(&b, &c))
        );
    }

    /// Law 20: on the claim queue, every channel's commit sequence is path-nondecreasing (ties in
    /// arrival order) and at most one claim executes on a channel at any instant.
    #[test]
    fn law20_per_channel_path_order(
        claims in prop::collection::vec(
            (0u64..8, prop::collection::vec(0u8..4, 1..4)),
            0..12,
        )
    ) {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(4)
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let queue = Arc::new(ChannelClaimQueue::<u8, u64>::new());
            let guards: Vec<_> = claims
                .iter()
                .map(|(path, channels)| queue.claim(*path, channels))
                .collect();
            let order: Arc<std::sync::Mutex<Vec<(u64, Vec<u8>)>>> =
                Arc::new(std::sync::Mutex::new(Vec::new()));
            let inside: Arc<std::sync::Mutex<BTreeMap<u8, usize>>> =
                Arc::new(std::sync::Mutex::new(BTreeMap::new()));

            let mut tasks = Vec::new();
            for guard in guards {
                let order = order.clone();
                let inside = inside.clone();
                tasks.push(tokio::spawn(async move {
                    let _lease = guard.wait_at_head().await;
                    {
                        let mut marks = inside.lock().unwrap();
                        for channel in guard.channels() {
                            let mark = marks.entry(*channel).or_insert(0);
                            assert_eq!(*mark, 0, "two claims ran on the same channel at once");
                            *mark += 1;
                        }
                    }
                    order
                        .lock()
                        .unwrap()
                        .push((*guard.path(), guard.channels().to_vec()));
                    tokio::task::yield_now().await;
                    let mut marks = inside.lock().unwrap();
                    for channel in guard.channels() {
                        *marks.get_mut(channel).unwrap() -= 1;
                    }
                }));
            }
            for task in tasks {
                tokio::time::timeout(std::time::Duration::from_secs(10), task)
                    .await
                    .expect("claim queue deadlocked (Law 20 deadlock freedom)")
                    .unwrap();
            }

            let order = order.lock().unwrap();
            let mut by_channel: BTreeMap<u8, Vec<u64>> = BTreeMap::new();
            for (path, channels) in order.iter() {
                for channel in channels {
                    by_channel.entry(*channel).or_default().push(*path);
                }
            }
            for (_, paths) in by_channel {
                for window in paths.windows(2) {
                    prop_assert!(window[0] <= window[1], "per-channel path order violated");
                }
            }
            Ok(())
        })
        .unwrap();
    }

    /// Law 24 (instrumentation): the queue's skew signal flips exactly when a DFS-earlier claim
    /// lands on a channel while a DFS-later claim holds the head lease there (the S.3 enqueue
    /// window), never on an unheld channel or the holder's own phase-two re-insert — while the
    /// Law 24 record layer validates each claim against its channel's newest write: with
    /// validation enabled, a claim acquires iff every claimed channel's newest write is
    /// strictly path-earlier (unwritten channels count as initial state), and the per-channel
    /// version counter counts recorded writes, never acquisitions.
    #[test]
    fn law24_record_layer_and_validation(
        executing_path in 2u64..8,
        burst in prop::collection::vec((0u64..10, 0u8..4), 0..8),
        writes in prop::collection::vec((0u8..4, 0u64..2, any::<bool>()), 0..6),
    ) {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let queue = Arc::new(ChannelClaimQueue::<u8, u64>::new());
            queue.set_validation_enabled(true);

            // Seed the write-record layer. Every seeded write is strictly earlier than the
            // executing claim (paths < 2), so the holder's own acquisitions always validate.
            let mut expected_versions = [0u64; 4];
            let mut newest: [Option<(u64, bool)>; 4] = [None; 4];
            for (channel, path, polarity) in &writes {
                queue.record_write(channel, path, *polarity);
                expected_versions[*channel as usize] += 1;
                newest[*channel as usize] = Some((*path, *polarity));
            }

            // The executing claim holds the head lease on channels 0 and 1 while the burst
            // lands — its entry stays at `entries[0]`, so only a strictly-smaller path can land
            // at the front and trip the signal (equal paths land behind it).
            let mut holder = queue.claim(executing_path, &[0u8, 1]);
            let _lease = holder.wait_at_head().await.unwrap();
            prop_assert_eq!(
                queue.channel_version(&0u8),
                expected_versions[0],
                "acquisitions must not bump the write count on channel 0"
            );
            prop_assert_eq!(
                queue.channel_version(&2u8),
                expected_versions[2],
                "acquisitions must not bump the write count on channel 2"
            );
            prop_assert!(!queue.observed_skew(), "no window before the burst");

            // The burst: random-path claims on random channels while the lease is held. A claim
            // flips the signal iff it lands at the front of a held channel — its path is
            // strictly smaller than the executing claim's.
            let expected_flip = burst
                .iter()
                .any(|(path, channel)| *channel <= 1 && *path < executing_path);
            let mut burst_guards = Vec::new();
            for (path, channel) in &burst {
                burst_guards.push(queue.claim(*path, &[*channel]));
            }
            prop_assert_eq!(
                queue.observed_skew(),
                expected_flip,
                "the skew signal must reflect the enqueue window exactly"
            );

            // The holder's own phase-two re-insert on fresh channels must not flip the signal
            // (no other claim executes there).
            let skew_before = queue.observed_skew();
            holder.claim_more(&[2u8, 3]);
            prop_assert_eq!(
                queue.observed_skew(),
                skew_before,
                "the holder's own claim_more must not skew"
            );

            // Release the lease (dropping the holder); `HeadLease` is a `Copy` token, so
            // dropping it is a no-op. Each burst claim then acquires iff Law 24 validates it —
            // its channel's newest write is strictly path-earlier (or the channel is unwritten).
            // Outcomes are order-independent: the record only changes via `record_write`, and
            // the test writes nothing during the burst.
            drop(holder);
            let mut tasks = Vec::new();
            for (guard, (path, channel)) in burst_guards.into_iter().zip(burst.iter()) {
                let (path, channel) = (*path, *channel);
                let expected = newest[channel as usize]
                    .map_or(true, |(writer, _)| writer < path);
                tasks.push(tokio::spawn(async move {
                    let acquired = guard.wait_at_head().await.is_ok();
                    (acquired, expected, path, channel)
                }));
            }
            for task in tasks {
                let (acquired, expected, path, channel) =
                    tokio::time::timeout(std::time::Duration::from_secs(10), task)
                        .await
                        .expect("burst claim deadlocked (Law 20 deadlock freedom)")
                        .unwrap();
                prop_assert_eq!(
                    acquired,
                    expected,
                    "Law 24 validation outcome for path {} on channel {}",
                    path,
                    channel
                );
            }
            for channel in 0u8..4 {
                prop_assert_eq!(
                    queue.channel_version(&channel),
                    expected_versions[channel as usize],
                    "version counter must count writes, not acquisitions, on channel {}",
                    channel
                );
                let expected_newest = newest[channel as usize].map(|(path, polarity)| WriteRecord {
                    path,
                    version: expected_versions[channel as usize],
                    polarity,
                });
                prop_assert_eq!(
                    queue.last_write(&channel),
                    expected_newest,
                    "newest write on channel {}",
                    channel
                );
            }
            Ok(())
        })
        .unwrap();
    }
}

// --- Law 11: replay determinism --------------------------------------------------------------

/// A trivial matcher: any pattern matches any datum, which is enough to produce COMM events.
struct AnyMatch;
impl crate::match_::Match<String, String> for AnyMatch {
    fn get(&self, _p: &String, a: &String) -> Result<Option<String>, RSpaceError> {
        Ok(Some(a.clone()))
    }
}

/// A play + replay pair over a fresh in-memory store (the fixture `replay_rspace.rs`'s tests use).
async fn play_and_replay() -> (
    Arc<crate::rspace::RSpace<String, String, String, String>>,
    crate::replay_rspace::ReplayRSpace<String, String, String, String>,
) {
    use rchain_shared::store_manager::InMemoryStoreManager;

    use crate::factory::create_history_repository;
    use crate::hot_store::InMemHotStore;

    let manager = InMemoryStoreManager::default();
    let history = create_history_repository::<String, String, String, String>(&manager, "law11")
        .await
        .expect("history repository");
    let reader = history.get_history_reader(history.root()).await;
    let hot = Arc::new(InMemHotStore::new(reader.base()));
    crate::rspace::RSpace::create_with_replay(
        history,
        hot,
        Arc::new(AnyMatch),
        crate::rspace::JoinCleanupMode::Legacy,
    )
}

/// A random operation script: `(is_produce, persist, channel, payload)`.
fn arb_ops() -> impl Strategy<Value = Vec<(bool, bool, u8, u8)>> {
    prop::collection::vec((any::<bool>(), any::<bool>(), 0u8..3, 0u8..3), 0..8)
}

proptest! {
    /// **Law 11: replay determinism.** Replaying the *same* operations against the trace the play
    /// space recorded checks clean — `check_replay_data` reports a divergence only when the replay
    /// produces a COMM the recording does not contain (`unused_comm_event`). Randomized over produce
    /// and consume scripts, so the recording is exercised with matches, misses, peeks and persistent
    /// operations rather than one hand-picked shape.
    #[test]
    fn law11_a_replayed_script_matches_its_recording(ops in arb_ops()) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("a runtime");
        runtime.block_on(async {
            use crate::i_space::ISpace;
            use crate::i_replay_space::IReplaySpace;
            use crate::tuple_space::Tuplespace;

            let (play, replay) = play_and_replay().await;

            // The replay must start from the state the play started from, so the checkpoint is taken
            // *before* the script. `create_checkpoint` also drains the event log, so `recorded` below
            // then holds exactly this script's events. Taking it after the script rigs the replay with
            // the play's *end* state — a replay that starts half-finished and diverges wherever the
            // final state still holds something.
            let root = play.create_checkpoint().await.expect("checkpoint").root;

            // Play the script, recording the trace.
            for (is_produce, persist, channel, payload) in &ops {
                let channel = format!("c{channel}");
                let payload = format!("d{payload}");
                if *is_produce {
                    play.produce(channel, payload, *persist).await.expect("play produce");
                } else {
                    play.consume(
                        &[channel],
                        &["pattern".to_string()],
                        "continuation".to_string(),
                        if *persist {
                            crate::internal::WaiterShape::Persistent
                        } else {
                            crate::internal::WaiterShape::Linear
                        },
                    )
                    .await
                    .expect("play consume");
                }
            }
            let recorded = play.create_soft_checkpoint().await.log;

            // Rig the replay with the recording and replay the same script.
            replay.rig_and_reset(root, recorded).await.expect("rig");
            for (is_produce, persist, channel, payload) in &ops {
                let channel = format!("c{channel}");
                let payload = format!("d{payload}");
                if *is_produce {
                    replay.produce(channel, payload, *persist).await.expect("replay produce");
                } else {
                    replay
                        .consume(
                            &[channel],
                            &["pattern".to_string()],
                            "continuation".to_string(),
                            if *persist {
                                crate::internal::WaiterShape::Persistent
                            } else {
                                crate::internal::WaiterShape::Linear
                            },
                        )
                        .await
                        .expect("replay consume");
                }
            }
            prop_assert!(
                replay.check_replay_data().await.is_ok(),
                "a replay of its own recording must check clean"
            );
            Ok(())
        })?;
    }
}

// --- Law 130: the reverse join index follows the ordinary waiter row ------------------------

/// A space over a fresh in-memory store under a chosen join-cleanup rule.
async fn space_with_cleanup(
    mode: crate::rspace::JoinCleanupMode,
    name: &str,
) -> Arc<crate::rspace::RSpace<String, String, String, String>> {
    use rchain_shared::store_manager::InMemoryStoreManager;

    use crate::factory::create_history_repository;
    use crate::hot_store::InMemHotStore;

    let manager = InMemoryStoreManager::default();
    let history = create_history_repository::<String, String, String, String>(&manager, name)
        .await
        .expect("history repository");
    let reader = history.get_history_reader(history.root()).await;
    Arc::new(crate::rspace::RSpace::new(
        history,
        Arc::new(InMemHotStore::new(reader.base())),
        Arc::new(AnyMatch),
        mode,
    ))
}

/// `(is_produce, kind, channel, payload)` where kind 0 = linear, 1 = peek, 2 = persistent.
fn arb_waiter_ops() -> impl Strategy<Value = Vec<(bool, u8, u8, u8)>> {
    prop::collection::vec((any::<bool>(), 0u8..3, 0u8..3, 0u8..3), 0..10)
}

/// Check the Law 130a invariant for every single-channel join key touched by a script.
async fn assert_single_channel_index_sound(
    space: &crate::rspace::RSpace<String, String, String, String>,
    channels: &[String],
) {
    let snap = space.current_store().snapshot().await;
    for channel in channels {
        let key = vec![channel.clone()];
        let ordinary_nonempty = snap
            .continuations
            .get(&key)
            .map(|row| !row.is_empty())
            .unwrap_or(false);
        let installed = snap.installed_continuations.contains_key(&key);
        let ordinary_entries = snap
            .joins
            .get(channel)
            .map(|joins| joins.iter().filter(|j| **j == key).count())
            .unwrap_or(0);
        let installed_entries = snap
            .installed_joins
            .get(channel)
            .map(|joins| joins.iter().filter(|j| **j == key).count())
            .unwrap_or(0);
        assert_eq!(
            ordinary_entries,
            usize::from(ordinary_nonempty),
            "ordinary join index disagrees with row for {key:?}"
        );
        assert_eq!(
            installed_entries,
            usize::from(installed),
            "installed join index disagrees with installed row for {key:?}"
        );
    }
}

proptest! {
    /// **Law 130a: the reverse join index tracks non-empty ordinary rows** across randomized
    /// linear, peek and persistent waiter scripts under `PreserveWaiting`, including the last
    /// waiter removing the join and the installed index never changing.
    #[test]
    fn law130_join_index_tracks_nonempty_waiter_rows(ops in arb_waiter_ops()) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("a runtime");
        runtime.block_on(async {
            use crate::tuple_space::Tuplespace;

            let space = space_with_cleanup(crate::rspace::JoinCleanupMode::PreserveWaiting, "law130a").await;
            let channels: Vec<String> = (0u8..3).map(|c| format!("c{c}")).collect();
            for (i, (is_produce, kind, channel, payload)) in ops.iter().enumerate() {
                let channel = format!("c{channel}");
                let payload = format!("d{payload}");
                if *is_produce {
                    space
                        .produce(channel, payload, false)
                        .await
                        .expect("produce");
                } else {
                    let waiter = match *kind {
                        1 => crate::internal::WaiterShape::Peek,
                        2 => crate::internal::WaiterShape::Persistent,
                        _ => crate::internal::WaiterShape::Linear,
                    };
                    space
                        .consume(
                            &[channel],
                            &["pattern".to_string()],
                            format!("k{i}"),
                            waiter,
                        )
                        .await
                        .expect("consume");
                }
                assert_single_channel_index_sound(&space, &channels).await;
            }
            Ok::<(), proptest::test_runner::TestCaseError>(())
        })?;
    }
}

/// **Law 130a's legacy falsifier:** under `Legacy`, the first of two peeks removes the shared
/// join while the second waiter remains in the row, and a later produce cannot reach it.
#[tokio::test]
async fn law130_legacy_cleanup_orphans_a_remaining_waiter() {
    use crate::tuple_space::Tuplespace;

    let space = space_with_cleanup(crate::rspace::JoinCleanupMode::Legacy, "law130a-legacy").await;
    let channel = "shared".to_string();
    let key = vec![channel.clone()];
    for reader in ["first", "second"] {
        assert!(space
            .consume(
                &key,
                &["pattern".to_string()],
                reader.to_string(),
                crate::internal::WaiterShape::Peek,
            )
            .await
            .expect("consume")
            .is_none());
    }
    assert!(space
        .produce(channel.clone(), "d1".to_string(), false)
        .await
        .expect("produce")
        .is_some());

    let snap = space.current_store().snapshot().await;
    assert_eq!(
        snap.continuations.get(&key).map(Vec::len),
        Some(1),
        "a waiter remains in the ordinary row"
    );
    assert!(
        snap.joins
            .get(&channel)
            .map(|joins| joins.is_empty())
            .unwrap_or(true),
        "the legacy rule removed the join although a waiter remains"
    );
    assert!(space
        .produce(channel, "d2".to_string(), false)
        .await
        .expect("produce")
        .is_none());
}
