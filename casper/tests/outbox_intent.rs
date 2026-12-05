//! **The native outbox commits its intent with the block's native effect** (#688 A6/D6).
//!
//! One deploy records a foreign-call intent through `rho:rchain:outbox` *and* writes a native
//! `rho:io:http` record. Both must be present in the same block's post-state: that is what "native
//! commit" means for this slice, and it is why the worker can treat a finalized index leaf as a
//! durable commitment rather than a hint.
//!
//! The test also pins the **key agreement** between the system process and the worker: the index
//! leaf the worker enumerates is keyed by `(block_number, sender, seq_num)` and lists the operation
//! key the entry leaf is keyed by. Both are computed here with the same public functions the worker
//! uses, so a drift in either derivation fails this test rather than a live delivery.

mod common;

use std::collections::BTreeMap;

use rchain_crypto::hash::blake2b256;
use rchain_crypto::hash::blake2b512_random::Blake2b512Random;
use rchain_crypto::private_key::PrivateKey;
use rchain_crypto::public_key::PublicKey;
use rchain_crypto::signatures::secp256k1::Secp256k1;
use rchain_crypto::signatures::signatures_alg::SignaturesAlg;
use rchain_models::casper::protocol::casper_message::{DeployData, SignedDeployData};
use rchain_rholang::native_state::{NativeSystemState, PosGenesis, PosParams};
use rchain_rholang::outbox::op_key;
use rchain_rholang::system_processes::BlockData;

const OUTBOX_SEED: u8 = 31;
const LOCATOR: &str = "ocapn://peer.tcp-testing-only?host=127.0.0.1&port=22046/s/AAAA";
const HTTP_URL: &str = "https://outbox.test/effect";
const NONCE_TEXT: &[u8] = b"outbox-nonce-1";
/// `NONCE_TEXT` in hex, the spelling Rholang's `hexToBytes` takes.
const NONCE_HEX: &str = "6f7574626f782d6e6f6e63652d31";

fn fixed_rand() -> Blake2b512Random {
    Blake2b512Random::from_init(&[13u8; 32])
}

fn deployer_key() -> PublicKey {
    let sk = PrivateKey::new(vec![OUTBOX_SEED; 32]);
    Secp256k1
        .to_public(&sk)
        .expect("a fixed 32-byte scalar is a valid secp256k1 key")
}

fn deploy(term: &str) -> SignedDeployData {
    SignedDeployData {
        data: DeployData {
            attachments: Vec::new(),
            term: term.to_string(),
            timestamp: 0,
            // Free: this fixture measures native state, not the fee path.
            phlo_price: 0,
            phlo_limit: 5_000_000,
            valid_after_block_number: 0,
            shard_id: "root".to_string(),
        },
        deployer: deployer_key().bytes().to_vec(),
        sig: Vec::new(),
        sig_algorithm: "secp256k1".to_string(),
    }
}

/// Record the intent and a native effect in one deploy.
fn term() -> String {
    format!(
        r#"new outbox(`rho:rchain:outbox`),
               http(`rho:io:http`),
               deployerId(`rho:rchain:deployerId`),
               hash(`rho:crypto:blake2b256Hash`),
               nonceCh, ret, httpRet, ack in {{
             hash!("{nonce}".hexToBytes(), *nonceCh) |
             http!("record", "{url}", "committed", *httpRet) |
             for (@nonce <- nonceCh) {{
               outbox!("enqueue",
                 nonce, *deployerId, "{locator}", "apply", "payload", *ret) |
               for (@result <- ret) {{ ack!(result) }}
             }} |
             for (_ <- httpRet) {{ Nil }}
           }}"#,
        nonce = NONCE_HEX,
        url = HTTP_URL,
        locator = LOCATOR,
    )
}

#[tokio::test]
async fn the_outbox_intent_and_its_native_effect_land_in_the_same_post_state() {
    let rm = common::build_runtime_manager().await;
    let rand = fixed_rand();
    let genesis = PosGenesis {
        bonds: BTreeMap::new(),
        trusted: Default::default(),
        params: PosParams::default(),
        dev_vesting: None,
        developer_share: None,
    };
    let (_, genesis_post, _) = rm
        .compute_genesis(&[], &rand, BlockData::empty(), &genesis, &[])
        .await
        .expect("compute_genesis");

    let signed = deploy(&term());
    let (post, results, _) = rm
        .compute_state(
            &genesis_post,
            &[signed],
            &[],
            &rand,
            BlockData::empty(),
            &common::fringe_state(1),
        )
        .await
        .expect("compute_state");
    assert!(
        results[0].eval_result.succeeded(),
        "the enqueue deploy must succeed: {:?}",
        results[0].eval_result.errors
    );

    rm.runtime().reset(post).await.expect("read the post-state");
    let native = NativeSystemState::new(rm.runtime().native_store());

    // The key the worker derives, from the same deployer binding and nonce the term used.
    let nonce: [u8; 32] = blake2b256::hash(NONCE_TEXT)
        .try_into()
        .expect("blake2b256 is 32 bytes");
    let key = op_key(deployer_key().bytes(), &nonce);

    let entry = native
        .outbox_entry(&key)
        .await
        .expect("the entry leaf is readable")
        .expect("the intent is committed in the post-state");
    assert_eq!(entry.method, "apply");
    assert_eq!(entry.locator, LOCATOR);
    assert_eq!(entry.enqueued_height, 0);

    // The per-block index the worker enumerates uses `BlockData::empty()`'s own sender/seq.
    let index = native
        .outbox_index(0, &[0u8], 0)
        .await
        .expect("the index leaf is readable")
        .expect("the block index is committed in the post-state");
    assert!(index.ops.contains(&key));

    // The native effect in the same deploy is committed too.
    assert_eq!(
        native
            .http_record(HTTP_URL)
            .await
            .expect("the HTTP record is readable")
            .map(|(value, _)| value),
        Some("committed".to_string())
    );

    // The same execution over the same pre-state is deterministic. The second run sees the entry
    // already committed, records a duplicate, and writes nothing new: the post-state is unchanged.
    rm.runtime().reset(genesis_post).await.expect("rewind");
    let (again, results, _) = rm
        .compute_state(
            &genesis_post,
            &[deploy(&term())],
            &[],
            &rand,
            BlockData::empty(),
            &common::fringe_state(1),
        )
        .await
        .expect("second compute_state");
    assert!(
        results[0].eval_result.succeeded(),
        "the second run must also succeed: {:?}",
        results[0].eval_result.errors
    );
    assert_eq!(
        post, again,
        "the same deploy over the same state is deterministic"
    );
}
