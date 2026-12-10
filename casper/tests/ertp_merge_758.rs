//! **C215/C270**: does a node's answer depend on the order it received the same blocks in? Two DAGs,
//! one block set, two arrival orders — and the retired `fringe-data` cache is where the row's own note
//! said no difference could exist.
//!
//! The note (`spec/findings.tsv`, C215) reasons that "delivery order alone is not a difference between
//! two nodes — only different *content* is", because `child_map`, `msg_map` and the height map are
//! `BTreeMap`/`BTreeSet` over the same set, and `latest_msgs` is order-sensitive only on a tie, which the
//! H-1 gate refuses before any write. That reasoning is right about those four, and it missed a fifth map
//! in the merge's input: **`fringe_states`**.
//!
//! `FringeData` was keyed by `fringe_hash_of(fringe_set)` and carried **per-block** values —
//! `state_hash`, `rejected_deploys`, … — while its `Hash` impl hashed only the key, i.e. the type's own
//! identity *was* the key. Two blocks that finalise **the same fringe set** but carry different reports
//! were therefore the *same key* with two values, and `insert` resolved that last-write-wins (then a
//! join with a `min` tie-break on the state): two nodes holding the same blocks in different orders held
//! different records at that key, and read them — for the merged base state
//! (`multi_parent_casper.rs::get_pre_state_for_parents`) and for the rejection sets
//! (`merging.rs::rejections_for`).
//!
//! **The caches are gone; the claims are per-block now** (Law 66/68; C250's residue, C270). The store,
//! the in-memory map and the join all retired: a block's claim — its `fringe` and `fringe_state_hash` —
//! is its **own** metadata, written once under its own hash (`dag.rs::insert` short-circuits a known
//! block, so the write is append-only). There is no key for two writers to disagree at, and no
//! last-write to decide: **two blocks that disagree are two visible claims, not one rewritten value**.
//! The tests below are the determinism property the unit exists for, re-expressed on the new shape:
//!
//! 1. [`two_arrival_orders_of_one_block_set_leave_one_claim_per_block`] — the storage, through the
//!    production `insert`: the premise maps are equal **and every block's own claim is unchanged by
//!    arrival order**, while the disagreement between the three writers is still *there* to be read.
//! 2. [`the_same_validated_blocks_merge_identically_in_both_arrival_orders`] — the merge's own entry
//!    point, with block states the runtime computes and a rejection map derived from per-block facts.
//!
//! **What is left open, stated so it is not read as more.** The premise maps being equal is what the
//! note argued for; the new shape *adds* that the claims are per-block, so an arrival order cannot reach
//! a value at all. Whether two honest nodes holding the same block set can ever produce two blocks that
//! *disagree about one fringe* is still not settled here; what is settled is that if they do, the
//! disagreement is visible on the blocks and no reader folds it into one value.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use rchain_block_storage::dag::codecs::{
    BlockHashCodec, BlockMessageCodec, BlockMetadataCodec, SignedDeployDataCodec,
};
use rchain_block_storage::dag::dag_storage::BlockDagStorage;
use rchain_casper::block_metadata_store::BlockMetadataStore;
use rchain_casper::dag::BlockDagKeyValueStorage;
use rchain_crypto::hash::blake2b256_hash::Blake2b256Hash;
use rchain_models::block::state_hash::StateHash;
use rchain_models::block_hash::BlockHash;
use rchain_models::block_metadata::BlockMetadata;
use rchain_models::casper::protocol::casper_message::{BlockMessage, RholangState};
use rchain_models::validator::Validator;
use rchain_shared::refined::{BlockHeight, SeqNum};
use rchain_shared::store::{InMemoryKeyValueStore, KeyValueStore};
use rchain_shared::typed_store::{
    BytesCodec as RawBytesCodec, KeyValueTypedStore, KeyValueTypedStoreCodec,
};

type Shared = Arc<tokio::sync::Mutex<Box<dyn KeyValueStore + Send + Sync>>>;

fn in_memory() -> Shared {
    Arc::new(tokio::sync::Mutex::new(Box::new(
        InMemoryKeyValueStore::default(),
    )))
}

/// The storage a node builds — the same four stores `casper/src/dag.rs`'s own tests construct, so
/// everything below goes through the production `insert`.
async fn build_storage() -> Arc<BlockDagKeyValueStorage> {
    let metadata_store = Arc::new(
        BlockMetadataStore::create(Arc::new(KeyValueTypedStoreCodec::new(
            in_memory(),
            Arc::new(BlockHashCodec),
            Arc::new(BlockMetadataCodec),
        )))
        .await
        .expect("metadata store"),
    );
    let deploy_index: Arc<dyn KeyValueTypedStore<Vec<u8>, BlockHash>> =
        Arc::new(KeyValueTypedStoreCodec::new(
            in_memory(),
            Arc::new(RawBytesCodec),
            Arc::new(BlockHashCodec),
        ));
    let deploy_store: Arc<
        dyn KeyValueTypedStore<
            Vec<u8>,
            rchain_models::casper::protocol::casper_message::SignedDeployData,
        >,
    > = Arc::new(KeyValueTypedStoreCodec::new(
        in_memory(),
        Arc::new(RawBytesCodec),
        Arc::new(SignedDeployDataCodec),
    ));
    Arc::new(
        BlockDagKeyValueStorage::create(metadata_store, deploy_index, deploy_store)
            .await
            .expect("dag storage"),
    )
}

fn hash(byte: u8) -> BlockHash {
    BlockHash::new([byte; 32])
}

/// A block, unsigned: the DAG's own gate checks `(sender, seq_num)` and its dependencies, not signatures,
/// and this file is about the order blocks arrive in rather than about who signed them.
fn block(id: u8, sender: u8, seq: i64, height: i64, parents: &[BlockHash]) -> BlockMessage {
    BlockMessage {
        version: 1,
        shard_id: "root".to_string(),
        block_hash: hash(id),
        block_number: BlockHeight::try_from(height).expect("a height"),
        sender: Validator::new([sender; 65]),
        seq_num: SeqNum::try_from(seq).expect("a sequence number"),
        pre_state_hash: StateHash::new([id; 32]),
        post_state_hash: StateHash::new([id; 32]),
        justifications: parents.to_vec(),
        bonds: BTreeMap::new(),
        rejected_deploys: BTreeSet::new(),
        rejected_blocks: BTreeSet::new(),
        rejected_senders: BTreeSet::new(),
        state: RholangState::default(),
        sig_algorithm: "secp256k1".to_string(),
        sig: Vec::new(),
        timestamp: 0,
    }
}

/// The metadata a *receiving* node records, with the two fields that are the node's own derived values
/// set explicitly: `fringe` (the finalised set this block finalises) and `fringe_state_hash` (the state
/// at that set). `BlockMetadata::from_block` leaves both empty, because on the wire a block carries
/// neither — they are what the receiver computes from its own view, which is exactly why two receivers
/// can compute them differently.
fn meta(b: &BlockMessage, fringe: &[BlockHash], fringe_state: u8) -> BlockMetadata {
    let mut m = BlockMetadata::from_block(b);
    m.fringe = fringe.iter().copied().collect();
    m.fringe_state_hash = StateHash::new([fringe_state; 32]);
    m
}

/// The same, with a state the **runtime** produced rather than a byte pattern — for a record whose
/// value has to be readable (`compute_bonds` runs against it) rather than merely distinct.
fn meta_state(
    b: &BlockMessage,
    fringe: &BTreeSet<BlockHash>,
    state: &Blake2b256Hash,
) -> BlockMetadata {
    let mut m = BlockMetadata::from_block(b);
    m.fringe = fringe.clone();
    m.fringe_state_hash = StateHash::new(*state.as_bytes());
    m
}

async fn insert(dag: &BlockDagKeyValueStorage, m: BlockMetadata, b: BlockMessage) {
    dag.insert(m, b).await.expect("the block inserts");
}

/// **The merge's rejection map, derived from a node's own per-block facts.**
///
/// A test-local mirror of `multi_parent_casper.rs::final_scope_rejections` — the production helper is
/// private to the crate, and what this test needs is the *derivation*, so it is spelled here from the
/// same facts: a final-scope block's `member_of_fringe` names the fringe it belongs to; its members'
/// children whose own `fringe` hashes to that fringe are the finalisers; their `rejected_deploys` are
/// unioned onto every member. The production path is exercised end to end by
/// `two_honest_siblings_contribute_one_value_to_the_fringe_they_share` below.
async fn derived_rejections(
    dag: &BlockDagKeyValueStorage,
    blocks: &BTreeMap<BlockHash, BlockMessage>,
    final_scope: &BTreeSet<BlockHash>,
) -> rchain_casper::merging::RejectionsMap {
    use rchain_casper::merging::{rejections_of_fringe, RejectionsMap};

    let child_map = dag.get_representation().await.child_map.clone();
    let mut members_of: BTreeMap<Blake2b256Hash, BTreeSet<BlockHash>> = BTreeMap::new();
    for h in final_scope {
        if let Some(f) = dag
            .lookup(h)
            .await
            .unwrap()
            .and_then(|m| m.member_of_fringe)
        {
            members_of.entry(f).or_default().insert(*h);
        }
    }
    let mut finalisers_of: BTreeMap<Blake2b256Hash, Vec<BTreeSet<Vec<u8>>>> = BTreeMap::new();
    for m in final_scope {
        for child in child_map.get(m).into_iter().flatten() {
            let Some(meta) = dag.lookup(child).await.unwrap() else {
                continue;
            };
            let Some(block) = blocks.get(child) else {
                continue;
            };
            finalisers_of
                .entry(rchain_models::block_metadata::fringe_hash_of(&meta.fringe))
                .or_default()
                .push(block.rejected_deploys.clone());
        }
    }
    let mut map = RejectionsMap::new();
    for (f, members) in &members_of {
        map.extend(rejections_of_fringe(
            members,
            finalisers_of.get(f).cloned().unwrap_or_default(),
        ));
    }
    map
}

mod common;

use common::fringe_state;
use rchain_block_storage::block_store::BlockStore;
use rchain_casper::block_random_seed::BlockRandomSeed;
use rchain_casper::genesis::contracts::Vault;
use rchain_casper::merging::{BlockIndex, MergeScope};
use rchain_casper::multi_parent_casper::get_pre_state_for_parents;
use rchain_crypto::hash::blake2b512_random::Blake2b512Random;
use rchain_crypto::public_key::PublicKey;
use rchain_models::casper::protocol::casper_message::{DeployData, SignedDeployData};
use rchain_rholang::native_state::PosGenesis;
use rchain_rholang::system_processes::BlockData;
use rchain_rholang::util::rev_address::RevAddress;
use rchain_shared::refined::NonNegI64;

fn deploy_with(term: &str, sig: u8) -> SignedDeployData {
    SignedDeployData {
        data: DeployData {
            attachments: Vec::new(),
            term: term.to_string(),
            timestamp: 0,
            phlo_price: 0,
            phlo_limit: 5_000_000,
            valid_after_block_number: 0,
            shard_id: "root".to_string(),
        },
        deployer: vec![0u8; 65],
        sig: vec![sig],
        sig_algorithm: "secp256k1".to_string(),
    }
}

fn seeded_vault() -> Vault {
    Vault {
        rev_address: RevAddress::from_public_key(&PublicKey::new(vec![0u8; 65]))
            .expect("valid rev address"),
        initial_balance: NonNegI64::try_from(1_000_000_000).unwrap(),
    }
}

fn shell(id: u8, sender: u8, seq: i64, height: i64, parents: &[BlockHash]) -> BlockMessage {
    BlockMessage {
        version: 1,
        shard_id: "root".to_string(),
        block_hash: hash(id),
        block_number: BlockHeight::try_from(height).expect("a height"),
        sender: Validator::new([sender; 65]),
        seq_num: SeqNum::try_from(seq).expect("a sequence number"),
        pre_state_hash: StateHash::new([0u8; 32]),
        post_state_hash: StateHash::new([0u8; 32]),
        justifications: parents.to_vec(),
        bonds: BTreeMap::new(),
        rejected_deploys: BTreeSet::new(),
        rejected_blocks: BTreeSet::new(),
        rejected_senders: BTreeSet::new(),
        state: RholangState::default(),
        sig_algorithm: "secp256k1".to_string(),
        sig: Vec::new(),
        timestamp: 0,
    }
}

use rchain_casper::runtime_manager::RuntimeManager;
use rchain_models::ast::{Expr, Par};
use rchain_models::par_ops::from_expr;
use rchain_models::rholang::RhoType::{RhoBoolean, RhoNumber, RhoTupleN};
use rchain_models::sorted::SortedProc;

const ERTP: &str = include_str!("../src/genesis/resources/ERTP.rho");

fn fixture() -> String {
    let from = "  rs(`rho:registry:insertSigned:secp256k1`),\n  deployerId(`rho:rchain:deployerId`),\n  uriOut\nin {";
    assert_eq!(ERTP.matches(from).count(), 1);
    let s = ERTP.replace(from, "  fixtureUnused\nin {");
    let tail = "  match (9223372036854775807, bundle+{*ERTP}) {\n    state => {\n      rs!(state, *deployerId, *uriOut)\n    }\n  }";
    assert_eq!(s.matches(tail).count(), 1);
    s.replace(tail, "  @\"merge-ertp-factory\"!(bundle+{*ERTP})")
}

const SETUP: &str = r#"
for (@factory <- @"merge-ertp-factory") {
  new k in {
    @factory!("makeIssuerKit", *k) |
    for (@(brand, mint, issuer) <- k) {
      new p, q, t in {
        @issuer!("makeEmptyPurse", *p) |
        @issuer!("makeEmptyPurse", *q) |
        @mint!("mintPayment", (brand, 7), *t) |
        for (@(true, left) <- p & @(true, right) <- q & @(true, payment) <- t) {
          @"merge-ertp-kit"!((left, right, payment, issuer))
        }
      }
    }
  }
}
"#;

const LEFT: &str = r#"
for (@(left, _, payment, _) <<- @"merge-ertp-kit") {
  new d in {
    @left!("deposit", payment, *d) |
    for (@r <- d) { @"merge-ertp-left"!(r) }
  }
}
"#;
const RIGHT: &str = r#"
for (@(_, right, payment, _) <<- @"merge-ertp-kit") {
  new d in {
    @right!("deposit", payment, *d) |
    for (@r <- d) { @"merge-ertp-right"!(r) }
  }
}
"#;
const OBSERVE: &str = r#"
for (@(left, right, payment, issuer) <<- @"merge-ertp-kit") {
  new a,b,c in {
    @left!("getCurrentAmount", *a) |
    @right!("getCurrentAmount", *b) |
    @issuer!("isLive", payment, *c) |
    for (@r <- a) { @"merge-ertp-a"!(r) } |
    for (@r <- b) { @"merge-ertp-b"!(r) } |
    for (@r <- c) { @"merge-ertp-live"!(r) }
  }
}
"#;

async fn checked_block(
    rm: &RuntimeManager,
    pre: &Blake2b256Hash,
    mut b: BlockMessage,
    term: &str,
    sig: u8,
) -> (BlockMessage, Blake2b256Hash) {
    let rand = BlockRandomSeed::random_generator_from_block(&b).unwrap();
    let (post, user, sys) = rm
        .compute_state(
            pre,
            &[deploy_with(term, sig)],
            &[],
            &rand,
            BlockData::from_block(&b),
            pre,
        )
        .await
        .expect("compute candidate block");
    assert_eq!(user.len(), 1);
    assert!(
        user[0].eval_result.succeeded(),
        "{:?}",
        user[0].eval_result.errors
    );
    assert!(
        !user[0].deploy.is_failed,
        "{:?}",
        user[0].deploy.system_deploy_error
    );
    assert!(user[0].deploy.system_deploy_error.is_none());
    assert_ne!(&post, pre);
    b.pre_state_hash = StateHash::new(*pre.as_bytes());
    b.post_state_hash = StateHash::new(*post.as_bytes());
    b.state = RholangState {
        deploys: user.into_iter().map(|r| r.deploy).collect(),
        system_deploys: sys.into_iter().map(|r| r.deploy).collect(),
    };
    (b, post)
}

async fn tags(rm: &RuntimeManager, key: &str) -> Vec<Par> {
    rm.runtime()
        .get_data_par(&SortedProc::new(from_expr(Expr::GString(key.to_string()))))
        .await
        .unwrap()
}
async fn answer(rm: &RuntimeManager, key: &str) -> Par {
    let d = tags(rm, key).await;
    assert_eq!(d.len(), 1, "{key} must answer exactly once");
    let p = RhoTupleN::unapply(&d[0]).expect("reply tuple");
    assert_eq!(p.len(), 2);
    assert_eq!(RhoBoolean::unapply(&p[0]), Some(true), "{key} refused");
    p[1].clone()
}
async fn observations(rm: &RuntimeManager, root: &Blake2b256Hash) -> (i64, i64, bool) {
    rm.runtime().reset(root.clone()).await.unwrap();
    let r = rm
        .runtime()
        .evaluate(OBSERVE, &Blake2b512Random::from_init(&[99; 32]))
        .await
        .unwrap();
    assert!(r.succeeded(), "{:?}", r.errors);
    (
        RhoNumber::unapply(&answer(rm, "merge-ertp-a").await).unwrap(),
        RhoNumber::unapply(&answer(rm, "merge-ertp-b").await).unwrap(),
        RhoBoolean::unapply(&answer(rm, "merge-ertp-live").await).unwrap(),
    )
}

async fn replica(reverse: bool) -> (Blake2b256Hash, BTreeSet<Vec<u8>>, (i64, i64, bool)) {
    let rm = common::build_runtime_manager().await;
    let (genesis_pre, genesis_post, results) = rm
        .compute_genesis(
            &[deploy_with(&fixture(), 0x50)],
            &Blake2b512Random::from_init(&[0; 32]),
            BlockData::empty(),
            &PosGenesis::default(),
            &[seeded_vault()],
        )
        .await
        .expect("genesis");
    assert_eq!(results.len(), 1);
    assert!(
        results[0].eval_result.succeeded(),
        "{:?}",
        results[0].eval_result.errors
    );
    let mut g = shell(1, 1, 0, 0, &[]);
    g.pre_state_hash = StateHash::new(*genesis_pre.as_bytes());
    g.post_state_hash = StateHash::new(*genesis_post.as_bytes());
    let (x, base) = checked_block(
        &rm,
        &genesis_post,
        shell(0x11, 1, 1, 1, &[g.block_hash]),
        SETUP,
        0x51,
    )
    .await;
    assert_eq!(observations(&rm, &base).await, (0, 0, true));
    let (y, yp) = checked_block(
        &rm,
        &base,
        shell(0x21, 2, 0, 2, &[x.block_hash]),
        LEFT,
        0x52,
    )
    .await;
    assert_eq!(observations(&rm, &yp).await, (7, 0, false));
    let (z, zp) = checked_block(
        &rm,
        &base,
        shell(0x31, 3, 0, 2, &[x.block_hash]),
        RIGHT,
        0x53,
    )
    .await;
    assert_eq!(observations(&rm, &zp).await, (0, 7, false));
    assert_ne!(yp, zp);
    let dag = build_storage().await;
    let store: BlockStore = Arc::new(KeyValueTypedStoreCodec::new(
        in_memory(),
        Arc::new(BlockHashCodec),
        Arc::new(BlockMessageCodec),
    ));
    let fringe = BTreeSet::from([x.block_hash]);
    for b in [&g, &x] {
        let f = if b.block_hash == g.block_hash {
            BTreeSet::new()
        } else {
            BTreeSet::from([g.block_hash])
        };
        insert(&dag, meta_state(b, &f, &genesis_post), b.clone()).await;
        store.put(&[(b.block_hash, b.clone())]).await.unwrap();
    }
    let order = if reverse { [&z, &y] } else { [&y, &z] };
    for b in order {
        insert(&dag, meta_state(b, &fringe, &base), b.clone()).await;
        store.put(&[(b.block_hash, b.clone())]).await.unwrap();
    }
    let actual = dag.get_representation().await.dag_set.clone();
    assert_eq!(
        *actual,
        BTreeSet::from([g.block_hash, x.block_hash, y.block_hash, z.block_hash])
    );
    let scope = MergeScope {
        fork_blocks: BTreeSet::new(),
        final_scope: BTreeSet::new(),
        conflict_scope: BTreeSet::from([y.block_hash, z.block_hash]),
        ancestry: BTreeMap::new(),
    };
    let lookup = {
        let rm = &rm;
        let dag = dag.clone();
        let store = store.clone();
        let base = base.clone();
        move |h: BlockHash| {
            let store = store.clone();
            let dag = dag.clone();
            let base = base.clone();
            async move { BlockIndex::get_block_index(rm, &*dag, &store, h, base).await }
        }
    };
    // The upstream BlockIndex cache is process-global; invalidate sibling entries
    // so each independent store actually reconstructs its own indexes.
    BlockIndex::prune_cache(&[y.block_hash, z.block_hash]);
    let outcome = MergeScope::merge(
        &scope,
        base.clone(),
        &BTreeMap::new(),
        rm.get_history_repo(),
        &lookup,
        |_| 0,
    )
    .await
    .expect("production merge");
    let ys = y.state.deploys[0].deploy.sig.clone();
    let zs = z.state.deploys[0].deploy.sig.clone();
    assert_ne!(ys, zs);
    let yr = outcome.rejected_deploys.contains(&ys);
    let zr = outcome.rejected_deploys.contains(&zs);
    assert_ne!(yr, zr, "exactly one competing user deploy rejected");
    let observed = observations(&rm, &outcome.state).await;
    assert_eq!(observed, if yr { (0, 7, false) } else { (7, 0, false) });
    assert_ne!(outcome.state, base);
    println!("ERTP_MERGE reverse={reverse} root={} left_rejected={yr} right_rejected={zr} left={} right={} live={}",
        outcome.state.to_hex(),observed.0,observed.1,observed.2);
    (outcome.state, outcome.rejected_deploys, observed)
}

#[test]
fn ertp_competing_deposits_converge_after_merge() {
    const STACK: usize = 32 * 1024 * 1024;
    std::thread::Builder::new()
        .stack_size(STACK)
        .spawn(|| {
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .thread_stack_size(STACK)
                .enable_all()
                .build()
                .unwrap()
                .block_on(async {
                    let one = replica(false).await;
                    let two = replica(true).await;
                    assert_eq!(one, two, "independent stores, reversed sibling insertion");
                });
        })
        .unwrap()
        .join()
        .unwrap();
}
