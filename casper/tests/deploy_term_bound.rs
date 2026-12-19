//! **The deploy term bound is an ingress bound, not a block-path rule.**
//!
//! `MAX_DEPLOY_TERM_BYTES` is checked only in `multi_parent_casper::deploy` before a deploy enters
//! the pool. Block construction and validation execute whatever a block carries, so a term above the
//! old 64 KiB ingress limit is still parsed, normalized and evaluated here. That is what makes the
//! bound node-local and fork-free: old and new nodes disagree only about what they accept at their
//! own ingress, never about a block another node produced.

mod common;

use std::collections::BTreeSet;

use rchain_casper::runtime_manager::RuntimeManager;
use rchain_crypto::hash::blake2b256_hash::Blake2b256Hash;
use rchain_crypto::hash::blake2b512_random::Blake2b512Random;
use rchain_crypto::public_key::PublicKey;
use rchain_models::casper::protocol::casper_message::{DeployData, SignedDeployData};
use rchain_models::validator::Validator;
use rchain_rholang::native_state::NativeSystemState;
use rchain_rholang::scheduler::EffectMode;
use rchain_rholang::system_processes::BlockData;
use rchain_rholang::util::rev_address::RevAddress;
use rchain_shared::refined::NonNegI64;

use common::{build_runtime_manager_with_mode, fringe_state};

const DEPLOYER: [u8; 65] = [1u8; 65];

fn fixed_rand() -> Blake2b512Random {
    Blake2b512Random::from_init(&[0u8; 32])
}

fn deploy(term: String) -> SignedDeployData {
    SignedDeployData {
        data: DeployData {
            attachments: Vec::new(),
            term,
            timestamp: 0,
            phlo_price: 1,
            // Enough for the parsing charge of a 100 KiB term plus the `Nil` evaluation.
            phlo_limit: 1_000_000,
            valid_after_block_number: 0,
            shard_id: "root".to_string(),
        },
        deployer: DEPLOYER.to_vec(),
        sig: Vec::new(),
        sig_algorithm: "secp256k1".to_string(),
    }
}

/// A funded deployer at a new checkpoint, so the block path's pre-charge succeeds.
async fn seed(rm: &RuntimeManager) -> Blake2b256Hash {
    let native = NativeSystemState::new(rm.runtime().native_store());
    let pk = PublicKey::new(DEPLOYER.to_vec());
    let addr = RevAddress::from_public_key(&pk)
        .expect("the test key is a valid address")
        .to_base58();
    native.set_vault_balance(
        &addr,
        NonNegI64::try_from(1_000_000_000).expect("a test balance"),
    );
    native.set_trusted(&BTreeSet::from([Validator::new(DEPLOYER)]));
    rm.runtime()
        .create_checkpoint()
        .await
        .expect("seeding checkpoint")
        .root
}

#[tokio::test]
async fn the_block_path_accepts_a_term_above_the_old_ingress_bound() {
    let rm = build_runtime_manager_with_mode(EffectMode::Sequential).await;
    let start = seed(&rm).await;

    let mut term = "Nil".to_string();
    term.push_str(&" ".repeat(100 * 1024 - term.len()));
    assert_eq!(term.len(), 100 * 1024);
    assert!(
        term.len() > 64 * 1024,
        "the term must be above the old ingress bound to exercise the block path"
    );

    let (_, user, _) = rm
        .compute_state(
            &start,
            &[deploy(term)],
            &[],
            &fixed_rand(),
            BlockData::empty(),
            &fringe_state(1),
        )
        .await
        .expect("the block path must not apply the ingress term bound");
    assert!(
        user[0].eval_result.succeeded(),
        "a 100 KiB term must parse and evaluate on the block path: {:?}",
        user[0].eval_result.errors
    );
}
