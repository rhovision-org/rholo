//! **A deploy that writes its own payer's vault must still be refunded after a merge** (issue #825).
//!
//! Every case plays one block through `RuntimeManager::compute_state` and then merges that block,
//! alone, over the genesis it was played on. Nothing competes with it, so the merge has one right
//! answer: the block's own post-state. Each case compares the vaults and the total supply first, so
//! a failure names who lost or gained what, and the state hash last.
//!
//! `merged - played` is what the merge got wrong; `played` is what the block itself computed.

mod common;
use common::fringe_state;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use rchain_casper::block_random_seed::BlockRandomSeed;
use rchain_casper::genesis::contracts::Vault;
use rchain_casper::merging::{BlockIndex, MergeScope, RejectionsMap};
use rchain_casper::runtime_manager::RuntimeManager;
use rchain_crypto::hash::blake2b256_hash::Blake2b256Hash;
use rchain_crypto::hash::blake2b512_random::Blake2b512Random;
use rchain_crypto::public_key::PublicKey;
use rchain_models::block::state_hash::StateHash;
use rchain_models::block_hash::BlockHash;
use rchain_models::casper::protocol::casper_message::{
    BlockMessage, DeployData, RholangState, SignedDeployData,
};
use rchain_models::validator::Validator;
use rchain_rholang::merging::SidecarRecord;
use rchain_rholang::native_state::{NativeSystemState, PosGenesis};
use rchain_rholang::system_processes::BlockData;
use rchain_rholang::util::rev_address::RevAddress;
use rchain_rspace::native_store::InMemNativeStore;
use rchain_shared::refined::NonNegI64;

const A: [u8; 65] = [0u8; 65];
const B: [u8; 65] = [1u8; 65];
/// The block's producer, kept apart from both deployers: it is paid a share of every burn.
const PRODUCER: [u8; 65] = [3u8; 65];
const FUNDS: i64 = 1_000_000_000;
const LIMIT: i64 = 500_000;
const AMOUNT: i64 = 7;

fn nn(n: i64) -> NonNegI64 {
    NonNegI64::try_from(n).expect("a test amount")
}

fn address(key: &[u8; 65]) -> RevAddress {
    RevAddress::from_public_key(&PublicKey::new(key.to_vec())).expect("a valid address")
}

/// `n` is the deploy's id, which the block index keys deploys by.
fn deploy(n: u8, by: &[u8; 65], term: &str, limit: i64) -> SignedDeployData {
    SignedDeployData {
        data: DeployData {
            attachments: Vec::new(),
            term: term.to_string(),
            timestamp: 0,
            phlo_price: 1,
            phlo_limit: limit,
            valid_after_block_number: 0,
            shard_id: "root".to_string(),
        },
        deployer: by.to_vec(),
        sig: vec![n; 32],
        sig_algorithm: "secp256k1".to_string(),
    }
}

/// A deploy that touches no vault of its own. The channel is the deploy's, so two of them in one
/// block are two chains.
fn plain(n: u8, by: &[u8; 65]) -> SignedDeployData {
    deploy(n, by, &format!(r#"@"plain-{n}"!(1)"#), LIMIT)
}

fn transfer(n: u8, from: &[u8; 65], to: &[u8; 65]) -> SignedDeployData {
    let term = format!(
        r#"new v(`rho:rchain:revVault`), d(`rho:rchain:deployerId`), o in {{
             v!("transfer", *d, "{}", {AMOUNT}, *o)
           }}"#,
        address(to).to_base58()
    );
    deploy(n, from, &term, LIMIT)
}

/// The four balances every case moves, and their sum.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
struct Books {
    a: i64,
    b: i64,
    producer: i64,
    staking: i64,
}

impl Books {
    fn supply(&self) -> i64 {
        self.a + self.b + self.producer + self.staking
    }

    async fn read(rm: &RuntimeManager, state: Blake2b256Hash) -> Books {
        let native = NativeSystemState::new(Arc::new(InMemNativeStore::new(
            rm.get_history_repo().get_native_reader(state).await,
        )));
        let mut vaults = Vec::new();
        for key in [&A, &B, &PRODUCER] {
            vaults.push(
                native
                    .vault_balance(&address(key).to_base58())
                    .await
                    .expect("a readable vault")
                    .map_or(0, i64::from),
            );
        }
        Books {
            a: vaults[0],
            b: vaults[1],
            producer: vaults[2],
            staking: i64::from(native.pos_vault_balance().await.expect("the staking vault")),
        }
    }
}

/// Play `deploys` as one block over a fresh genesis, merge that block alone, and require the merge
/// to agree with the block. `hash` is the block's id. Answers what the block left.
async fn the_merge_agrees_with_the_block(
    case: &str,
    hash: u8,
    deploys: Vec<SignedDeployData>,
) -> Books {
    let rm = common::build_runtime_manager().await;
    let mut pos = PosGenesis::default();
    pos.params.executor_share = nn(2_500);
    let vaults: Vec<Vault> = [&A, &B]
        .into_iter()
        .map(|key| Vault {
            rev_address: address(key),
            initial_balance: nn(FUNDS),
        })
        .collect();
    let (_, genesis, _) = rm
        .compute_genesis(
            &[],
            &Blake2b512Random::from_init(&[0u8; 32]),
            BlockData::empty(),
            &pos,
            &vaults,
        )
        .await
        .expect("compute_genesis");
    let genesis = Blake2b256Hash::from_byte_array(genesis.as_bytes());

    let block = BlockMessage {
        version: 1,
        shard_id: "root".to_string(),
        block_hash: BlockHash::new([hash; 32]),
        block_number: 1.try_into().expect("height 1"),
        sender: Validator::new(PRODUCER),
        seq_num: 1.try_into().expect("seq 1"),
        pre_state_hash: StateHash::new(*genesis.as_bytes()),
        post_state_hash: StateHash::new([0u8; 32]),
        justifications: vec![BlockHash::new([0x22; 32])],
        bonds: BTreeMap::new(),
        rejected_deploys: BTreeSet::new(),
        rejected_blocks: BTreeSet::new(),
        rejected_senders: BTreeSet::new(),
        state: RholangState::default(),
        sig_algorithm: "secp256k1".to_string(),
        sig: Vec::new(),
        timestamp: 0,
    };
    let rand = BlockRandomSeed::random_generator_from_block(&block).expect("a block seed");
    let (post_state, user, _) = rm
        .compute_state(
            &genesis,
            &deploys,
            &[],
            &rand,
            BlockData::from_block(&block),
            &fringe_state(1),
        )
        .await
        .expect("compute_state");
    let user: Vec<_> = user.into_iter().map(|r| r.deploy).collect();

    let channels = rm
        .load_mergeable_channels(post_state.as_bytes(), block.sender.as_bytes(), 1)
        .await
        .expect("the mergeable sidecar");
    let effects = match rm
        .load_native_changes(post_state.as_bytes(), block.sender.as_bytes(), 1)
        .await
        .expect("a readable sidecar")
        .expect("a played block records a sidecar")
    {
        SidecarRecord::Attributed(effects) => effects,
        other => panic!("a played block's sidecar is attributed: {other:?}"),
    };
    let index = Arc::new(
        BlockIndex::apply(
            block.block_hash,
            &user,
            &[],
            genesis,
            post_state,
            rm.get_history_repo(),
            &channels,
            effects,
            address(&PRODUCER).to_base58(),
        )
        .await
        .expect("the block index"),
    );
    let outcome = MergeScope::merge(
        &MergeScope {
            fork_blocks: BTreeSet::new(),
            final_scope: BTreeSet::new(),
            conflict_scope: BTreeSet::from([block.block_hash]),
            ancestry: BTreeMap::new(),
        },
        genesis,
        &RejectionsMap::new(),
        rm.get_history_repo(),
        &move |_| {
            let index = Arc::clone(&index);
            async move { Ok(index) }
        },
        |_| 0,
    )
    .await
    .expect("the merge");

    let before = Books::read(&rm, genesis).await;
    let played = Books::read(&rm, post_state).await;
    let merged = Books::read(&rm, outcome.state).await;
    assert_eq!(
        played.supply(),
        before.supply(),
        "{case}: the block conserves"
    );
    assert_eq!(
        merged, played,
        "{case}: the merge must leave every vault where the block left it"
    );
    assert_eq!(
        merged.supply(),
        before.supply(),
        "{case}: the merge conserves the total supply"
    );
    assert_eq!(outcome.state, post_state, "{case}: and the whole state");
    played
}

/// The control: no deploy writes a vault itself, so there is nothing to get wrong.
#[tokio::test]
async fn plain_deploys_are_charged_their_cost() {
    the_merge_agrees_with_the_block("plain", 0x31, vec![plain(1, &A), plain(2, &A)]).await;
}

/// Issue #825 as filed.
#[tokio::test]
async fn a_transfer_from_the_deployers_own_vault_is_refunded() {
    the_merge_agrees_with_the_block("transfer", 0x32, vec![transfer(1, &A, &B)]).await;
}

/// The writer's value is from before the *second* deploy was charged at all.
#[tokio::test]
async fn a_later_deploy_by_the_same_payer_is_charged() {
    the_merge_agrees_with_the_block(
        "transfer then plain, same payer",
        0x33,
        vec![transfer(1, &A, &B), plain(2, &A)],
    )
    .await;
}

/// The writer's value already holds everything the *first* deploy did.
#[tokio::test]
async fn an_earlier_deploy_by_the_same_payer_is_charged_once() {
    the_merge_agrees_with_the_block(
        "plain then transfer, same payer",
        0x34,
        vec![plain(1, &A), transfer(2, &A, &B)],
    )
    .await;
}

/// The payee deploys after being paid: the transfer wrote the payee's vault too.
#[tokio::test]
async fn a_payee_that_deploys_later_in_the_block_is_charged() {
    the_merge_agrees_with_the_block(
        "transfer then plain by the payee",
        0x35,
        vec![transfer(1, &A, &B), plain(2, &B)],
    )
    .await;
}

/// A transfer to the block's producer, which is then paid its share of the burn.
#[tokio::test]
async fn a_producer_that_is_paid_by_a_transfer_keeps_its_fee() {
    the_merge_agrees_with_the_block(
        "transfer to the producer",
        0x36,
        vec![transfer(1, &A, &PRODUCER)],
    )
    .await;
}

/// A transfer that also touches `@"shared"`, so two of them in one block are **one** chain.
fn chained_transfer(n: u8, from: &[u8; 65], to: &[u8; 65], tail: &str) -> SignedDeployData {
    let mut d = transfer(n, from, to);
    d.data.term = format!("{} | {tail}", d.data.term);
    d
}

/// Two writers of one slot in one chain, and the later one has the *smaller* deploy id.
#[tokio::test]
async fn the_last_writer_of_a_chain_is_the_last_deploy_and_not_the_largest_id() {
    the_merge_agrees_with_the_block(
        "two chained transfers, ids descending",
        0x38,
        vec![
            chained_transfer(9, &A, &B, r#"@"shared"!(1)"#),
            chained_transfer(1, &A, &B, r#"for (_ <- @"shared") { Nil }"#),
        ],
    )
    .await;
}

/// The last writer belongs to the chain that *starts* first.
#[tokio::test]
async fn interleaved_chains_keep_the_last_write() {
    the_merge_agrees_with_the_block(
        "interleaved chains",
        0x39,
        vec![
            chained_transfer(1, &A, &B, r#"@"shared"!(1)"#),
            transfer(2, &A, &B),
            chained_transfer(3, &A, &B, r#"for (_ <- @"shared") { Nil }"#),
        ],
    )
    .await;
}

/// The payment brings the payee back to exactly its pre-state balance, and is still a payment.
#[tokio::test]
async fn a_payment_equal_to_an_earlier_charge_is_not_dropped() {
    const PLAIN_COST: i64 = 119;
    let mut back = transfer(2, &B, &A);
    back.data.term = back
        .data
        .term
        .replace(&format!(", {AMOUNT},"), &format!(", {PLAIN_COST},"));
    let played = the_merge_agrees_with_the_block(
        "payment equal to the charge",
        0x3a,
        vec![plain(1, &A), back],
    )
    .await;
    assert_eq!(
        played.a, FUNDS,
        "the case needs the payment to equal the plain deploy's cost"
    );
}
