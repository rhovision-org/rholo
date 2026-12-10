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
use rchain_casper::merging::{BlockIndex, MergeScope};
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
