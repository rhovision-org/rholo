//! Bounded Nat addition against the ERTP alias installed by shipped blessed genesis.
//! Every Lean-emitted case must yield exactly one branded result or explicit overflow refusal.

mod common;

use common::build_runtime_manager;
use rchain_casper::genesis::contracts::{ProofOfStake, Registry, Vault};
use rchain_casper::genesis::default_blessed_terms;
use rchain_casper::runtime_manager::RuntimeManager;
use rchain_crypto::hash::blake2b512_random::Blake2b512Random;
use rchain_crypto::private_key::PrivateKey;
use rchain_crypto::signatures::secp256k1::Secp256k1;
use rchain_crypto::signatures::signatures_alg::SignaturesAlg;
use rchain_models::ast::{Expr, Par};
use rchain_models::casper::protocol::casper_message::{DeployData, SignedDeployData};
use rchain_models::par_ops::from_expr;
use rchain_models::rholang::RhoType::{RhoBoolean, RhoNumber, RhoString, RhoTupleN};
use rchain_models::sorted::SortedProc;
use rchain_rholang::native_state::PosGenesis;
use rchain_rholang::system_processes::BlockData;
use rchain_shared::refined::NonNegI64;

const ERTP_SEED: u8 = 21;

fn fixed_rand() -> Blake2b512Random {
    Blake2b512Random::from_init(&[11u8; 32])
}

fn deploy_signed_by(term: &str, seed: u8) -> SignedDeployData {
    deploy_signed_by_at(term, seed, 1)
}

fn deploy_signed_by_at(term: &str, seed: u8, phlo_price: i64) -> SignedDeployData {
    let sk = PrivateKey::new(vec![seed; 32]);
    let pk = Secp256k1
        .to_public(&sk)
        .expect("a fixed 32-byte scalar is a valid secp256k1 key");
    SignedDeployData {
        data: DeployData {
            attachments: Vec::new(),
            term: term.to_string(),
            timestamp: 0,
            phlo_price,
            phlo_limit: 5_000_000,
            valid_after_block_number: 0,
            shard_id: "root".to_string(),
        },
        deployer: pk.bytes().to_vec(),
        sig: Vec::new(),
        sig_algorithm: "secp256k1".to_string(),
    }
}

fn driver(target: &str, body: &str) -> SignedDeployData {
    driver_by(target, body, ERTP_SEED + 1)
}

fn driver_by(target: &str, body: &str, seed: u8) -> SignedDeployData {
    let term = format!(
        r#"new rl(`rho:registry:lookup`), ch in {{
             rl!(`{target}`, *ch) |
             for (@(_, ERTP) <- ch) {{
               {body}
             }}
           }}"#
    );
    deploy_signed_by(&term, seed)
}

async fn play_and_report(
    terms: &[SignedDeployData],
    vaults: &[Vault],
) -> (
    RuntimeManager,
    rchain_crypto::hash::blake2b256_hash::Blake2b256Hash,
    Vec<Option<String>>,
) {
    let rm = build_runtime_manager().await;
    let (_, post, results) = rm
        .compute_genesis(
            terms,
            &fixed_rand(),
            BlockData::empty(),
            &PosGenesis::default(),
            vaults,
        )
        .await
        .expect("compute_genesis");
    let verdicts = results
        .iter()
        .map(|r| {
            if r.eval_result.succeeded() {
                None
            } else {
                Some(format!("{:?}", r.eval_result.errors))
            }
        })
        .collect();
    (rm, post, verdicts)
}

async fn play_terms(terms: &[SignedDeployData]) -> RuntimeManager {
    let (rm, _, verdicts) = play_and_report(terms, &[]).await;
    for (i, verdict) in verdicts.iter().enumerate() {
        assert!(verdict.is_none(), "deploy #{i} failed: {verdict:?}");
    }
    rm
}

async fn play_blessed(bodies: &[&str]) -> RuntimeManager {
    let mut terms = default_blessed_terms(
        &proof_of_stake(),
        &Registry {
            system_contract_pub_key: String::new(),
        },
        &[],
        "root",
        &ceremony_identity(),
    )
    .expect("the blessed term list builds");
    terms.extend(bodies.iter().map(|b| driver("rho:rchain:ertp", b)));
    play_terms(&terms).await
}

fn proof_of_stake() -> ProofOfStake {
    ProofOfStake {
        minimum_bond: rchain_shared::refined::NonNegI64::try_from(1).unwrap(),
        maximum_bond: rchain_shared::refined::NonNegI64::try_from(100).unwrap(),
        validators: Vec::new(),
        epoch_length: 1,
        quarantine_length: 1,
        number_of_active_validators: 1,
        executor_share: rchain_shared::refined::NonNegI64::try_from(0).unwrap(),
        absence_slack: rchain_shared::refined::NonNegI64::try_from(0).unwrap(),
        participation_grace: rchain_shared::refined::NonNegI64::try_from(0).unwrap(),
        min_phlo_price: rchain_shared::refined::NonNegI64::zero(),
        max_number_of_parents: 0,
        pos_multi_sig_public_keys: Vec::new(),
        pos_multi_sig_quorum: 1,
        pos_vault_pub_key: String::new(),
        developer_share: NonNegI64::zero(),
        developer_reserve_public_keys: Vec::new(),
        developer_reserve_quorum: 0,
        dev_tax_vesting_blocks: NonNegI64::zero(),

        liveness_absence_threshold: 0,
        liveness_jail_after_boundaries: 0,
        liveness_jail_epochs: 0,
        liveness_vote_window: 0,
        liveness_slash_severity: 0,
    }
}

fn ceremony_identity() -> rchain_casper::validator_identity::ValidatorIdentity {
    let sk = PrivateKey::new(vec![7u8; 32]);
    let public_key = Secp256k1
        .to_public(&sk)
        .expect("a fixed 32-byte scalar is a valid key");
    rchain_casper::validator_identity::ValidatorIdentity {
        public_key,
        private_key: sk,
        sig_algorithm: "secp256k1".to_string(),
    }
}

async fn read(rm: &RuntimeManager, tag: &str) -> Vec<Par> {
    rm.runtime()
        .get_data_par(&SortedProc::new(from_expr(Expr::GString(tag.to_string()))))
        .await
        .expect("read the driver's output channel")
}

async fn one(rm: &RuntimeManager, tag: &str) -> Par {
    let v = read(rm, tag).await;
    assert_eq!(
        v.len(),
        1,
        "`{tag}` must have been sent exactly once: {v:?}"
    );
    v[0].clone()
}

async fn pair(rm: &RuntimeManager, tag: &str) -> (bool, Par) {
    let p = one(rm, tag).await;
    let parts = RhoTupleN::unapply(&p).unwrap_or_else(|| panic!("`{tag}` must be a pair: {p:?}"));
    assert_eq!(parts.len(), 2, "`{tag}` must be a pair: {p:?}");
    let ok = RhoBoolean::unapply(&parts[0])
        .unwrap_or_else(|| panic!("`{tag}`'s first element must be a boolean"));
    (ok, parts[1].clone())
}

async fn refused(rm: &RuntimeManager, tag: &str) -> String {
    let (ok, reason) = pair(rm, tag).await;
    assert!(!ok, "`{tag}` must be refused, and it was answered instead");
    RhoString::unapply(&reason)
        .unwrap_or_else(|| panic!("`{tag}`'s reason must be a string: {reason:?}"))
        .to_string()
}

async fn value(rm: &RuntimeManager, tag: &str) -> Par {
    let (ok, v) = pair(rm, tag).await;
    assert!(ok, "`{tag}` must be answered, and it was refused: {v:?}");
    v
}

async fn answered_amount(rm: &RuntimeManager, tag: &str) -> (Par, i64) {
    let v = value(rm, tag).await;
    let parts =
        RhoTupleN::unapply(&v).unwrap_or_else(|| panic!("`{tag}` must answer an amount: {v:?}"));
    assert_eq!(parts.len(), 2, "`{tag}` must answer an amount: {v:?}");
    let n = RhoNumber::unapply(&parts[1])
        .unwrap_or_else(|| panic!("`{tag}`'s amount must hold an Int: {v:?}"));
    (parts[0].clone(), n)
}

async fn kit(rm: &RuntimeManager, tag: &str) -> (Par, Par, Par) {
    let v = one(rm, tag).await;
    let parts =
        RhoTupleN::unapply(&v).unwrap_or_else(|| panic!("`{tag}` must be a 3-tuple: {v:?}"));
    assert_eq!(parts.len(), 3, "`{tag}` must be a 3-tuple: {v:?}");
    (parts[0].clone(), parts[1].clone(), parts[2].clone())
}

fn with_big_stack<F>(body: F)
where
    F: std::future::Future<Output = ()> + Send + 'static,
{
    const STACK: usize = 32 * 1024 * 1024;
    std::thread::Builder::new()
        .stack_size(STACK)
        .spawn(|| {
            tokio::runtime::Builder::new_multi_thread()
                .thread_stack_size(STACK)
                .enable_all()
                .build()
                .expect("a tokio runtime")
                .block_on(body)
        })
        .expect("spawn the test thread")
        .join()
        .expect("the test thread panicked");
}

#[test]
fn lean_ertp_nat_amount_corpus() {
    use std::collections::BTreeSet;
    let mut seen = BTreeSet::new();
    let rows: Vec<(i64, i64, Option<i64>)> =
        include_str!("../../spec/conformance/ertp-nat-amount.tsv")
            .lines()
            .map(|line| {
                let fields: Vec<_> = line.split('\t').collect();
                assert_eq!(fields.len(), 4, "invalid corpus row: {line}");
                assert_eq!(fields[0], "ertp-nat-add", "unknown corpus layer");
                let left: i64 = fields[1].parse().expect("left operand is a Rholang Int");
                let right: i64 = fields[2].parse().expect("right operand is a Rholang Int");
                assert!(left >= 0 && right >= 0, "Nat operands must be nonnegative");
                assert!(seen.insert((left, right)), "duplicate corpus input: {line}");
                let result = if fields[3] == "refused" {
                    None
                } else {
                    let n: i64 = fields[3].parse().expect("expected result is a Rholang Int");
                    assert!(n >= 0, "expected result is a Nat");
                    Some(n)
                };
                (left, right, result)
            })
            .collect();
    assert_eq!(
        rows.len(),
        12,
        "the emitted case count is part of this witness"
    );
    assert_eq!(rows.iter().filter(|r| r.2.is_some()).count(), 9);
    assert_eq!(rows.iter().filter(|r| r.2.is_none()).count(), 3);
    let mut calls = Vec::new();
    for (i, (left, right, _)) in rows.iter().enumerate() {
        calls.push(format!(
            r#"new reply in {{
                @am!("add", (brand, {left}), (brand, {right}), *reply) |
                for (@x <- reply) {{ @"nat-corpus-{i}"!(x) }}
            }}"#
        ));
    }
    let body = format!(
        r#"new kitCh in {{
            @ERTP!("makeIssuerKit", *kitCh) |
            for (@(brand, mint, issuer) <- kitCh) {{
                @"nat-corpus-kit"!((brand, mint, issuer)) |
                new amCh in {{
                    @issuer!("getAmountMath", *amCh) |
                    for (@(true, am) <- amCh) {{ {} }}
                }}
            }}
        }}"#,
        calls.join(" | "),
    );
    with_big_stack(async move {
        let rm = play_blessed(&[body.as_str()]).await;
        let (brand, _, _) = kit(&rm, "nat-corpus-kit").await;
        for (i, (_, _, expected)) in rows.into_iter().enumerate() {
            let tag = format!("nat-corpus-{i}");
            if let Some(n) = expected {
                assert_eq!(
                    answered_amount(&rm, &tag).await,
                    (brand.clone(), n),
                    "{tag}"
                );
            } else {
                assert_eq!(
                    refused(&rm, &tag).await,
                    "the sum is larger than an amount can hold",
                    "{tag}"
                );
            }
        }
    });
}
