//! Bounded ERTP sibling-merge witness using production DAG storage and merge.
//! Helpers adapted from merge_determinism.rs. Not a live validator-network test.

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

mod common;

use rchain_block_storage::block_store::BlockStore;
use rchain_casper::block_random_seed::BlockRandomSeed;
use rchain_casper::genesis::contracts::Vault;
use rchain_casper::merging::{BlockIndex, IndexStats, MergeScope};
use rchain_crypto::hash::blake2b512_random::Blake2b512Random;
use rchain_crypto::public_key::PublicKey;
use rchain_models::casper::protocol::casper_message::{DeployData, SignedDeployData};
use rchain_rholang::merging::encode_mergeable_key;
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

const ERTP: &str = include_str!("fixtures/ertp_758.rho");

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
    b.pre_state_hash = StateHash::new(*pre.as_bytes());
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
    let rm = common::build_runtime_manager()
        .await
        .with_genesis_vaults(vec![seeded_vault()]);
    let mut g = shell(1, 1, 0, 0, &[]);
    let genesis_rand = BlockRandomSeed::random_generator_from_block(&g).unwrap();
    let (genesis_pre, genesis_post, results) = rm
        .compute_genesis(
            &[deploy_with(&fixture(), 0x50)],
            &genesis_rand,
            BlockData::from_block(&g),
            rm.genesis_pos(),
            rm.genesis_vaults(),
        )
        .await
        .expect("genesis");
    assert_eq!(results.len(), 1);
    assert!(
        results[0].eval_result.succeeded(),
        "{:?}",
        results[0].eval_result.errors
    );
    g.pre_state_hash = StateHash::new(*genesis_pre.as_bytes());
    g.post_state_hash = StateHash::new(*genesis_post.as_bytes());
    g.state.deploys = results.into_iter().map(|r| r.deploy).collect();
    assert_eq!(g.state.deploys.len(), 1);
    assert_eq!(g.state.deploys[0].deploy.sig, vec![0x50]);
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
    // Check the stored genesis, not a separate synthetic replay input. Its
    // sender/sequence, deploy list, RNG and roots must agree with execution.
    let stored_g = store
        .get(&[g.block_hash])
        .await
        .unwrap()
        .pop()
        .flatten()
        .expect("genesis body");
    assert_eq!(stored_g.state.deploys, g.state.deploys);
    assert_eq!(stored_g.sender, g.sender);
    assert_eq!(stored_g.pre_state_hash, g.pre_state_hash);
    assert_eq!(stored_g.post_state_hash, g.post_state_hash);
    assert_eq!(
        rm.load_mergeable_channels(
            stored_g.post_state_hash.as_bytes(),
            stored_g.sender.as_bytes(),
            i64::from(stored_g.seq_num)
        )
        .await
        .unwrap()
        .len(),
        1
    );
    let (genesis_replay, _) = rm
        .replay_compute_state(
            &Blake2b256Hash::from_byte_array(stored_g.pre_state_hash.as_bytes()),
            &stored_g.state.deploys,
            &stored_g.state.system_deploys,
            &BlockRandomSeed::random_generator_from_block(&stored_g).unwrap(),
            BlockData::from_block(&stored_g),
            &genesis_pre,
            &BTreeMap::new(),
            false,
            rm.genesis_pos(),
            rm.genesis_vaults(),
        )
        .await
        .expect("stored genesis replay");
    assert_eq!(genesis_replay, genesis_post);
    println!(
        "ERTP_GENESIS_759 reverse={reverse} root={} replay={} deploys={}",
        genesis_post.to_hex(),
        genesis_replay.to_hex(),
        stored_g.state.deploys.len()
    );

    // Deliberately remove the played sidecars for both siblings. The first
    // lookup of each must use the production DAG-dependent replay fallback.
    let mut original_sidecars = BTreeMap::new();
    for b in [&y, &z] {
        let root = Blake2b256Hash::from_byte_array(b.post_state_hash.as_bytes());
        let channels = rm
            .load_mergeable_channels(root.as_bytes(), b.sender.as_bytes(), i64::from(b.seq_num))
            .await
            .expect("played mergeable sidecar");
        let native = rm
            .load_native_changes(root.as_bytes(), b.sender.as_bytes(), i64::from(b.seq_num))
            .await
            .expect("played native sidecar")
            .expect("native record exists");
        original_sidecars.insert(b.block_hash, (channels, native));
        let key = encode_mergeable_key(&root, b.sender.as_bytes(), i64::from(b.seq_num));
        assert_eq!(
            rm.get_mergeable_store()
                .delete(&[key.clone()])
                .await
                .unwrap(),
            1
        );
        assert_eq!(
            rm.get_native_changes_store().delete(&[key]).await.unwrap(),
            1
        );
        assert!(rm
            .load_mergeable_channels(root.as_bytes(), b.sender.as_bytes(), i64::from(b.seq_num))
            .await
            .is_err());
        assert!(rm
            .load_native_changes(root.as_bytes(), b.sender.as_bytes(), i64::from(b.seq_num))
            .await
            .unwrap()
            .is_none());
    }
    BlockIndex::prune_cache(&[y.block_hash, z.block_hash]);
    let order = if reverse { [&z, &y] } else { [&y, &z] };
    let empty_store: BlockStore = Arc::new(KeyValueTypedStoreCodec::new(
        in_memory(),
        Arc::new(BlockHashCodec),
        Arc::new(BlockMessageCodec),
    ));
    let mut arrived = BTreeSet::new();
    let mut final_outcome = None;
    for b in order {
        insert(&dag, meta_state(b, &fringe, &base), b.clone()).await;
        store.put(&[(b.block_hash, b.clone())]).await.unwrap();
        arrived.insert(b.block_hash);
        let repr = dag.get_representation().await;
        // The actual stored DAG determines which siblings are available to
        // merge. A prefix observation makes arrival-order effects falsifiable.
        let tips: BTreeSet<_> = repr
            .child_map
            .get(&x.block_hash)
            .expect("setup children")
            .iter()
            .copied()
            .collect();
        assert_eq!(tips, arrived);
        let (scope, genesis_base) = MergeScope::from_dag(
            &tips,
            &fringe,
            &repr.child_map,
            &repr.dag_message_state.msg_map,
        )
        .expect("scope from local DAG");
        assert_eq!(scope.conflict_scope, arrived);
        assert!(
            scope.final_scope.is_empty() && scope.fork_blocks.is_empty() && genesis_base.is_none()
        );
        assert!(scope.ancestry.values().all(BTreeSet::is_empty));
        let count = IndexStats::read().replay_fallbacks;
        let lookup = |h: BlockHash| BlockIndex::get_block_index(&rm, &*dag, &store, h, base);
        let outcome = MergeScope::merge(
            &scope,
            base,
            &BTreeMap::new(),
            rm.get_history_repo(),
            &lookup,
            |_| 0,
        )
        .await
        .expect("DAG-derived merge");
        assert_eq!(
            IndexStats::read().replay_fallbacks,
            count + 1,
            "new sibling must regenerate missing sidecars"
        );
        let root = Blake2b256Hash::from_byte_array(b.post_state_hash.as_bytes());
        let (channels, native) = original_sidecars
            .get(&b.block_hash)
            .expect("played sidecars");
        assert_eq!(
            &rm.load_mergeable_channels(root.as_bytes(), b.sender.as_bytes(), i64::from(b.seq_num))
                .await
                .expect("regenerated mergeable sidecar"),
            channels
        );
        assert_eq!(
            &rm.load_native_changes(root.as_bytes(), b.sender.as_bytes(), i64::from(b.seq_num))
                .await
                .expect("regenerated native sidecar")
                .expect("regenerated native record"),
            native
        );
        println!("ERTP_SIDECAR_759 reverse={reverse} block={} replay_fallback=1 played_equals_replayed=true",b.block_hash.to_hex());
        if arrived.len() == 1 {
            assert!(!outcome
                .rejected_deploys
                .contains(&b.state.deploys[0].deploy.sig));
            let expected = if b.block_hash == y.block_hash {
                (7, 0, false)
            } else {
                (0, 7, false)
            };
            assert_eq!(observations(&rm, &outcome.state).await, expected);
            println!(
                "ERTP_MERGE_PREFIX_759 reverse={reverse} first={} root={} left={} right={}",
                b.block_hash.to_hex(),
                outcome.state.to_hex(),
                expected.0,
                expected.1
            );
        }
        // Keep an Arc alive across prune. An empty store proves the warm hit
        // and then proves actual eviction (no-op prune would still return it).
        let warm = lookup(b.block_hash).await.unwrap();
        let cached = BlockIndex::get_block_index(&rm, &*dag, &empty_store, b.block_hash, base)
            .await
            .expect("warm cache hit");
        assert!(Arc::ptr_eq(&warm, &cached));
        let pruned = IndexStats::read().cache_pruned;
        BlockIndex::prune_cache(&[b.block_hash]);
        assert_eq!(IndexStats::read().cache_pruned, pruned + 1);
        let miss = BlockIndex::get_block_index(&rm, &*dag, &empty_store, b.block_hash, base)
            .await
            .expect_err("prune must evict");
        assert!(miss.contains("missing block"), "{miss}");
        let rebuilt = lookup(b.block_hash).await.unwrap();
        assert!(!Arc::ptr_eq(&warm, &rebuilt));
        assert_eq!(*warm, *rebuilt);
        let again = MergeScope::merge(
            &scope,
            base,
            &BTreeMap::new(),
            rm.get_history_repo(),
            &lookup,
            |_| 0,
        )
        .await
        .expect("merge after prune");
        assert_eq!(outcome.state, again.state);
        assert_eq!(outcome.rejected_deploys, again.rejected_deploys);
        println!(
            "ERTP_PRUNE_759 reverse={reverse} block={} evicted=1 rebuilt=true root={}",
            b.block_hash.to_hex(),
            again.state.to_hex()
        );
        final_outcome = Some(outcome);
    }
    assert_eq!(
        *dag.get_representation().await.dag_set,
        BTreeSet::from([g.block_hash, x.block_hash, y.block_hash, z.block_hash])
    );
    let outcome = final_outcome.expect("two arrivals");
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
                    independent_conflict_case(0, "linear_reads", &old_linear_reads(), false, 1)
                        .await;
                    independent_conflict_case(1, "peek_reads", &fixture(), false, 0).await;
                    independent_conflict_case(2, "independent_writes", &fixture(), true, 1).await;
                });
        })
        .unwrap()
        .join()
        .unwrap();
}

// Review finding 9: distinguish read/read conflicts from independent writes.
// Kept in this binary and invoked serially: BlockIndex has a process-wide cache.
const INDEPENDENT_SETUP: &str = r#"
for (@factory <- @"merge-ertp-factory") {
 new k in {
  @factory!("makeIssuerKit", *k) |
  for (@(brand,mint,issuer) <- k) {
   new a,b,c,d in {
    @issuer!("makeEmptyPurse",*a) | @issuer!("makeEmptyPurse",*b) |
    @mint!("mintPayment",(brand,7),*c) | @mint!("mintPayment",(brand,11),*d) |
    for (@(true,left) <- a & @(true,right) <- b & @(true,p) <- c & @(true,q) <- d) {
     @"independent-kit"!((left,right,p,q,issuer))
    }
   }
  }
 }
}
"#;
const READ_LEFT: &str = r#"
for (@(left,_,_,_,_) <<- @"independent-kit") {
 new r in { @left!("getCurrentAmount",*r) | for (@x <- r) { @"independent-left"!(x) } }
}
"#;
const READ_RIGHT: &str = r#"
for (@(_,_,p,_,issuer) <<- @"independent-kit") {
 new r in { @issuer!("isLive",p,*r) | for (@x <- r) { @"independent-right"!(x) } }
}
"#;
const WRITE_LEFT: &str = r#"
for (@(left,_,p,_,_) <<- @"independent-kit") {
 new r in { @left!("deposit",p,*r) | for (@x <- r) { @"independent-left"!(x) } }
}
"#;
const WRITE_RIGHT: &str = r#"
for (@(_,right,_,q,_) <<- @"independent-kit") {
 new r in { @right!("deposit",q,*r) | for (@x <- r) { @"independent-right"!(x) } }
}
"#;
const INDEPENDENT_OBSERVE: &str = r#"
for (@(left,right,p,q,issuer) <<- @"independent-kit") {
 new a,b,c,d in {
  @left!("getCurrentAmount",*a) | @right!("getCurrentAmount",*b) |
  @issuer!("isLive",p,*c) | @issuer!("isLive",q,*d) |
  for (@x <- a) { @"independent-a"!(x) } |
  for (@x <- b) { @"independent-b"!(x) } |
  for (@x <- c) { @"independent-p"!(x) } |
  for (@x <- d) { @"independent-q"!(x) }
 }
}
"#;

// Recreate just the old read implementations, not a second untracked copy
// of the entire fixture. This is a negative control for the read-only patch.
fn old_linear_reads() -> String {
    let s = fixture();
    let balance = "for (@(s, ps) <<- state & @(qs, spent) <<- @(*buckets, idx)) {";
    let live = "for (@(qs, spent) <<- @(*buckets, idx)) {";
    assert_eq!(s.matches(balance).count(), 1);
    assert_eq!(s.matches(live).count(), 1);
    let linear = "for (@(s, ps) <- state & @(qs, spent) <- @(*buckets, idx)) {\n                state!((s, ps)) | @(*buckets, idx)!((qs, spent)) |";
    s.replace(balance, linear).replace(live, linear)
}

async fn independent_conflict_case(
    case: u8,
    label: &str,
    source: &str,
    writes: bool,
    want_rejections: usize,
) {
    let rm = common::build_runtime_manager()
        .await
        .with_genesis_vaults(vec![seeded_vault()]);
    let id = 0x80 + case * 4;
    let mut g = shell(id, 1, 0, 0, &[]);
    let rand = BlockRandomSeed::random_generator_from_block(&g).unwrap();
    let (pre, root, results) = rm
        .compute_genesis(
            &[deploy_with(source, id)],
            &rand,
            BlockData::from_block(&g),
            rm.genesis_pos(),
            rm.genesis_vaults(),
        )
        .await
        .expect("conflict experiment genesis");
    assert_eq!(results.len(), 1);
    assert!(
        results[0].eval_result.succeeded(),
        "{:?}",
        results[0].eval_result.errors
    );
    g.pre_state_hash = StateHash::new(*pre.as_bytes());
    g.post_state_hash = StateHash::new(*root.as_bytes());
    g.state.deploys = results.into_iter().map(|r| r.deploy).collect();
    let (x, base) = checked_block(
        &rm,
        &root,
        shell(id + 1, 1, 1, 1, &[g.block_hash]),
        INDEPENDENT_SETUP,
        id + 1,
    )
    .await;
    let (left, right) = if writes {
        (WRITE_LEFT, WRITE_RIGHT)
    } else {
        (READ_LEFT, READ_RIGHT)
    };
    let (y, yp) = checked_block(
        &rm,
        &base,
        shell(id + 2, 2, 0, 2, &[x.block_hash]),
        left,
        id + 2,
    )
    .await;
    let (z, zp) = checked_block(
        &rm,
        &base,
        shell(id + 3, 3, 0, 2, &[x.block_hash]),
        right,
        id + 3,
    )
    .await;
    // Verify each isolated branch really executed its requested operation.
    rm.runtime().reset(yp).await.unwrap();
    assert_eq!(
        RhoNumber::unapply(&answer(&rm, "independent-left").await),
        Some(if writes { 7 } else { 0 })
    );
    rm.runtime().reset(zp).await.unwrap();
    if writes {
        assert_eq!(
            RhoNumber::unapply(&answer(&rm, "independent-right").await),
            Some(11)
        );
    } else {
        assert_eq!(
            RhoBoolean::unapply(&answer(&rm, "independent-right").await),
            Some(true)
        );
    }
    let dag = build_storage().await;
    let store: BlockStore = Arc::new(KeyValueTypedStoreCodec::new(
        in_memory(),
        Arc::new(BlockHashCodec),
        Arc::new(BlockMessageCodec),
    ));
    let fringe = BTreeSet::from([x.block_hash]);
    for (b, f, r) in [
        (&g, BTreeSet::new(), &root),
        (&x, BTreeSet::from([g.block_hash]), &root),
        (&y, fringe.clone(), &base),
        (&z, fringe.clone(), &base),
    ] {
        insert(&dag, meta_state(b, &f, r), b.clone()).await;
        store.put(&[(b.block_hash, b.clone())]).await.unwrap();
    }
    let repr = dag.get_representation().await;
    let tips: BTreeSet<_> = repr
        .child_map
        .get(&x.block_hash)
        .unwrap()
        .iter()
        .copied()
        .collect();
    assert_eq!(tips, BTreeSet::from([y.block_hash, z.block_hash]));
    let (scope, genesis_base) = MergeScope::from_dag(
        &tips,
        &fringe,
        &repr.child_map,
        &repr.dag_message_state.msg_map,
    )
    .unwrap();
    assert_eq!(scope.conflict_scope, tips);
    assert!(scope.final_scope.is_empty() && scope.fork_blocks.is_empty() && genesis_base.is_none());
    BlockIndex::prune_cache(&[y.block_hash, z.block_hash]);
    let lookup = |h: BlockHash| BlockIndex::get_block_index(&rm, &*dag, &store, h, base);
    let outcome = MergeScope::merge(
        &scope,
        base,
        &BTreeMap::new(),
        rm.get_history_repo(),
        &lookup,
        |_| 0,
    )
    .await
    .expect("independent DAG merge");
    let yr = outcome.rejected_deploys.contains(&vec![id + 2]);
    let zr = outcome.rejected_deploys.contains(&vec![id + 3]);
    assert_eq!(
        usize::from(yr) + usize::from(zr),
        want_rejections,
        "{label}: {:?}",
        outcome.rejected_deploys
    );
    rm.runtime().reset(outcome.state).await.unwrap();
    assert_eq!(tags(&rm, "independent-left").await.len(), usize::from(!yr));
    assert_eq!(tags(&rm, "independent-right").await.len(), usize::from(!zr));
    if !yr {
        assert_eq!(
            RhoNumber::unapply(&answer(&rm, "independent-left").await),
            Some(if writes { 7 } else { 0 })
        );
    }
    if !zr {
        if writes {
            assert_eq!(
                RhoNumber::unapply(&answer(&rm, "independent-right").await),
                Some(11)
            );
        } else {
            assert_eq!(
                RhoBoolean::unapply(&answer(&rm, "independent-right").await),
                Some(true)
            );
        }
    }
    // Verify actual assets, not just rejection count or response channels.
    let eval = rm
        .runtime()
        .evaluate(
            INDEPENDENT_OBSERVE,
            &Blake2b512Random::from_init(&[100; 32]),
        )
        .await
        .unwrap();
    assert!(eval.succeeded(), "{:?}", eval.errors);
    let a = RhoNumber::unapply(&answer(&rm, "independent-a").await).unwrap();
    let b = RhoNumber::unapply(&answer(&rm, "independent-b").await).unwrap();
    let p = RhoBoolean::unapply(&answer(&rm, "independent-p").await).unwrap();
    let q = RhoBoolean::unapply(&answer(&rm, "independent-q").await).unwrap();
    assert_eq!(
        (a, b, p, q),
        (
            if writes && !yr { 7 } else { 0 },
            if writes && !zr { 11 } else { 0 },
            !writes || yr,
            !writes || zr
        )
    );
    assert_eq!(a + b + if p { 7 } else { 0 } + if q { 11 } else { 0 }, 18);
    println!("ERTP_CONFLICT_759 case={label} rejected={} left={a} right={b} first_live={p} second_live={q} root={}",usize::from(yr)+usize::from(zr),outcome.state.to_hex());
    BlockIndex::prune_cache(&[y.block_hash, z.block_hash]);
}
