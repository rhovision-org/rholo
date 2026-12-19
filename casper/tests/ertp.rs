//! **The ERTP object API** — `casper/src/genesis/resources/ERTP.rho` over Rholang issuer state,
//! with `rho:rchain:ertp:ledger` as the pure value-helper and REV reserve boundary (W2.1). Issue
//! #249, condition 3; extended by #758.
//!
//! The contract is installed here the way any deploy is: `compute_genesis` plays the `.rho` file as
//! an ordinary deploy signed by a fixed key, so the URI the file registers itself under is derivable
//! (`registry_insert_signed` derives it from the deployer's public key) and a second deploy can look
//! the contract up and call it. **Nothing in this file consults the blessing** — the alias tier
//! (`rho:rchain:ertp`) is W2.3's, and the fresh-chain gate that uses it is W2.4's. That is the
//! separation the two tests exist for: this one proves the contract, the other proves the blessing.
//!
//! Every assertion is read back out of the **block path**, not out of the contract: the driver
//! deploy reports each observation on its own `@"tag"` channel, and a missing tag is a failed
//! assertion with a name. That matters because an unmatched `for` in Rholang is silent — the failure
//! mode this port keeps meeting is a call that reaches nothing and looks like a client bug.
//!
//! The load-bearing clause is [`a_payment_of_one_brand_is_refused_by_another_brands_purse_and_survives_it`]:
//! a refused cross-brand deposit must leave the payment **live**, which is what distinguishes a
//! brand check from a burn.

mod common;

use rchain_casper::genesis::contracts::{ProofOfStake, Registry, Vault};
use rchain_casper::genesis::default_blessed_terms;
use rchain_casper::runtime_manager::RuntimeManager;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use rchain_casper::merging::{BlockIndex, MergeScope, RejectionsMap};
use rchain_crypto::hash::blake2b256;
use rchain_crypto::hash::blake2b256_hash::Blake2b256Hash;
use rchain_crypto::hash::blake2b512_random::Blake2b512Random;
use rchain_crypto::private_key::PrivateKey;
use rchain_crypto::public_key::PublicKey;
use rchain_crypto::signatures::secp256k1::Secp256k1;
use rchain_crypto::signatures::signatures_alg::SignaturesAlg;
use rchain_models::ast::{Expr, Par};
use rchain_models::block::state_hash::StateHash;
use rchain_models::block_hash::BlockHash;
use rchain_models::casper::protocol::casper_message::{DeployData, SignedDeployData};
use rchain_models::par_ops::from_expr;
use rchain_models::rholang::RhoType::{
    RhoBoolean, RhoMap, RhoName, RhoNumber, RhoSet, RhoString, RhoTupleN,
};
use rchain_models::sorted::SortedProc;
use rchain_models::sorter::{par_map, par_set};
use rchain_models::validator::Validator;
use rchain_rholang::merging::SidecarRecord;
use rchain_rholang::native_state::{NativeSystemState, PosGenesis};
use rchain_rholang::system_processes::BlockData;
use rchain_rholang::util::rev_address::RevAddress;
use rchain_rspace::merger::event_log_index::NumberChannelsDiff;
use rchain_shared::refined::{BlockHeight, NonNegI64, SeqNum};
use rchain_shared::serialize::Serialize;

use common::build_runtime_manager;

/// The contract, exactly as genesis will embed it.
const ERTP_RHO: &str = include_str!("../src/genesis/resources/ERTP.rho");

/// The key the contract is installed under. Its public half determines the `rho:id` the file
/// registers itself under, so a driver can name the contract without the blessing.
const ERTP_SEED: u8 = 21;

fn fixed_rand() -> Blake2b512Random {
    Blake2b512Random::from_init(&[11u8; 32])
}

/// A deploy signed by a **real** key pair, so `rho:rchain:deployerId` is a genuine public key and
/// the registry URI is the one `registry_insert_signed` derives from it.
fn deploy_signed_by(term: &str, seed: u8) -> SignedDeployData {
    deploy_signed_by_at(term, seed, 1)
}

/// The same, with the phlo price chosen. **A REV flow that spends from the deployer's own vault uses
/// `0`**, because pre-charge would otherwise move that same account and the arithmetic on it would
/// be "minus the fee" rather than exact.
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

/// The `rho:id` the ERTP deploy registers itself under — the same derivation
/// `registry_insert_signed` performs, so the two cannot drift without this test failing.
fn ertp_uri() -> String {
    let sk = PrivateKey::new(vec![ERTP_SEED; 32]);
    let pk = Secp256k1
        .to_public(&sk)
        .expect("a fixed 32-byte scalar is a valid secp256k1 key");
    rchain_rholang::registry::build_uri(&blake2b256::hash(pk.bytes()))
}

/// A driver: look `target` up, then run `body`. The lookup is the consumer's own idiom
/// (`rho:registry:lookup` → `for (@(_, C) <- ch) { @C!(…) }`), so a contract that registered nothing
/// fails here rather than silently.
///
/// `target` is either the contract's own `rho:id` — what W2.2 uses, so the gate does not depend on
/// the blessing — or the shorthand `rho:rchain:ertp`, which is what W2.4 uses. Both are URI
/// literals to the lookup, which is exactly why one helper serves both and why the two tests differ
/// only in what they are evidence *about*.
fn driver(target: &str, body: &str) -> SignedDeployData {
    driver_by(target, body, ERTP_SEED + 1)
}

/// The same, signed by a chosen key — the REV drivers need a deployer whose vault is seeded, so
/// "who is asking" and "what the contract is" have to be separable.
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

/// Play a list of deploys through the genesis path, returning the manager at the post-state and each
/// deploy's verdict: `None` when it succeeded, or the error when it did not.
///
/// **The REV gate needs the failing case**, so it is reported rather than asserted here: a forged
/// mint that presents *bytes* where a name is expected is refused by erroring the deploy
/// (`ertp_name`), which is how a refusal reaches a caller at the chain level — the deploy is not
/// accepted and no state moves.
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

/// Play a list of deploys through the genesis path and return the manager at the post-state, so the
/// tags can be read. A deploy that did not succeed is reported by index, because that is the one
/// failure that makes every assertion below vacuous at once.
async fn play_terms(terms: &[SignedDeployData]) -> RuntimeManager {
    let (rm, _, verdicts) = play_and_report(terms, &[]).await;
    for (i, verdict) in verdicts.iter().enumerate() {
        assert!(verdict.is_none(), "deploy #{i} failed: {verdict:?}");
    }
    rm
}

/// **W2.2's vehicle**: the contract installed as an ordinary deploy, then each driver reaching it by
/// its own `rho:id`. Nothing here consults the blessing.
async fn play(bodies: &[&str]) -> RuntimeManager {
    let mut terms = vec![deploy_signed_by(ERTP_RHO, ERTP_SEED)];
    terms.extend(bodies.iter().map(|b| driver(&ertp_uri(), b)));
    play_terms(&terms).await
}

/// **W2.4's vehicle**: a real chain's blessed set, then each driver reaching the contract through
/// the shorthand a consumer hardcodes.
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

/// The same vehicle as [`play_blessed`], preserving each body deploy's verdict (including a
/// deploy error raised by the canonicaliser before a payment can be constructed).
async fn play_blessed_report(bodies: &[&str]) -> (RuntimeManager, Vec<Option<String>>) {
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
    let first_driver = terms.len();
    terms.extend(bodies.iter().map(|b| driver("rho:rchain:ertp", b)));
    let (rm, _, verdicts) = play_and_report(&terms, &[]).await;
    (rm, verdicts[first_driver..].to_vec())
}

/// The same vehicle as [`play_blessed`], returning each body deploy's phlo cost.
async fn play_blessed_costs(bodies: &[&str]) -> (RuntimeManager, Vec<i64>) {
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
    let first_driver = terms.len();
    terms.extend(bodies.iter().map(|b| driver("rho:rchain:ertp", b)));
    let rm = build_runtime_manager().await;
    let (_, _, results) = rm
        .compute_genesis(
            &terms,
            &fixed_rand(),
            BlockData::empty(),
            &PosGenesis::default(),
            &[],
        )
        .await
        .expect("compute_genesis");
    let costs = results[first_driver..]
        .iter()
        .map(|r| {
            assert!(
                r.eval_result.succeeded(),
                "a measured ERTP deploy failed: {:?}",
                r.eval_result.errors
            );
            r.eval_result.cost.value
        })
        .collect();
    (rm, costs)
}

/// The PoS parameters a test genesis needs (the same shape `genesis_registry.rs` uses).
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

/// The genesis ceremony's identity, fixed so a test genesis is deterministic.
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

/// Everything sent to `@"tag"`. An absent tag is a failed assertion, not an error, so every caller
/// checks the length.
async fn read(rm: &RuntimeManager, tag: &str) -> Vec<Par> {
    rm.runtime()
        .get_data_par(&SortedProc::new(from_expr(Expr::GString(tag.to_string()))))
        .await
        .expect("read the driver's output channel")
}

/// The one value sent to `@"tag"`.
async fn one(rm: &RuntimeManager, tag: &str) -> Par {
    let v = read(rm, tag).await;
    assert_eq!(
        v.len(),
        1,
        "`{tag}` must have been sent exactly once: {v:?}"
    );
    v[0].clone()
}

/// The `(true, value)` / `(false, reason)` pair every ERTP op replies in.
async fn pair(rm: &RuntimeManager, tag: &str) -> (bool, Par) {
    let p = one(rm, tag).await;
    let parts = RhoTupleN::unapply(&p).unwrap_or_else(|| panic!("`{tag}` must be a pair: {p:?}"));
    assert_eq!(parts.len(), 2, "`{tag}` must be a pair: {p:?}");
    let ok = RhoBoolean::unapply(&parts[0])
        .unwrap_or_else(|| panic!("`{tag}`'s first element must be a boolean"));
    (ok, parts[1].clone())
}

/// A refusal and its reason — the assertion that an op *declined* rather than answered.
async fn refused(rm: &RuntimeManager, tag: &str) -> String {
    let (ok, reason) = pair(rm, tag).await;
    assert!(!ok, "`{tag}` must be refused, and it was answered instead");
    RhoString::unapply(&reason)
        .unwrap_or_else(|| panic!("`{tag}`'s reason must be a string: {reason:?}"))
        .to_string()
}

/// A reply that must be an answer, not a refusal.
async fn value(rm: &RuntimeManager, tag: &str) -> Par {
    let (ok, v) = pair(rm, tag).await;
    assert!(ok, "`{tag}` must be answered, and it was refused: {v:?}");
    v
}

/// The Int an answered op replied — `(true, n)`, which is the shape every op but `makeIssuerKit`
/// uses.
/// The bare numeric value of a value accessor such as `amountMath.getValue` for a nat brand.
async fn answered_int(rm: &RuntimeManager, tag: &str) -> i64 {
    let v = value(rm, tag).await;
    RhoNumber::unapply(&v).unwrap_or_else(|| panic!("`{tag}` must answer an Int: {v:?}"))
}

async fn answered_number(rm: &RuntimeManager, tag: &str) -> i64 {
    let (_, n) = answered_amount(rm, tag).await;
    n
}

/// The **amount** an answered op replied — `(true, (brand, n))`, the shape `amountMath`'s
/// constructors and arithmetic use.
async fn answered_amount(rm: &RuntimeManager, tag: &str) -> (Par, i64) {
    let v = value(rm, tag).await;
    let parts =
        RhoTupleN::unapply(&v).unwrap_or_else(|| panic!("`{tag}` must answer an amount: {v:?}"));
    assert_eq!(parts.len(), 2, "`{tag}` must answer an amount: {v:?}");
    let n = RhoNumber::unapply(&parts[1])
        .unwrap_or_else(|| panic!("`{tag}`'s amount must hold an Int: {v:?}"));
    (parts[0].clone(), n)
}

/// The **set amount** an answered op replied — `(true, (brand, Set(...)))`, the shape a set brand's
/// constructor and arithmetic use. The labels are sorted so the assertion does not depend on the
/// canonical set's internal order.
/// Extract the numeric value from a branded amount reply `(brand, value)`.
fn amount_value(par: &Par) -> i64 {
    let parts =
        RhoTupleN::unapply(par).unwrap_or_else(|| panic!("expected a branded amount: {par:?}"));
    assert_eq!(parts.len(), 2, "expected a branded amount: {par:?}");
    RhoNumber::unapply(&parts[1])
        .unwrap_or_else(|| panic!("expected an amount's numeric value: {par:?}"))
}

async fn answered_set(rm: &RuntimeManager, tag: &str) -> (Par, Vec<String>) {
    let v = value(rm, tag).await;
    let parts =
        RhoTupleN::unapply(&v).unwrap_or_else(|| panic!("`{tag}` must answer an amount: {v:?}"));
    assert_eq!(parts.len(), 2, "`{tag}` must answer an amount: {v:?}");
    let elements = RhoSet::unapply(&parts[1])
        .unwrap_or_else(|| panic!("`{tag}`'s amount must hold a set: {v:?}"));
    let mut labels: Vec<String> = elements
        .iter()
        .map(|element| {
            RhoString::unapply(element)
                .unwrap_or_else(|| panic!("`{tag}`'s set element must be a String: {element:?}"))
                .to_string()
        })
        .collect();
    labels.sort();
    (parts[0].clone(), labels)
}

/// The **copyBag amount** an answered op replied — `(true, (brand, {label: count}))`. The map is
/// read into a `BTreeMap` so the assertion does not depend on the canonical map's internal order.
async fn answered_bag(
    rm: &RuntimeManager,
    tag: &str,
) -> (Par, std::collections::BTreeMap<String, i64>) {
    let v = value(rm, tag).await;
    let parts =
        RhoTupleN::unapply(&v).unwrap_or_else(|| panic!("`{tag}` must answer an amount: {v:?}"));
    assert_eq!(parts.len(), 2, "`{tag}` must answer an amount: {v:?}");
    let kvs = RhoMap::unapply(&parts[1])
        .unwrap_or_else(|| panic!("`{tag}`'s amount must hold a map: {v:?}"));
    let bag: std::collections::BTreeMap<String, i64> = kvs
        .iter()
        .map(|(label, count)| {
            let label = RhoString::unapply(label)
                .unwrap_or_else(|| panic!("`{tag}`'s label must be a String: {label:?}"))
                .to_string();
            let count = RhoNumber::unapply(count)
                .unwrap_or_else(|| panic!("`{tag}`'s count must be an Int: {count:?}"));
            (label, count)
        })
        .collect();
    (parts[0].clone(), bag)
}

async fn boolean(rm: &RuntimeManager, tag: &str) -> bool {
    let v = one(rm, tag).await;
    RhoBoolean::unapply(&v).unwrap_or_else(|| panic!("`{tag}` must be a boolean: {v:?}"))
}

/// The boolean an answered op replied — `(true, true)`, the shape `isEqual` and `isEmpty` use.
async fn answered_boolean(rm: &RuntimeManager, tag: &str) -> bool {
    let v = value(rm, tag).await;
    RhoBoolean::unapply(&v).unwrap_or_else(|| panic!("`{tag}` must answer a boolean: {v:?}"))
}

/// A capability on the wire is `bundle+{*name}` — the shape every ERTP handle takes (the kit, a
/// purse, a payment, the facet). Asserting *that* rather than "not a number" is the difference
/// between checking the reply is a handle and checking the reply is not the wrong thing.
fn assert_capability(p: &Par, what: &str) {
    assert_eq!(
        p.bundles.len(),
        1,
        "{what} must be a bundle over a name: {p:?}"
    );
    assert_eq!(
        p.bundles[0].body.unforgeables.len(),
        1,
        "{what} must be a bundle over an unforgeable name: {p:?}"
    );
}

/// The three parts of a reported kit — `(brand, mint, issuer)`, Agoric's shape.
async fn kit(rm: &RuntimeManager, tag: &str) -> (Par, Par, Par) {
    let v = one(rm, tag).await;
    let parts =
        RhoTupleN::unapply(&v).unwrap_or_else(|| panic!("`{tag}` must be a 3-tuple: {v:?}"));
    assert_eq!(parts.len(), 3, "`{tag}` must be a 3-tuple: {v:?}");
    (parts[0].clone(), parts[1].clone(), parts[2].clone())
}

/// Run an async body on a worker thread with the node's 32 MiB stack: the blessed contracts recurse
/// deeper than the default 2 MiB test stack allows when they parse and normalize.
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

/// **A kit is `(brand, mint, issuer)`, the issuer knows its brand, and a fresh purse is empty.**
///
/// The three are pairwise distinct: a kit whose brand *is* its mint would make "who may mint this?"
/// answerable by anyone holding an amount, which is the whole distinction ERTP exists to draw.
#[test]
fn a_kit_makes_a_brand_a_mint_and_an_issuer() {
    with_big_stack(async {
        let rm = play(&[r#"
new kitCh in {
  @ERTP!("makeIssuerKit", *kitCh) |
  for (@(brand, mint, issuer) <- kitCh) {
    @"kit"!((brand, mint, issuer)) |
    new bc, pc in {
      // One boolean, so a collision names itself rather than three separate reads.
      @"kit-collides"!((brand == mint) || (brand == issuer) || (mint == issuer)) |
      @issuer!("getBrand", *bc) |
      for (@r <- bc) { @"issuer-brand"!(r) } |
      @issuer!("makeEmptyPurse", *pc) |
      for (@r <- pc) {
        match r {
          (true, purse) => {
            new cc in {
              @purse!("getCurrentAmount", *cc) |
              for (@b <- cc) { @"empty-purse"!(b) }
            }
          }
          _ => { @"empty-purse"!(r) }
        }
      }
    }
  }
}
"#])
        .await;

        let (brand, _, _) = kit(&rm, "kit").await;
        assert!(
            !boolean(&rm, "kit-collides").await,
            "the brand, the mint and the issuer must be three different names"
        );
        assert_eq!(
            value(&rm, "issuer-brand").await,
            brand,
            "the issuer's `getBrand` must be the kit's brand, by structural equality"
        );
        assert_eq!(
            answered_number(&rm, "empty-purse").await,
            0,
            "a purse from `makeEmptyPurse` must read zero"
        );
    });
}

/// **A minted payment carries its brand and its amount, a deposit credits the purse, and the second
/// deposit of the same payment is refused with the balance unmoved.** That last clause is ERTP's
/// double-spend guard: a payment that could be deposited twice is a purse.
#[test]
fn a_payment_is_spent_by_its_first_deposit() {
    with_big_stack(async {
        let rm = play(&[r#"
new kitCh in {
  @ERTP!("makeIssuerKit", *kitCh) |
  for (@(brand, mint, issuer) <- kitCh) {
    @"kit"!((brand, mint, issuer)) |
    new amCh in {
      @issuer!("getAmountMath", *amCh) |
      for (@(true, am) <- amCh) {
        new amtCh in {
          @am!("make", brand, 10, *amtCh) |
          for (@(true, amount) <- amtCh) {
            new payCh in {
              @mint!("mintPayment", amount, *payCh) |
              for (@(true, payment) <- payCh) {
                new abCh in {
                  @payment!("getAllegedBrand", *abCh) |
                  for (@r <- abCh) { @"payment-brand"!(r) }
                } |
                new aoCh in {
                  @issuer!("getAmountOf", payment, *aoCh) |
                  for (@r <- aoCh) { @"payment-amount"!(r) }
                } |
                new pc in {
                  @issuer!("makeEmptyPurse", *pc) |
                  for (@(true, purse) <- pc) {
                    new d1 in {
                      @purse!("deposit", payment, *d1) |
                      for (@r1 <- d1) {
                        @"first-deposit"!(r1) |
                        new d2 in {
                          @purse!("deposit", payment, *d2) |
                          for (@r2 <- d2) {
                            @"second-deposit"!(r2) |
                            new cc in {
                              @purse!("getCurrentAmount", *cc) |
                              for (@b <- cc) { @"balance-after"!(b) }
                            }
                          }
                        }
                      }
                    }
                  }
                }
              }
            }
          }
        }
      }
    }
  }
}
"#])
        .await;

        let (brand, _, _) = kit(&rm, "kit").await;
        assert_eq!(
            value(&rm, "payment-brand").await,
            brand,
            "a minted payment must report the brand it was minted under"
        );
        assert_eq!(answered_number(&rm, "payment-amount").await, 10);
        assert_eq!(answered_number(&rm, "first-deposit").await, 10);
        assert_eq!(
            refused(&rm, "second-deposit").await,
            "that payment has already been deposited",
            "a payment is consumed by its first deposit"
        );
        assert_eq!(
            answered_number(&rm, "balance-after").await,
            10,
            "the refused second deposit must not have moved the balance"
        );
    });
}

/// A payment and a purse are two facets of one holding type: the purse facet is reusable
/// across deposits and exposes its balance, while the payment facet is one-shot and exposes no
/// public amount getter. Passing a purse capability where a payment is expected is not accepted
/// (the purse has no proof arm), so the capability boundaries do not cross.
#[test]
fn a_payment_and_purse_are_facets_of_one_holding_without_crossing_capabilities() {
    with_big_stack(async {
        let script = r#"new kitCh in {
          @ERTP!("makeIssuerKit", "FACET", "nat", *kitCh) |
          for (@(brand, mint, issuer) <- kitCh) {
            new amCh in {
              @issuer!("getAmountMath", *amCh) |
              for (@(true, am) <- amCh) {
                new aCh, bCh in {
                  @am!("make", brand, 2, *aCh) |
                  @am!("make", brand, 3, *bCh) |
                  for (@(true, two) <- aCh & @(true, three) <- bCh) {
                    new m1, m2, paCh, pbCh in {
                      @mint!("mintPayment", two, *m1) |
                      @mint!("mintPayment", three, *m2) |
                      @issuer!("makeEmptyPurse", *paCh) |
                      @issuer!("makeEmptyPurse", *pbCh) |
                      for (@(true, pay1) <- m1 & @(true, pay2) <- m2 &
                           @(true, purseA) <- paCh & @(true, purseB) <- pbCh) {
                        new d1 in {
                          @purseA!("deposit", pay1, *d1) |
                          for (@(true, _) <- d1) {
                            new d2 in {
                              @purseA!("deposit", pay2, *d2) |
                              for (@(true, _) <- d2) {
                                // A payment has no public current-amount arm.
                                new pcCh, badCh in {
                                  @pay1!("getCurrentAmount", *pcCh) |
                                  for (@r <- pcCh) { @"payment-current-amount"!(r) } |
                                  @pay1!("getCurrentAmount", *badCh)
                                } |
                                // A purse is not accepted where a payment is expected.
                                @purseB!("deposit", purseA, *aCh) |
                                new balA, balB in {
                                  @purseA!("getCurrentAmount", *balA) |
                                  @purseB!("getCurrentAmount", *balB) |
                                  for (@ba <- balA & @bb <- balB) {
                                    @"a-balance"!(ba) |
                                    @"b-balance"!(bb)
                                  }
                                }
                              }
                            }
                          }
                        }
                      }
                    }
                  }
                }
              }
            }
          }
        }"#;
        let rm = play_blessed(&[script]).await;
        assert_eq!(answered_number(&rm, "a-balance").await, 5);
        assert_eq!(answered_number(&rm, "b-balance").await, 0);
        assert!(read(&rm, "payment-current-amount").await.is_empty());
    });
}

/// **`makeEmpty` exists on each amount kind, and the empty amount is the identity of
/// addition on both sides.** Aria's research observed the existing empty-amount behaviour; this
/// pins the public surface dckc's review asked each amountMath to own.
#[test]
fn every_amount_math_makes_the_empty_amount_and_adds_it_as_identity() {
    with_big_stack(async {
        for (kind, value) in [
            ("nat", "5"),
            ("set", "Set(\"a\")"),
            ("copyBag", "{ \"a\": 1 }"),
        ] {
            let script = format!(
                r#"new kitCh, amCh, ec, aCh, eCh, lCh, rCh, iCh in {{
  @ERTP!("makeIssuerKit", "EMPTY", "{kind}", *kitCh) |
  for (@(brand, _mint, issuer) <- kitCh) {{
    @issuer!("getAmountMath", *amCh) |
    for (@(true, am) <- amCh) {{
      @am!("makeEmpty", *ec) |
      @am!("make", brand, {value}, *aCh) |
      for (@(true, empty) <- ec & @(true, amount) <- aCh) {{
        @am!("isEmpty", empty, *eCh) |
        @am!("add", empty, amount, *lCh) |
        @am!("add", amount, empty, *rCh) |
        for (@ie <- eCh & @(true, left) <- lCh & @(true, right) <- rCh) {{
          @am!("isEqual", left, amount, *iCh) |
          for (@le <- iCh) {{
            new jCh in {{
              @am!("isEqual", right, amount, *jCh) |
              for (@re <- jCh) {{ @"result"!((ie, le, re)) }}
            }}
          }}
        }}
      }}
    }}
  }}
}}"#
            );
            let rm = play_blessed(&[&script]).await;
            let result = one(&rm, "result").await;
            let parts = RhoTupleN::unapply(&result).expect("three bools");
            assert_eq!(parts.len(), 3, "isEmpty and both add identities");
            for (part, label) in parts
                .iter()
                .zip(["isEmpty", "left identity", "right identity"])
            {
                let pair = RhoTupleN::unapply(part).expect("boolean pair");
                assert_eq!(pair.len(), 2, "boolean pair");
                assert!(
                    RhoBoolean::unapply(&pair[0]).unwrap_or(false),
                    "{label} answered"
                );
                assert!(
                    RhoBoolean::unapply(&pair[1]).unwrap_or(false),
                    "{kind}: {label}"
                );
            }
        }
    });
}

/// **A spent payment is not a zero: the issuer's amount query refuses it.** This pins the
/// query/consumption distinction the record model states and keeps a spent payment from being
/// reported as an empty live payment.
#[test]
fn a_spent_payment_amount_query_refuses() {
    with_big_stack(async {
        let rm = play(&[r#"
new kitCh in {
  @ERTP!("makeIssuerKit", "SPENTQ", "nat", *kitCh) |
  for (@(brand, mint, issuer) <- kitCh) {
    new amCh in {
      @issuer!("getAmountMath", *amCh) |
      for (@(true, am) <- amCh) {
        new aCh in {
          @am!("make", brand, 5, *aCh) |
          for (@(true, amount) <- aCh) {
            new mCh in {
              @mint!("mintPayment", amount, *mCh) |
              for (@(true, pay) <- mCh) {
                new pCh in {
                  @issuer!("makeEmptyPurse", *pCh) |
                  for (@(true, purse) <- pCh) {
                    new dCh in {
                      @purse!("deposit", pay, *dCh) |
                      for (@(true, _) <- dCh) {
                        new qCh in {
                          @issuer!("getAmountOf", pay, *qCh) |
                          for (@q <- qCh) { @"after-spend"!(q) }
                        }
                      }
                    }
                  }
                }
              }
            }
          }
        }
      }
    }
  }
}"#])
        .await;
        assert_eq!(
            refused(&rm, "after-spend").await,
            "that payment has already been consumed"
        );
    });
}

/// **The acceptance clause: a payment of one brand is refused by another brand's purse — and
/// survives it.** The refusal must leave the payment *live*, so the deposit into its own brand's
/// purse afterwards succeeds. A purse that burned a foreign payment would pass a weaker test.
///
/// The order is the point: B's refusal finishes, **then** A's deposit runs.
#[test]
fn a_payment_of_one_brand_is_refused_by_another_brands_purse_and_survives_it() {
    with_big_stack(async {
        let rm = play(&[r#"
new kitA, kitB in {
  @ERTP!("makeIssuerKit", *kitA) |
  @ERTP!("makeIssuerKit", *kitB) |
  for (@(brandA, mintA, issuerA) <- kitA & @(brandB, mintB, issuerB) <- kitB) {
    @"kitA"!((brandA, mintA, issuerA)) |
    @"kitB"!((brandB, mintB, issuerB)) |
    new amCh in {
      @issuerA!("getAmountMath", *amCh) |
      for (@(true, am) <- amCh) {
        new amtCh in {
          @am!("make", brandA, 10, *amtCh) |
          for (@(true, amount) <- amtCh) {
            new payCh in {
              @mintA!("mintPayment", amount, *payCh) |
              for (@(true, paymentA) <- payCh) {
                new pbc in {
                  @issuerB!("makeEmptyPurse", *pbc) |
                  for (@(true, purseB) <- pbc) {
                    new d1 in {
                      // B's purse, A's payment, and B's brand stated by B.
                      @purseB!("deposit", paymentA, *d1) |
                      for (@r1 <- d1) {
                        @"b-deposit-a"!(r1) |
                        new cb in {
                          @purseB!("getCurrentAmount", *cb) |
                          for (@b <- cb) { @"b-balance"!(b) }
                        } |
                        // Only now: the same payment, its own brand's purse.
                        new pac in {
                          @issuerA!("makeEmptyPurse", *pac) |
                          for (@(true, purseA) <- pac) {
                            new d2 in {
                              @purseA!("deposit", paymentA, *d2) |
                              for (@r2 <- d2) { @"a-deposit-a"!(r2) }
                            }
                          }
                        }
                      }
                    }
                  }
                }
              }
            }
          }
        }
      }
    }
  }
}
"#])
        .await;

        let (brand_a, _, _) = kit(&rm, "kitA").await;
        let (brand_b, _, _) = kit(&rm, "kitB").await;
        assert_ne!(brand_a, brand_b, "two kits must not share a brand");

        assert_eq!(
            refused(&rm, "b-deposit-a").await,
            "no such payment",
            "another brand's purse must refuse the payment structurally: it names a token the \
             ledger does not know under this brand"
        );
        assert_eq!(
            answered_number(&rm, "b-balance").await,
            0,
            "the refused deposit must not have credited B's purse"
        );
        assert_eq!(
            answered_number(&rm, "a-deposit-a").await,
            10,
            "**the refused payment must stay live**: A's own purse must still be able to take it"
        );
    });
}

/// **A deposit facet can add and cannot withdraw.** `getDepositFacet` hands back a bundle of a
/// forwarder with one arm, so a facet holder never sees the purse's ledger token. The test sends
/// `withdraw` to the facet and asserts nothing ever answers it — which is the only observable form
/// of "the arm is not there", since an unmatched `for` in Rholang is silent.
#[test]
fn the_deposit_facet_can_add_and_cannot_withdraw() {
    with_big_stack(async {
        let rm = play(&[r#"
new kitCh in {
  @ERTP!("makeIssuerKit", *kitCh) |
  for (@(brand, mint, issuer) <- kitCh) {
    new pc in {
      @issuer!("makeEmptyPurse", *pc) |
      for (@(true, purse) <- pc) {
        new fc, wr in {
          @purse!("getDepositFacet", *fc) |
          for (@(true, facet) <- fc) {
            // Sent, but never answered: a reply here would be the defect.
            @facet!("withdraw", (brand, 1), *wr) |
            @"facet-probe-sent"!(true) |
            for (@_ <- wr) { @"facet-answered-withdraw"!(true) } |
            // …and the facet's one arm does work.
            new amCh in {
              @issuer!("getAmountMath", *amCh) |
              for (@(true, am) <- amCh) {
                new amtCh in {
                  @am!("make", brand, 10, *amtCh) |
                  for (@(true, amount) <- amtCh) {
                    new payCh in {
                      @mint!("mintPayment", amount, *payCh) |
                      for (@(true, payment) <- payCh) {
                        new dr in {
                          @facet!("deposit", payment, *dr) |
                          for (@r <- dr) {
                            @"facet-deposit"!(r) |
                            new cc in {
                              @purse!("getCurrentAmount", *cc) |
                              for (@b <- cc) { @"purse-after-facet-deposit"!(b) }
                            }
                          }
                        }
                      }
                    }
                  }
                }
              }
            }
          }
        }
      }
    }
  }
}
"#])
        .await;

        assert!(
            boolean(&rm, "facet-probe-sent").await,
            "the probe must have run, or the absence below proves nothing"
        );
        assert!(
            read(&rm, "facet-answered-withdraw").await.is_empty(),
            "a deposit facet must not answer `withdraw`"
        );
        assert_eq!(
            answered_number(&rm, "facet-deposit").await,
            10,
            "the facet's `deposit` must be the purse's `deposit`"
        );
        assert_eq!(
            answered_number(&rm, "purse-after-facet-deposit").await,
            10,
            "the facet must have credited the purse it came from"
        );
    });
}

/// **`amountMath`: the pair, the arithmetic, and every refusal that keeps an amount depositable.**
///
/// A value the ledger cannot hold must never come out of `amountMath`, because an amount that
/// exists and cannot be deposited is the silent kind of broken. `make(brand, -1)`, `make(brand,
/// BigInt(2))`, another brand's amount, a subtraction that would go negative and an addition that
/// leaves `i64` are all refusals — never truncations, never wraps.
#[test]
fn amount_math_refuses_what_the_ledger_could_not_hold() {
    with_big_stack(async {
        let rm = play(&[r#"
new kitA, kitB in {
  @ERTP!("makeIssuerKit", *kitA) |
  @ERTP!("makeIssuerKit", *kitB) |
  for (@(brandA, mintA, issuerA) <- kitA & @(brandB, mintB, issuerB) <- kitB) {
    @"kitA"!((brandA, mintA, issuerA)) |
    @"kitB"!((brandB, mintB, issuerB)) |
    new amCh in {
      @issuerA!("getAmountMath", *amCh) |
      for (@(true, am) <- amCh) {
        // --- make
        new r in { @am!("make", brandA, 5, *r) | for (@x <- r) { @"make-ok"!(x) } } |
        new r in { @am!("make", brandA, -1, *r) | for (@x <- r) { @"make-negative"!(x) } } |
        new r in { @am!("make", brandA, BigInt(2), *r) | for (@x <- r) { @"make-bigint"!(x) } } |
        new r in { @am!("make", brandB, 5, *r) | for (@x <- r) { @"make-foreign"!(x) } } |
        // --- getValue, and the pair it insists on
        new r in { @am!("getValue", (brandA, 5), *r) | for (@x <- r) { @"get-value"!(x) } } |
        new r in { @am!("getValue", (brandB, 5), *r) | for (@x <- r) { @"get-value-foreign"!(x) } } |
        new r in { @am!("getValue", 5, *r) | for (@x <- r) { @"get-value-bare"!(x) } } |
        // --- add and subtract, on amounts made here
        new ma in {
          @am!("make", brandA, 5, *ma) |
          for (@(true, five) <- ma) {
            new mb in {
              @am!("make", brandA, 7, *mb) |
              for (@(true, seven) <- mb) {
                new r in { @am!("add", five, seven, *r) | for (@x <- r) { @"add-ok"!(x) } } |
                new r in { @am!("subtract", seven, five, *r) | for (@x <- r) { @"subtract-ok"!(x) } } |
                new r in { @am!("subtract", five, seven, *r) | for (@x <- r) { @"subtract-negative"!(x) } } |
                new r in { @am!("add", five, (brandB, 5), *r) | for (@x <- r) { @"add-foreign"!(x) } } |
                new r in { @am!("isEqual", five, (brandA, 5), *r) | for (@x <- r) { @"is-equal"!(x) } } |
                new r in { @am!("isEmpty", (brandA, 0), *r) | for (@x <- r) { @"is-empty"!(x) } } |
                new r in { @am!("isEmpty", five, *r) | for (@x <- r) { @"is-not-empty"!(x) } }
              }
            }
          }
        } |
        // --- the i64 bound
        new mm in {
          @am!("make", brandA, 9223372036854775807, *mm) |
          for (@(true, max) <- mm) {
            new mo in {
              @am!("make", brandA, 1, *mo) |
              for (@(true, one) <- mo) {
                new r in { @am!("add", max, one, *r) | for (@x <- r) { @"add-overflow"!(x) } } |
                new r in { @am!("subtract", max, max, *r) | for (@x <- r) { @"subtract-to-zero"!(x) } }
              }
            }
          }
        } |
        // --- the brand the math is bound to
        new r in { @am!("getBrand", *r) | for (@x <- r) { @"amount-math-brand"!(x) } }
      }
    }
  }
}
"#])
        .await;

        let (brand_a, _, _) = kit(&rm, "kitA").await;
        let (brand_b, _, _) = kit(&rm, "kitB").await;

        // The pair itself, and the two values `make` refuses.
        let made = value(&rm, "make-ok").await;
        let parts = RhoTupleN::unapply(&made).expect("an amount is a pair");
        assert_eq!(
            parts[0].clone(),
            brand_a,
            "an amount must carry the brand it was made of"
        );
        assert_eq!(RhoNumber::unapply(&parts[1]), Some(5));
        assert_eq!(
            refused(&rm, "make-negative").await,
            "an amount is not negative"
        );
        assert_eq!(
            refused(&rm, "make-bigint").await,
            "an amount's value is an Int",
            "a BigInt is not an `Int` the ledger could hold — refused, never truncated"
        );
        assert_eq!(
            refused(&rm, "make-foreign").await,
            "that amount is of another brand"
        );

        // Reading, and the shapes it refuses.
        assert_eq!(answered_int(&rm, "get-value").await, 5);
        assert_eq!(
            refused(&rm, "get-value-foreign").await,
            "that amount is of another brand"
        );
        assert_eq!(
            refused(&rm, "get-value-bare").await,
            "an amount is a (brand, value) pair"
        );

        // Arithmetic. `add` and `subtract` answer *amounts*, so the brand must be carried through
        // as well as the number.
        let (sum_brand, sum) = answered_amount(&rm, "add-ok").await;
        assert_eq!(sum, 12);
        assert_eq!(sum_brand, brand_a);
        let (difference_brand, difference) = answered_amount(&rm, "subtract-ok").await;
        assert_eq!(difference, 2);
        assert_eq!(difference_brand, brand_a);
        assert_eq!(
            refused(&rm, "subtract-negative").await,
            "the subtraction would be negative"
        );
        assert_eq!(
            refused(&rm, "add-foreign").await,
            "that amount is of another brand",
            "two brands cannot be added"
        );
        assert!(answered_boolean(&rm, "is-equal").await);
        assert!(answered_boolean(&rm, "is-empty").await);
        assert!(!answered_boolean(&rm, "is-not-empty").await);

        // The bound, at the boundary and one past it.
        assert_eq!(
            answered_amount(&rm, "subtract-to-zero").await.1,
            0,
            "`i64::MAX - i64::MAX` must be an amount"
        );
        assert_eq!(
            refused(&rm, "add-overflow").await,
            "the sum is larger than an amount can hold",
            "`i64::MAX + 1` promotes to a BigInt, which no purse could hold"
        );

        // And the math is bound to one brand.
        assert_eq!(value(&rm, "amount-math-brand").await, brand_a);
        assert_ne!(brand_a, brand_b);
    });
}

/// **A purse gives a payment back out of itself, and refuses to give more than it holds.**
///
/// `withdraw` is the arm the issuer's authority reaches through, so it is the one that must not be
/// tricked into a negative balance: the amount is validated by the *purse* before the ledger sees
/// it, because the ledger's own amount parser refuses a negative by failing the deploy rather than
/// answering — and a caller deserves a refusal it can branch on.
#[test]
fn a_purse_withdraws_a_payment_and_refuses_more_than_it_holds() {
    with_big_stack(async {
        let rm = play(&[r#"
new kitCh in {
  @ERTP!("makeIssuerKit", *kitCh) |
  for (@(brand, mint, issuer) <- kitCh) {
    @"kit"!((brand, mint, issuer)) |
    new amCh in {
      @issuer!("getAmountMath", *amCh) |
      for (@(true, am) <- amCh) {
        new pc in {
          @issuer!("makeEmptyPurse", *pc) |
          for (@(true, purse) <- pc) {
            // Fund the purse with a minted 10.
            new mc in {
              @am!("make", brand, 10, *mc) |
              for (@(true, ten) <- mc) {
                new mp in {
                  @mint!("mintPayment", ten, *mp) |
                  for (@(true, minted) <- mp) {
                    new fd in {
                      @purse!("deposit", minted, *fd) |
                      for (@_ <- fd) {
                        // Withdraw 4 of it.
                        new wc in {
                          @am!("make", brand, 4, *wc) |
                          for (@(true, four) <- wc) {
                            new wp in {
                              @purse!("withdraw", four, *wp) |
                              for (@rw <- wp) {
                                @"withdrawn"!(rw) |
                                match rw {
                                  (true, payment) => {
                                    // **Read the payment's brand and amount, then the purse's balance,
                                    // then put the payment back — in that order.** Every read here is
                                    // a read of value that is about to move, so running any of them
                                    // concurrently with the redeposit would observe the *end* state
                                    // and pass for the wrong reason.
                                    new abCh in {
                                      @payment!("getAllegedBrand", *abCh) |
                                      for (@r <- abCh) {
                                        @"withdrawn-brand"!(r) |
                                        new aoCh in {
                                          @issuer!("getAmountOf", payment, *aoCh) |
                                          for (@r2 <- aoCh) {
                                            @"withdrawn-amount"!(r2) |
                                            new bc in {
                                              @purse!("getCurrentAmount", *bc) |
                                              for (@b <- bc) {
                                                @"balance-after-withdraw"!(b) |
                                                // **And the payment is live**: a withdrawn payment
                                                // is an ordinary payment, so the purse takes it back.
                                                new rd in {
                                                  @purse!("deposit", payment, *rd) |
                                                  for (@r3 <- rd) { @"redeposited"!(r3) }
                                                }
                                              }
                                            }
                                          }
                                        }
                                      }
                                    }
                                  }
                                  _ => { Nil }
                                }
                              }
                            }
                          }
                        } |
                        // More than the purse holds, and each way of asking for it.
                        new oc in {
                          @am!("make", brand, 11, *oc) |
                          for (@(true, eleven) <- oc) {
                            new op in {
                              @purse!("withdraw", eleven, *op) |
                              for (@r <- op) { @"over-withdraw"!(r) }
                            }
                          }
                        } |
                        new np in {
                          @am!("make", brand, -1, *np) |
                          for (@r <- np) { @"negative-amount"!(r) }
                        }
                      }
                    }
                  }
                }
              }
            }
          }
        }
      }
    }
  }
}
"#])
        .await;

        let (brand, _, _) = kit(&rm, "kit").await;
        // The withdrawal answered a **payment** — a capability, not a number — and the payment is
        // what the brand and amount reads below go through.
        assert_capability(&value(&rm, "withdrawn").await, "withdraw's payment");
        assert_eq!(value(&rm, "withdrawn-brand").await, brand);
        assert_eq!(answered_number(&rm, "withdrawn-amount").await, 4);
        assert_eq!(
            answered_number(&rm, "balance-after-withdraw").await,
            6,
            "the purse must have been debited by the withdrawal"
        );
        assert_eq!(
            answered_number(&rm, "redeposited").await,
            10,
            "**a withdrawn payment is an ordinary payment**: the purse must take it back, which is \
             what makes `withdraw` a transfer rather than a sink"
        );
        assert_eq!(
            refused(&rm, "over-withdraw").await,
            "insufficient funds",
            "the ledger refuses more than the purse holds, and the purse reports it"
        );
        assert_eq!(
            refused(&rm, "negative-amount").await,
            "an amount is not negative",
            "a negative amount must be refused by `amountMath`, never passed to the ledger, whose \
             own parser fails the deploy instead of answering"
        );
    });
}

/// **W2.4: the same contract, reached the way a consumer reaches it.** On a chain that ran the
/// genesis ceremony, `lookup!(\`rho:rchain:ertp\`, *ch)` must resolve to the ERTP contract and it
/// must behave — so this test reruns the load-bearing clause through the *shorthand*.
///
/// **Why one script and not all six.** The blessing copies one registry entry onto a name; it cannot
/// change the value. That the copied value *is* this contract's is pinned mechanically
/// (`standard_deploys::tests::aliased_contract_uris_are_pinned` asserts the `rho:id` the key
/// derives), and the contract's semantics are W2.2's, so what remains to prove here is the one thing
/// neither of those can: that a fresh chain seeds the alias and that the value behind it answers a
/// real multi-step call. The acceptance clause is the script that exercises the most of the contract
/// per unit of ceremony.
///
/// **Two gates because they fail differently**: W2.2 fails when the contract is wrong, and this one
/// fails when the *blessing* is wrong — and the blessing's failure mode is the one this repository
/// keeps meeting: a deploy that reports success, registers nothing, and leaves `lookup!` answering
/// `Nil` for ever, which is silent.
#[test]
fn a_fresh_chain_serves_ertp_through_the_shorthand_and_the_brand_check_still_holds() {
    with_big_stack(async {
        let rm = play_blessed(&[r#"
new kitA, kitB in {
  @ERTP!("makeIssuerKit", *kitA) |
  @ERTP!("makeIssuerKit", *kitB) |
  for (@(brandA, mintA, issuerA) <- kitA & @(brandB, mintB, issuerB) <- kitB) {
    @"kitA"!((brandA, mintA, issuerA)) |
    new amCh in {
      @issuerA!("getAmountMath", *amCh) |
      for (@(true, am) <- amCh) {
        new mc in {
          @am!("make", brandA, 10, *mc) |
          for (@(true, ten) <- mc) {
            new mp in {
              @mintA!("mintPayment", ten, *mp) |
              for (@(true, paymentA) <- mp) {
                @"payment"!(paymentA) |
                new pbc in {
                  @issuerB!("makeEmptyPurse", *pbc) |
                  for (@(true, purseB) <- pbc) {
                    new d1 in {
                      @purseB!("deposit", paymentA, *d1) |
                      for (@r1 <- d1) {
                        @"b-deposit-a"!(r1) |
                        new pac in {
                          @issuerA!("makeEmptyPurse", *pac) |
                          for (@(true, purseA) <- pac) {
                            new d2 in {
                              @purseA!("deposit", paymentA, *d2) |
                              for (@r2 <- d2) { @"a-deposit-a"!(r2) }
                            }
                          }
                        }
                      }
                    }
                  }
                }
              }
            }
          }
        }
      }
    }
  }
}
"#])
        .await;

        // The kit arrived whole through the shorthand — a 3-tuple of three distinct names.
        let (brand_a, mint_a, issuer_a) = kit(&rm, "kitA").await;
        assert_ne!(brand_a, mint_a);
        assert_ne!(brand_a, issuer_a);
        assert!(
            mint_a != issuer_a,
            "the blessed contract must be the kit-making contract"
        );
        assert_capability(&one(&rm, "payment").await, "the minted payment");
        assert_eq!(
            refused(&rm, "b-deposit-a").await,
            "no such payment",
            "the structural refusal must hold through the alias tier too"
        );
        assert_eq!(
            answered_number(&rm, "a-deposit-a").await,
            10,
            "**and the refused payment must still be live** — the acceptance clause, on a real chain"
        );
    });
}

// =================================================================================================
// REV: a standard brand whose issuer is native (W2.5)
// =================================================================================================

/// The key the REV drivers are signed by. Its REV address is the vault that funds them, so "who is
/// asking" (`revFund` spends the *caller's* vault) and "what the contract is" stay separable.
const REV_SEED: u8 = 22;

/// A payee address for a redemption. Any address string works: the vault map is keyed by the string,
/// and a redemption is a *payout*, not a proof of ownership.
const PAYEE: &str = "1111XuaDWqJtFmeR132nX6xY6rfMQrgNDjkmizUwDMRZzkvKmatY1";

/// The REV drivers' key, as a funded vault — what a chain must have seeded for them to fund from.
fn rev_deployer_vault() -> Vault {
    let sk = PrivateKey::new(vec![REV_SEED; 32]);
    let pk = Secp256k1
        .to_public(&sk)
        .expect("a fixed 32-byte scalar is a valid secp256k1 key");
    Vault {
        rev_address: rchain_rholang::util::rev_address::RevAddress::from_public_key(&pk)
            .expect("the test key is a valid REV address"),
        initial_balance: NonNegI64::try_from(100).expect("a test balance"),
    }
}

/// Play the ERTP install deploy, then each REV driver (signed by [`REV_SEED`]) in order, against a
/// chain whose vault list is given. **One genesis for all of them**: the drivers are deploys on one
/// chain, so a later one sees what an earlier one did.
///
/// **These drivers cannot fund.** `compute_genesis` seeds the vault list *after* the deploy loop (it
/// is there for the next block's pre-charge), so a genesis deploy finds every vault empty — measured,
/// as the first version of the round-trip test failing with "transfer: insufficient balance". A
/// driver that spends from a vault therefore runs in a **block** ([`play_rev_block`]), which is what
/// it is on a real chain.
async fn play_rev(bodies: &[String], vaults: &[Vault]) -> (RuntimeManager, Vec<Option<String>>) {
    let mut terms = vec![deploy_signed_by(ERTP_RHO, ERTP_SEED)];
    terms.extend(bodies.iter().map(|b| driver_by(&ertp_uri(), b, REV_SEED)));
    let (rm, _, verdicts) = play_and_report(&terms, vaults).await;
    (rm, verdicts)
}

/// **The REV drivers that move REV**: the ERTP install and a funded vault through `compute_genesis`
/// (which seeds vaults at the *end* of the ceremony), then the drivers as the deploys of a **block**.
/// Returns the manager at that block's post-state, so the tags can be read.
///
/// The vault's owner is the deployer, so the funding deploy's own phlo charge lands on the same
/// account — which is why the assertions on the funder's balance are a *bound* while the reserve's
/// and the payee's are exact: those two are moved only by `revFund`/`revRedeem`, and phlo never
/// touches them.
async fn play_rev_block(bodies: &[String]) -> (RuntimeManager, Vec<Option<String>>) {
    let (rm, verdicts, _costs) = play_rev_block_with_costs(bodies).await;
    (rm, verdicts)
}

async fn play_rev_block_with_costs(
    bodies: &[String],
) -> (RuntimeManager, Vec<Option<String>>, Vec<i64>) {
    let (rm, genesis_post, verdicts) = play_and_report(
        &[deploy_signed_by(ERTP_RHO, ERTP_SEED)],
        &[rev_deployer_vault()],
    )
    .await;
    for (i, verdict) in verdicts.iter().enumerate() {
        assert!(verdict.is_none(), "genesis deploy #{i} failed: {verdict:?}");
    }
    let deploys: Vec<SignedDeployData> = bodies
        .iter()
        .map(|b| {
            let term = format!(
                r#"new rl(`rho:registry:lookup`), ch in {{
                     rl!(`{uri}`, *ch) |
                     for (@(_, ERTP) <- ch) {{
                       {b}
                     }}
                   }}"#,
                uri = ertp_uri(),
            );
            // Free: the funder *is* the deployer, and a fee would move the same vault this flow is
            // measuring.
            deploy_signed_by_at(&term, REV_SEED, 0)
        })
        .collect();
    let (post, results, _system) = rm
        .compute_state(
            &genesis_post,
            &deploys,
            &[],
            &fixed_rand(),
            BlockData::empty(),
            &common::fringe_state(1),
        )
        .await
        .expect("compute_state");
    rm.runtime()
        .reset(post)
        .await
        .expect("the block's post-state is readable");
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
    let costs = results.iter().map(|r| r.eval_result.cost.value).collect();
    (rm, verdicts, costs)
}

/// The vault balance at the REV reserve, read the way the node reads it.
async fn reserve_balance(rm: &RuntimeManager) -> i64 {
    vault_balance(rm, &rchain_rholang::system_processes::rev_reserve()).await
}

/// A vault balance at an address, read directly.
async fn vault_balance(rm: &RuntimeManager, address: &str) -> i64 {
    let native = rchain_rholang::native_state::NativeSystemState::new(rm.runtime().native_store());
    i64::from(
        native
            .vault_balance(address)
            .await
            .expect("a vault balance is readable")
            .unwrap_or_else(NonNegI64::zero),
    )
}

/// **REV is a standard brand with no mint arm, and the mint cannot be forged from Rholang.**
///
/// `getRevIssuer` replies a **2-tuple** — `(brand, issuer)`, not the kit's three — so the absence of
/// a mint is visible in the reply's *shape*: a caller that destructures a kit finds no third slot,
/// and a `match` on three elements can never fire. The issuer has no `mintPayment` arm either, which
/// is the same fact one level in.
///
/// The reserve capability is minted into the ERTP contract's private scope at genesis and is never
/// replied on any public channel. The mint path is absent structurally: the reply has no mint slot,
/// and the issuer has no `mintPayment` arm. The REV lifecycle itself is Rholang state; only reserve
/// settlement crosses the native boundary.
#[test]
fn rev_is_a_standard_brand_whose_mint_cannot_be_forged() {
    with_big_stack(async {
        let (rm, verdicts) = play_rev(
            &[r#"
new Ledger(`rho:rchain:ertp:ledger`), deployerId(`rho:rchain:deployerId`), rch in {
  @ERTP!("getRevIssuer", *rch) |
  for (@r <- rch) {
    // The reply's own shape is the first assertion.
    @"rev-reply"!(r) |
    match r {
      (revBrand, issuer) => {
        new bc, mch in {
          @issuer!("getBrand", *bc) |
          for (@b <- bc) { @"rev-issuer-brand"!(b) } |
          // There is no mint arm: this send is never answered.
          @issuer!("mintPayment", (revBrand, 1), *mch) |
          @"rev-mint-probe-sent"!(true) |
          for (@_ <- mch) { @"rev-issuer-answered-mint"!(true) }
        }
      }
      _ => { Nil }
    }
  }
}
"#
            .to_string()],
            &[],
        )
        .await;
        for (i, verdict) in verdicts.iter().enumerate() {
            assert!(verdict.is_none(), "deploy #{i} failed: {verdict:?}");
        }

        let reply = one(&rm, "rev-reply").await;
        let parts = RhoTupleN::unapply(&reply).expect("`getRevIssuer` must reply a tuple");
        assert_eq!(
            parts.len(),
            2,
            "**REV is a 2-tuple: a brand and an issuer, with no mint** — a kit is three"
        );
        assert_capability(&parts[1], "the REV issuer");
        assert_eq!(
            value(&rm, "rev-issuer-brand").await,
            parts[0].clone(),
            "the issuer must know the brand it was built for"
        );
        assert!(
            boolean(&rm, "rev-mint-probe-sent").await,
            "the probe must have run, or the absence below proves nothing"
        );
        assert!(
            read(&rm, "rev-issuer-answered-mint").await.is_empty(),
            "the REV issuer must have no mint arm at all"
        );
    });
}

/// Chosen compatibility behaviour: a payment's `getLedgerToken` returns the Rholang payment
/// object itself (callable as a payment), not a pre-#758 native holding token.
#[test]
fn get_ledger_token_is_the_callable_payment_object() {
    with_big_stack(async {
        let script = r#"new kitCh in {
          @ERTP!("makeIssuerKit", "TOKEN", "nat", *kitCh) |
          for (@(brand, mint, issuer) <- kitCh) {
            new amCh in {
              @issuer!("getAmountMath", *amCh) |
              for (@(true, am) <- amCh) {
                new aCh in {
                  @am!("make", brand, 1, *aCh) |
                  for (@(true, amount) <- aCh) {
                    new mCh in {
                      @mint!("mintPayment", amount, *mCh) |
                      for (@(true, pay) <- mCh) {
                        new tCh in {
                          @pay!("getLedgerToken", *tCh) |
                          for (@(true, token) <- tCh) {
                            new lCh in {
                              @issuer!("isLive", token, *lCh) |
                              for (@r <- lCh) { @"ledger-token-live"!(r) }
                            }
                          }
                        }
                      }
                    }
                  }
                }
              }
            }
          }
        }"#;
        let rm = play_blessed(&[script]).await;
        let (ok, live) = pair(&rm, "ledger-token-live").await;
        assert!(ok, "the payment-object token must answer isLive");
        assert!(RhoBoolean::unapply(&live).unwrap_or(false));
    });
}

/// Chosen compatibility behaviour: invalid REV funding and redemption amounts are ordinary ERTP
/// refusals, not deploy errors.
#[test]
fn invalid_rev_amounts_are_normal_refusals() {
    with_big_stack(async {
        let driver = format!(
            r#"
new deployerId(`rho:rchain:deployerId`), rch, pc, fNeg, fBad, rNeg in {{
  @ERTP!("getRevIssuer", *rch) |
  for (@(_revBrand, issuer) <- rch) {{
    @issuer!("makeEmptyPurse", *pc) |
    for (@(true, purse) <- pc) {{
      @purse!("revFund", *deployerId, -1, *fNeg) |
      for (@r <- fNeg) {{ @"rev-fund-negative"!(r) }} |
      @purse!("revFund", *deployerId, "bad", *fBad) |
      for (@r <- fBad) {{ @"rev-fund-nonint"!(r) }} |
      @purse!("revRedeem", -1, "{payee}", *rNeg) |
      for (@r <- rNeg) {{ @"rev-redeem-negative"!(r) }}
    }}
  }}
}}
"#,
            payee = PAYEE
        );
        let (rm, verdicts) = play_rev_block(&[driver]).await;
        for (i, verdict) in verdicts.iter().enumerate() {
            assert!(verdict.is_none(), "deploy #{i} failed: {verdict:?}");
        }
        assert_eq!(
            refused(&rm, "rev-fund-negative").await,
            "an amount is not negative"
        );
        assert_eq!(
            refused(&rm, "rev-fund-nonint").await,
            "an amount's value is an Int"
        );
        assert_eq!(
            refused(&rm, "rev-redeem-negative").await,
            "an amount is not negative"
        );
    });
}

#[test]
fn rev_is_funded_from_a_vault_and_redeemed_back_to_one() {
    with_big_stack(async {
        let driver = format!(
            r#"
new Ledger(`rho:rchain:ertp:ledger`), deployerId(`rho:rchain:deployerId`), rch in {{
  @ERTP!("getRevIssuer", *rch) |
  for (@(revBrand, issuer) <- rch) {{
    new pc in {{
      @issuer!("makeEmptyPurse", *pc) |
      for (@(true, purse) <- pc) {{
        new cc in {{
          @purse!("getCurrentAmount", *cc) |
          for (@b <- cc) {{ @"rev-empty"!(b) }}
        }} |
        new fc in {{
          @purse!("revFund", *deployerId, 10, *fc) |
          for (@f <- fc) {{
            @"rev-funded"!(f) |
            new bc in {{
              @purse!("getCurrentAmount", *bc) |
              for (@b2 <- bc) {{ @"rev-balance"!(b2) }} |
              new rc in {{
                @purse!("revRedeem", 4, "{payee}", *rc) |
                for (@rd <- rc) {{
                  @"rev-redeemed"!(rd) |
                  new wc in {{
                    @purse!("withdraw", (revBrand, 2), *wc) |
                    for (@w <- wc) {{
                      @"rev-withdrawn"!(w) |
                      new ac in {{
                        @purse!("getCurrentAmount", *ac) |
                        for (@b3 <- ac) {{ @"rev-after"!(b3) }}
                      }}
                    }}
                  }}
                }}
              }}
            }}
          }}
        }}
      }}
    }}
  }}
}}
"#,
            payee = PAYEE,
        );
        let (rm, verdicts) = play_rev_block(&[driver]).await;
        for (i, verdict) in verdicts.iter().enumerate() {
            assert!(verdict.is_none(), "deploy #{i} failed: {verdict:?}");
        }

        assert_eq!(answered_number(&rm, "rev-empty").await, 0);
        assert_eq!(answered_number(&rm, "rev-funded").await, 10);
        assert_eq!(answered_number(&rm, "rev-balance").await, 10);
        assert_eq!(
            answered_number(&rm, "rev-redeemed").await,
            6,
            "redeeming 4 of 10 must leave 6"
        );
        // A REV purse's own `withdraw` works — it is the ledger's REV path, not the absent
        // authority — so a REV purse is not a roach motel.
        assert_capability(
            &value(&rm, "rev-withdrawn").await,
            "the withdrawn REV payment",
        );
        assert_eq!(answered_number(&rm, "rev-after").await, 4);

        // **The vault layer, read directly.** This is the identity that "backed" means.
        assert_eq!(
            vault_balance(&rm, &rev_deployer_vault().rev_address.to_base58()).await,
            90,
            "`revFund` must spend the caller's *own* vault"
        );
        assert_eq!(
            vault_balance(&rm, PAYEE).await,
            4,
            "`revRedeem` must pay the named address out of the reserve"
        );
        assert_eq!(
            reserve_balance(&rm).await,
            6,
            "the reserve must hold exactly what the holdings claim: 10 in, 4 out"
        );
    });
}

/// **The reserve cannot be spent by a deploy — measured, not asserted.**
///
/// The reserve is the REV address of an unforgeable name nobody can construct, so the vault
/// authority map has no entry for it and never can: `unforgeableAuthKey` requires *presenting* the
/// name. A `findOrCreate` over the reserve address is therefore a handle that can read and cannot
/// move — and this is the escrow's falsifier, because if a handle were enough to spend, the reserve
/// would be a donation to whoever asked first.
///
/// **The reserve is read natively here, not through the handle.** The handle's own `balance` arm is
/// unreachable in this port (AUDIT C219: a minted channel keeps one continuation, so
/// `install_vault_handle`'s second install replaces the first) — a defect this unit found and
/// registered rather than worked around. What the test therefore asserts is the *refusal* the
/// transfer arm reports and the vault state either side of it, which is the claim that matters:
/// a handle with no authority cannot move a lamport out of the reserve.
#[test]
fn a_vault_handle_over_the_reserve_cannot_move_anything() {
    with_big_stack(async {
        let fund = r#"
new Ledger(`rho:rchain:ertp:ledger`), deployerId(`rho:rchain:deployerId`), rch, fc in {
  @ERTP!("getRevIssuer", *rch) |
  for (@(revBrand, issuer) <- rch) {
    new pc in {
      @issuer!("makeEmptyPurse", *pc) |
      for (@(true, purse) <- pc) {
        @purse!("revFund", *deployerId, 10, *fc)
      }
    }
  }
}
"#
        .to_string();

        // The handle, and a transfer authorised by a name the caller *does* hold — a fresh one,
        // which resolves to no vault at all.
        let attempt = format!(
            r#"
new rv(`rho:rchain:revVault`), hch, tch, thief in {{
  rv!("findOrCreate", "{reserve}", *hch) |
  for (@fr <- hch) {{
    @"reserve-findOrCreate"!(fr) |
    match fr {{
      (true, *handle) => {{
        handle!("transfer", "{payee}", 10, *thief, *tch) |
        for (@t <- tch) {{ @"reserve-transfer"!(t) }}
      }}
      _ => {{ Nil }}
    }}
  }}
}}
"#,
            reserve = rchain_rholang::system_processes::rev_reserve(),
            payee = PAYEE,
        );

        let (rm, verdicts) = play_rev_block(&[fund, attempt]).await;
        for (i, verdict) in verdicts.iter().enumerate() {
            assert!(verdict.is_none(), "deploy #{i} failed: {verdict:?}");
        }
        assert_eq!(
            reserve_balance(&rm).await,
            10,
            "the funding must have landed"
        );

        // The handle exists and is addressable: `findOrCreate` replied **a name** — minted
        // natively, so an unforgeable name rather than the bundle an interpreted handle would be.
        let handle = value(&rm, "reserve-findOrCreate").await;
        assert!(
            RhoName::unapply(&handle).is_some(),
            "`findOrCreate` must reply a minted handle: {handle:?}"
        );
        // **The refusal is the evidence that the handler ran.** A silent send would leave the same
        // balance, so the reply is what separates "refused" from "reached nothing".
        assert_eq!(
            refused(&rm, "reserve-transfer").await,
            "Invalid AuthKey",
            "a handle over the reserve has no authority to spend from it"
        );
        assert_eq!(
            reserve_balance(&rm).await,
            10,
            "the reserve is unchanged: no deploy can authorize a name-derived vault it does not \
             hold the name of"
        );
        assert_eq!(vault_balance(&rm, PAYEE).await, 0, "nothing was paid out");
    });
}

/// **`revVault.deposit` stays refused, with its message unchanged.**
///
/// REV reaches ERTP through a *new* path (`revFund`/`revRedeem`/`revWithdraw`), so the old one must
/// be exactly as it was: an unauthenticated mint by another name is still an unauthenticated mint.
#[test]
fn rev_vault_deposit_is_still_refused_with_the_same_message() {
    with_big_stack(async {
        let (_rm, verdicts) = play_rev(
            &[
                r#"new rv(`rho:rchain:revVault`), ret in { rv!("deposit", 1000, *ret) }"#
                    .to_string(),
            ],
            &[],
        )
        .await;
        let error = verdicts[1]
            .as_ref()
            .unwrap_or_else(|| panic!("`revVault!(\"deposit\", …)` must still be refused"));
        assert!(
            error.contains("revVault: deposit is not callable"),
            "the refusal's message is part of the contract: {error}"
        );
    });
}

/// **The Agoric-shaped kit forms and the additive accessors** (issue #735): an alleged name and an
/// asset kind are recorded on the issuer, the mint knows its issuer, the purse knows its brand, and
/// the deposit facet answers `receive` as well as `deposit`.
#[test]
fn a_named_kit_answers_its_name_kind_issuer_brand_and_receive_facet() {
    with_big_stack(async {
        let rm = play(&[r#"
new kitCh in {
  @ERTP!("makeIssuerKit", "BUCKS", "nat", *kitCh) |
  for (@(brand, mint, issuer) <- kitCh) {
    @"kit"!((brand, mint, issuer)) |
    new nameCh, kindCh, issuerCh in {
      @issuer!("getAllegedName", *nameCh) |
      for (@r <- nameCh) { @"name"!(r) } |
      @issuer!("getAssetKind", *kindCh) |
      for (@r <- kindCh) { @"kind"!(r) } |
      @mint!("getIssuer", *issuerCh) |
      for (@r <- issuerCh) { @"mint-issuer"!(r) }
    } |
    new amCh in {
      @issuer!("getAmountMath", *amCh) |
      for (@(true, am) <- amCh) {
        new amtCh, pch in {
          @am!("make", brand, 10, *amtCh) |
          for (@(true, amount) <- amtCh) {
            @mint!("mintPayment", amount, *pch) |
            for (@(true, payment) <- pch) {
              new purseCh in {
                @issuer!("makeEmptyPurse", *purseCh) |
                for (@(true, purse) <- purseCh) {
                  new bc, fc in {
                    @purse!("getAllegedBrand", *bc) |
                    for (@r <- bc) { @"purse-brand"!(r) } |
                    @purse!("getDepositFacet", *fc) |
                    for (@(true, facet) <- fc) {
                      new rc in {
                        @facet!("receive", payment, *rc) |
                        for (@r <- rc) { @"received"!(r) }
                      }
                    }
                  }
                }
              }
            }
          }
        }
      }
    }
  }
}
"#])
        .await;

        let (brand, _, issuer) = kit(&rm, "kit").await;
        assert_eq!(
            value(&rm, "name").await,
            from_expr(Expr::GString("BUCKS".to_string()))
        );
        assert_eq!(
            value(&rm, "kind").await,
            from_expr(Expr::GString("nat".to_string()))
        );
        assert_eq!(
            value(&rm, "mint-issuer").await,
            issuer,
            "the mint must answer the issuer it was built with"
        );
        assert_eq!(
            value(&rm, "purse-brand").await,
            brand,
            "the purse must answer the kit's brand"
        );
        assert_eq!(
            answered_number(&rm, "received").await,
            10,
            "the deposit facet's `receive` must credit the purse like `deposit`"
        );
    });
}

/// **An unsupported asset kind is a named refusal**, not a silent nat kit: `copySet` and every
/// other spelling Agoric has are refused before a ledger write or a name is drawn.
#[test]
fn an_unsupported_asset_kind_is_refused_by_name() {
    with_big_stack(async {
        let rm = play(&[r#"
new ch in {
  @ERTP!("makeIssuerKit", "TICKETS", "copySet", *ch) |
  for (@r <- ch) { @"kind-refused"!(r) }
}
"#])
        .await;
        let reason = refused(&rm, "kind-refused").await;
        assert!(
            reason.contains("unsupported asset kind"),
            "the refusal must name the unsupported kind: {reason}"
        );
    });
}

/// **A set kit's amount algebra is disjoint union**: `add` unions disjoint sets and refuses an
/// overlap, `subtract` is a subset difference, `isGTE` is the subset order, and `min` refuses two
/// incomparable sets instead of inventing an order.
#[test]
fn a_set_kit_adds_disjointly_refuses_an_overlap_and_refuses_an_incomparable_minimum() {
    with_big_stack(async {
        let rm = play(&[r#"
new kitCh in {
  @ERTP!("makeIssuerKit", "TICKETS", "set", *kitCh) |
  for (@(brand, mint, issuer) <- kitCh) {
    @"kit"!((brand, mint, issuer)) |
    new amCh in {
      @issuer!("getAmountMath", *amCh) |
      for (@(true, am) <- amCh) {
        new aCh, bCh in {
          @am!("make", brand, Set("row 1"), *aCh) |
          @am!("make", brand, Set("row 2"), *bCh) |
          for (@(true, a) <- aCh & @(true, b) <- bCh) {
            new addCh, eqCh, subCh, gteCh, minCh, sameCh, overlapCh, sameSubCh in {
              @am!("add", a, b, *addCh) |
              for (@r <- addCh) { @"added"!(r) } |
              @am!("isEqual", a, a, *eqCh) |
              for (@r <- eqCh) { @"equal"!(r) } |
              @am!("subtract", a, b, *subCh) |
              for (@r <- subCh) { @"sub"!(r) } |
              @am!("isGTE", a, b, *gteCh) |
              for (@r <- gteCh) { @"gte"!(r) } |
              @am!("min", a, b, *minCh) |
              for (@r <- minCh) { @"min"!(r) } |
              @am!("make", brand, Set("row 1"), *sameCh) |
              for (@(true, same) <- sameCh) {
                @am!("add", a, same, *overlapCh) |
                for (@r <- overlapCh) { @"overlap-add"!(r) } |
                @am!("subtract", a, same, *sameSubCh) |
                for (@r <- sameSubCh) { @"self-sub"!(r) }
              }
            }
          }
        }
      }
    }
  }
}
"#])
        .await;

        let (brand, _, _) = kit(&rm, "kit").await;
        let (added_brand, added) = answered_set(&rm, "added").await;
        assert_eq!(added_brand, brand);
        assert_eq!(added, vec!["row 1".to_string(), "row 2".to_string()]);
        assert!(answered_boolean(&rm, "equal").await);
        let sub_reason = refused(&rm, "sub").await;
        assert!(
            sub_reason.contains("not present"),
            "subtracting a non-subset must name the missing elements: {sub_reason}"
        );
        assert!(!answered_boolean(&rm, "gte").await);
        let min_reason = refused(&rm, "min").await;
        assert_eq!(min_reason, "the amounts are incomparable");
        let overlap_reason = refused(&rm, "overlap-add").await;
        assert_eq!(
            overlap_reason, "the sets overlap: adding set amounts is a disjoint union",
            "an overlapping set add is a refusal, not an idempotent union"
        );
        let (_, self_sub) = answered_set(&rm, "self-sub").await;
        assert!(self_sub.is_empty(), "a set minus itself is the empty set");
    });
}

/// **A set issuer refuses to issue an element it already issued.** The well-behaved
/// set issuer is a bag with counts at most one: issuing `{a, b}` after `{a}` is refused at mint,
/// and the first payment stays live. The deposit-time overlap refusal remains as a defensive
/// interface check.
#[test]
fn a_set_mint_refuses_an_already_issued_element() {
    with_big_stack(async {
        let rm = play_blessed(&[r#"
new kitCh in {
  @ERTP!("makeIssuerKit", "TICKETS", "set", *kitCh) |
  for (@(brand, mint, issuer) <- kitCh) {
    new amCh in {
      @issuer!("getAmountMath", *amCh) |
      for (@(true, am) <- amCh) {
        new aCh, bCh in {
          @am!("make", brand, Set("row 1"), *aCh) |
          @am!("make", brand, Set("row 1", "row 2"), *bCh) |
          for (@(true, amountA) <- aCh & @(true, amountB) <- bCh) {
            new m1 in {
              @mint!("mintPayment", amountA, *m1) |
              for (@(true, payA) <- m1) {
                new lch in {
                  @issuer!("isLive", payA, *lch) |
                  for (@lr <- lch) {
                    @"first-live"!(lr) |
                    new m2 in {
                      @mint!("mintPayment", amountB, *m2) |
                      for (@r2 <- m2) { @"second"!(r2) }
                    }
                  }
                }
              }
            }
          }
        }
      }
    }
  }
}"#])
        .await;
        assert_eq!(
            refused(&rm, "second").await,
            "the sets overlap: adding set amounts is a disjoint union"
        );
        assert!(answered_boolean(&rm, "first-live").await);
    });
}

#[test]
fn a_set_purse_deposits_withdraws_and_reports_a_consumed_payment() {
    with_big_stack(async {
        let rm = play(&[r#"
new kitCh in {
  @ERTP!("makeIssuerKit", "TICKETS", "set", *kitCh) |
  for (@(brand, mint, issuer) <- kitCh) {
    @"kit"!((brand, mint, issuer)) |
    new amCh in {
      @issuer!("getAmountMath", *amCh) |
      for (@(true, am) <- amCh) {
        new aCh in {
          @am!("make", brand, Set("row 1", "row 2"), *aCh) |
          for (@(true, amount) <- aCh) {
            new pch in {
              @mint!("mintPayment", amount, *pch) |
              for (@(true, payment) <- pch) {
                new purseCh in {
                  @issuer!("makeEmptyPurse", *purseCh) |
                  for (@(true, purse) <- purseCh) {
                    new dc in {
                      @purse!("deposit", payment, *dc) |
                      for (@dr <- dc) {
                        @"deposited"!(dr) |
                        new lc in {
                          @issuer!("isLive", payment, *lc) |
                          for (@lr <- lc) {
                            @"after-deposit-live"!(lr) |
                            new wCh in {
                              @purse!("withdraw", (brand, Set("row 1")), *wCh) |
                              for (@wr <- wCh) {
                                match wr {
                                  (true, p2) => {
                                    new ac in {
                                      @issuer!("getAmountOf", p2, *ac) |
                                      for (@ar <- ac) {
                                        @"withdrawn"!(ar) |
                                        new l2 in {
                                          @issuer!("isLive", p2, *l2) |
                                          for (@lr2 <- l2) {
                                            @"withdrawn-live"!(lr2) |
                                            new bc in {
                                              @purse!("getCurrentAmount", *bc) |
                                              for (@br <- bc) { @"purse-after"!(br) }
                                            }
                                          }
                                        }
                                      }
                                    }
                                  }
                                  _ => { @"withdrawn"!(wr) }
                                }
                              }
                            }
                          }
                        }
                      }
                    }
                  }
                }
              }
            }
          }
        }
      }
    }
  }
}
"#])
        .await;

        let (brand, _, _) = kit(&rm, "kit").await;
        let (deposited_brand, deposited) = answered_set(&rm, "deposited").await;
        assert_eq!(deposited_brand, brand);
        assert_eq!(deposited, vec!["row 1".to_string(), "row 2".to_string()]);
        assert!(
            !answered_boolean(&rm, "after-deposit-live").await,
            "a deposited payment must not be live"
        );
        let (withdrawn_brand, withdrawn) = answered_set(&rm, "withdrawn").await;
        assert_eq!(withdrawn_brand, brand);
        assert_eq!(withdrawn, vec!["row 1".to_string()]);
        assert!(
            answered_boolean(&rm, "withdrawn-live").await,
            "a freshly withdrawn payment is live"
        );
        let (_, purse_after) = answered_set(&rm, "purse-after").await;
        assert_eq!(purse_after, vec!["row 2".to_string()]);
    });
}

/// **A copyBag kit answers its kind, name and amount math.** The kind is the string
/// `"copyBag"`; the math object is a capability, like the set and nat math objects.
#[test]
fn a_copybag_kit_answers_its_kind_name_and_math() {
    with_big_stack(async {
        let rm = play(&[r#"
new kitCh in {
  @ERTP!("makeIssuerKit", "COFFEE", "copyBag", *kitCh) |
  for (@(brand, mint, issuer) <- kitCh) {
    @"kit"!((brand, mint, issuer)) |
    new kc, nc, ac in {
      @issuer!("getAssetKind", *kc) |
      for (@r <- kc) { @"kind"!(r) } |
      @issuer!("getAllegedName", *nc) |
      for (@r <- nc) { @"name"!(r) } |
      @issuer!("getAmountMath", *ac) |
      for (@r <- ac) { @"math"!(r) }
    }
  }
}
"#])
        .await;

        let (_brand, _mint, _issuer) = kit(&rm, "kit").await;
        let (ok, kind) = pair(&rm, "kind").await;
        assert!(ok, "getAssetKind must answer");
        assert_eq!(RhoString::unapply(&kind), Some("copyBag"));
        let (ok, name) = pair(&rm, "name").await;
        assert!(ok, "getAllegedName must answer");
        assert_eq!(RhoString::unapply(&name), Some("COFFEE"));
        let math = value(&rm, "math").await;
        assert_capability(&math, "a copyBag amount math");
    });
}

/// **A copyBag's amount algebra is the multiset algebra**: counts add (so addition is not
/// idempotent), subtraction requires every count and inverts addition, `isGTE` is the pointwise
/// order, and `min`/`max` refuse two incomparable bags instead of inventing an order. These are
/// the translated `amountProperties.test.js` identities — the test file exercises copyBag only,
/// and our map representation is a translation of its `[label, count]` pairs.
#[test]
fn a_copybag_kit_adds_counts_subtracts_and_refuses_an_incomparable_minimum() {
    with_big_stack(async {
        let rm = play(&[r#"
new kitCh in {
  @ERTP!("makeIssuerKit", "COFFEE", "copyBag", *kitCh) |
  for (@(brand, mint, issuer) <- kitCh) {
    @"kit"!((brand, mint, issuer)) |
    new amCh in {
      @issuer!("getAmountMath", *amCh) |
      for (@(true, am) <- amCh) {
        new aCh, bCh, cCh in {
          @am!("make", brand, {"milk": 2, "sugar": 1}, *aCh) |
          @am!("make", brand, {"milk": 1}, *bCh) |
          @am!("make", brand, {"tea": 1}, *cCh) |
          for (@(true, a) <- aCh & @(true, b) <- bCh & @(true, c) <- cCh) {
            new sumCh, eqCh, neqCh, gteCh, lteCh, minCh, maxCh, incompCh, badCh, dblCh in {
              @am!("add", a, b, *sumCh) |
              for (@sum <- sumCh) {
                @"added"!(sum) |
                match sum {
                  (true, s) => {
                    new invCh in {
                      @am!("subtract", s, b, *invCh) |
                      for (@r <- invCh) { @"inverse"!(r) }
                    }
                  }
                }
              } |
              @am!("isEqual", a, a, *eqCh) |
              for (@r <- eqCh) { @"equal"!(r) } |
              @am!("isEqual", a, b, *neqCh) |
              for (@r <- neqCh) { @"not-equal"!(r) } |
              @am!("isGTE", (brand, {"milk": 3, "sugar": 1}), b, *gteCh) |
              for (@r <- gteCh) { @"gte"!(r) } |
              @am!("isGTE", b, (brand, {"milk": 3, "sugar": 1}), *lteCh) |
              for (@r <- lteCh) { @"lte"!(r) } |
              @am!("min", a, (brand, {"milk": 3, "sugar": 1}), *minCh) |
              for (@r <- minCh) { @"min"!(r) } |
              @am!("max", a, (brand, {"milk": 3, "sugar": 1}), *maxCh) |
              for (@r <- maxCh) { @"max"!(r) } |
              @am!("min", a, c, *incompCh) |
              for (@r <- incompCh) { @"incomparable"!(r) } |
              @am!("subtract", b, a, *badCh) |
              for (@r <- badCh) { @"bad-sub"!(r) } |
              @am!("add", a, a, *dblCh) |
              for (@r <- dblCh) { @"double"!(r) }
            }
          }
        }
      }
    }
  }
}
"#])
        .await;

        let (brand, _, _) = kit(&rm, "kit").await;
        let (added_brand, added) = answered_bag(&rm, "added").await;
        assert_eq!(added_brand, brand);
        assert_eq!(
            added,
            [("milk".to_string(), 3), ("sugar".to_string(), 1)]
                .into_iter()
                .collect()
        );
        let (inverse_brand, inverse) = answered_bag(&rm, "inverse").await;
        assert_eq!(inverse_brand, brand);
        assert_eq!(
            inverse,
            [("milk".to_string(), 2), ("sugar".to_string(), 1)]
                .into_iter()
                .collect(),
            "(x + y) - y = x for a copyBag"
        );
        assert!(answered_boolean(&rm, "equal").await);
        assert!(!answered_boolean(&rm, "not-equal").await);
        assert!(answered_boolean(&rm, "gte").await);
        assert!(!answered_boolean(&rm, "lte").await);
        let (min_brand, minimum) = answered_bag(&rm, "min").await;
        assert_eq!(min_brand, brand);
        assert_eq!(
            minimum,
            [("milk".to_string(), 2), ("sugar".to_string(), 1)]
                .into_iter()
                .collect()
        );
        let (max_brand, maximum) = answered_bag(&rm, "max").await;
        assert_eq!(max_brand, brand);
        assert_eq!(
            maximum,
            [("milk".to_string(), 3), ("sugar".to_string(), 1)]
                .into_iter()
                .collect()
        );
        assert_eq!(
            refused(&rm, "incomparable").await,
            "the amounts are incomparable"
        );
        assert!(
            refused(&rm, "bad-sub")
                .await
                .contains("copies that are not present"),
            "subtracting a count the bag does not hold must name it"
        );
        let (_, doubled) = answered_bag(&rm, "double").await;
        assert_eq!(
            doubled,
            [("milk".to_string(), 4), ("sugar".to_string(), 2)]
                .into_iter()
                .collect(),
            "copyBag addition adds multiplicities; it is not idempotent"
        );
    });
}

/// **A copyBag purse deposits and withdraws counts, and a consumed payment is not live.** The
/// balance is `(brand, map)` — the kind-discoverable shape — and the ledger's liveness bit, not
/// the holder's existence, answers `isLive`.
#[test]
fn a_copybag_purse_deposits_withdraws_and_reports_a_consumed_payment() {
    with_big_stack(async {
        let rm = play(&[r#"
new kitCh in {
  @ERTP!("makeIssuerKit", "COFFEE", "copyBag", *kitCh) |
  for (@(brand, mint, issuer) <- kitCh) {
    @"kit"!((brand, mint, issuer)) |
    new amCh in {
      @issuer!("getAmountMath", *amCh) |
      for (@(true, am) <- amCh) {
        new aCh in {
          @am!("make", brand, {"milk": 2, "sugar": 1}, *aCh) |
          for (@(true, amount) <- aCh) {
            new pch in {
              @mint!("mintPayment", amount, *pch) |
              for (@(true, payment) <- pch) {
                new purseCh in {
                  @issuer!("makeEmptyPurse", *purseCh) |
                  for (@(true, purse) <- purseCh) {
                    new dc in {
                      @purse!("deposit", payment, *dc) |
                      for (@dr <- dc) {
                        @"deposited"!(dr) |
                        new lc in {
                          @issuer!("isLive", payment, *lc) |
                          for (@lr <- lc) {
                            @"after-deposit-live"!(lr) |
                            new wCh in {
                              @purse!("withdraw", (brand, {"milk": 1}), *wCh) |
                              for (@wr <- wCh) {
                                match wr {
                                  (true, p2) => {
                                    new ac in {
                                      @issuer!("getAmountOf", p2, *ac) |
                                      for (@ar <- ac) {
                                        @"withdrawn"!(ar) |
                                        new l2 in {
                                          @issuer!("isLive", p2, *l2) |
                                          for (@lr2 <- l2) {
                                            @"withdrawn-live"!(lr2) |
                                            new bc in {
                                              @purse!("getCurrentAmount", *bc) |
                                              for (@br <- bc) { @"purse-after"!(br) }
                                            }
                                          }
                                        }
                                      }
                                    }
                                  }
                                  _ => { @"withdrawn"!(wr) }
                                }
                              }
                            }
                          }
                        }
                      }
                    }
                  }
                }
              }
            }
          }
        }
      }
    }
  }
}
"#])
        .await;

        let (brand, _, _) = kit(&rm, "kit").await;
        let (deposited_brand, deposited) = answered_bag(&rm, "deposited").await;
        assert_eq!(deposited_brand, brand);
        assert_eq!(
            deposited,
            [("milk".to_string(), 2), ("sugar".to_string(), 1)]
                .into_iter()
                .collect()
        );
        assert!(
            !answered_boolean(&rm, "after-deposit-live").await,
            "a deposited payment must not be live"
        );
        let (withdrawn_brand, withdrawn) = answered_bag(&rm, "withdrawn").await;
        assert_eq!(withdrawn_brand, brand);
        assert_eq!(withdrawn, [("milk".to_string(), 1)].into_iter().collect());
        assert!(
            answered_boolean(&rm, "withdrawn-live").await,
            "a freshly withdrawn payment is live"
        );
        let (_, purse_after) = answered_bag(&rm, "purse-after").await;
        assert_eq!(
            purse_after,
            [("milk".to_string(), 1), ("sugar".to_string(), 1)]
                .into_iter()
                .collect()
        );
    });
}

/// **An issuer can burn a live payment and the ledger stops counting it.** `isLive` is false for an
/// unknown or consumed payment, a wrong expected amount is refused without moving anything, and a
/// second burn is refused.
#[test]
fn an_issuer_burns_a_payment_and_is_live_follows_the_ledger() {
    with_big_stack(async {
        let rm = play(&[r#"
new kitCh in {
  @ERTP!("makeIssuerKit", "kudos", "nat", *kitCh) |
  for (@(brand, mint, issuer) <- kitCh) {
    @"kit"!((brand, mint, issuer)) |
    new amCh in {
      @issuer!("getAmountMath", *amCh) |
      for (@(true, am) <- amCh) {
        new aCh in {
          @am!("make", brand, 5, *aCh) |
          for (@(true, amount) <- aCh) {
            new pch in {
              @mint!("mintPayment", amount, *pch) |
              for (@(true, payment) <- pch) {
                new l1 in {
                  @issuer!("isLive", payment, *l1) |
                  for (@r1 <- l1) {
                    @"live-before"!(r1) |
                    new wrong in {
                      @issuer!("burn", payment, (brand, 4), *wrong) |
                      for (@wr <- wrong) {
                        @"wrong-amount"!(wr) |
                        new burned in {
                          @issuer!("burn", payment, (brand, 5), *burned) |
                          for (@br <- burned) {
                            @"burned"!(br) |
                            new l2 in {
                              @issuer!("isLive", payment, *l2) |
                              for (@r2 <- l2) {
                                @"live-after"!(r2) |
                                new again in {
                                  @issuer!("burn", payment, *again) |
                                  for (@ar <- again) { @"burn-again"!(ar) }
                                }
                              }
                            }
                          }
                        }
                      }
                    }
                  }
                }
              }
            }
          }
        }
      }
    }
  }
}
"#])
        .await;

        let (brand, _, _) = kit(&rm, "kit").await;
        assert!(answered_boolean(&rm, "live-before").await);
        let wrong = refused(&rm, "wrong-amount").await;
        assert!(wrong.contains("expected amount"), "{wrong}");
        let (burned_brand, burned) = answered_amount(&rm, "burned").await;
        assert_eq!(burned_brand, brand);
        assert_eq!(burned, 5);
        assert!(!answered_boolean(&rm, "live-after").await);
        let again = refused(&rm, "burn-again").await;
        assert!(again.contains("already been consumed"), "{again}");
    });
}

// ---------------------------------------------------------------------------
// ERTP conformance corpora (Law 129+). These read the Lean-emitted TSVs and run
// every row through the production contracts. They do not simulate ERTP.
// ---------------------------------------------------------------------------

fn parse_set_encoding(encoded: &str) -> Vec<String> {
    let body = encoded.strip_prefix('S').unwrap_or(encoded);
    if body.is_empty() {
        return Vec::new();
    }
    let mut out: Vec<String> = body
        .split(',')
        .filter(|s| !s.is_empty())
        .map(|s| s.strip_prefix('s').unwrap_or(s).to_string())
        .collect();
    out.sort();
    out
}

fn parse_bag_encoding(encoded: &str) -> std::collections::BTreeMap<String, i64> {
    let body = encoded.strip_prefix('B').unwrap_or(encoded);
    let mut out = std::collections::BTreeMap::new();
    if body.is_empty() {
        return out;
    }
    for item in body.split(',').filter(|s| !s.is_empty()) {
        let (label, count) = item.split_once('=').expect("bag entry label=count");
        out.insert(label.to_string(), count.parse().expect("bag count"));
    }
    out
}

fn rholang_value(kind: &str, encoded: &str) -> String {
    match kind {
        "nat" => encoded.to_string(),
        "set" => {
            let parts = parse_set_encoding(encoded);
            if parts.is_empty() {
                "Set()".to_string()
            } else {
                format!(
                    "Set({})",
                    parts
                        .iter()
                        .map(|p| format!("\"{p}\""))
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            }
        }
        "copyBag" => {
            let bag = parse_bag_encoding(encoded);
            if bag.is_empty() {
                "{}".to_string()
            } else {
                format!(
                    "{{{}}}",
                    bag.iter()
                        .map(|(k, v)| format!("\"{k}\": {v}"))
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            }
        }
        other => panic!("unknown ERTP kind {other}"),
    }
}

enum ExpectedAmount {
    None,
    Nat(i64),
    Set(Vec<String>),
    Bag(std::collections::BTreeMap<String, i64>),
    Bool(bool),
}

fn parse_expected_amount(expect: &str) -> ExpectedAmount {
    if expect == "none" {
        ExpectedAmount::None
    } else if expect == "true" {
        ExpectedAmount::Bool(true)
    } else if expect == "false" {
        ExpectedAmount::Bool(false)
    } else if let Some(rest) = expect.strip_prefix("some:n") {
        ExpectedAmount::Nat(rest.parse().expect("nat expectation"))
    } else if let Some(rest) = expect.strip_prefix("some:S") {
        let mut set = parse_set_encoding(&format!("S{rest}"));
        set.sort();
        ExpectedAmount::Set(set)
    } else if let Some(rest) = expect.strip_prefix("some:B") {
        ExpectedAmount::Bag(parse_bag_encoding(&format!("B{rest}")))
    } else {
        panic!("unrecognised amount expectation {expect}");
    }
}

fn amount_corpus_script(kind: &str, op: &str, a: &str, b: &str) -> String {
    if op == "makeEmpty" {
        return format!(
            r#"new kitCh, amCh, rCh in {{
                 @ERTP!("makeIssuerKit", "CORPUS", "{kind}", *kitCh) |
                 for (@(brand, _mint, issuer) <- kitCh) {{
                   @"brand"!(brand) |
                   @issuer!("getAmountMath", *amCh) |
                   for (@(true, am) <- amCh) {{
                     @am!("makeEmpty", *rCh) |
                     for (@r <- rCh) {{ @"result"!(r) }}
                   }}
                 }}
               }}"#
        );
    }
    let rho_op = if op == "checkedAdd" { "add" } else { op };
    let value_a = rholang_value(kind, a);
    let value_b = rholang_value(kind, b);
    format!(
        r#"new kitCh, amCh, aCh, bCh, rCh in {{
             @ERTP!("makeIssuerKit", "CORPUS", "{kind}", *kitCh) |
             for (@(brand, _mint, issuer) <- kitCh) {{
               @"brand"!(brand) |
               @issuer!("getAmountMath", *amCh) |
               for (@(true, am) <- amCh) {{
                 @am!("make", brand, {value_a}, *aCh) |
                 @am!("make", brand, {value_b}, *bCh) |
                 for (@(true, (ab, av)) <- aCh & @(true, (bb, bv)) <- bCh) {{
                   @am!("{rho_op}", (ab, av), (bb, bv), *rCh) |
                   for (@r <- rCh) {{ @"result"!(r) }}
                 }}
               }}
             }}
           }}"#
    )
}

#[test]
fn lean_ertp_amount_corpus_agrees() {
    with_big_stack(async {
        let corpus = include_str!("../../spec/conformance/ertp.tsv");
        let rows: Vec<&str> = corpus
            .lines()
            .filter(|l| l.starts_with("ertp-amount\t"))
            .collect();
        assert_eq!(
            rows.len(),
            15,
            "the amount corpus is pinned at fifteen rows"
        );
        for row in rows {
            let f: Vec<&str> = row.split('\t').collect();
            assert_eq!(f.len(), 6, "malformed amount corpus row: {row}");
            assert_eq!(f[0], "ertp-amount");
            let (kind, op, a, b, expect) = (f[1], f[2], f[3], f[4], f[5]);
            let script = amount_corpus_script(kind, op, a, b);
            let rm = play_blessed(&[&script]).await;
            let brand = one(&rm, "brand").await;
            match parse_expected_amount(expect) {
                ExpectedAmount::None => {
                    let _ = refused(&rm, "result").await;
                }
                ExpectedAmount::Nat(n) => {
                    let (got_brand, got) = answered_amount(&rm, "result").await;
                    assert_eq!(got_brand, brand, "amount corpus row {row} brand");
                    assert_eq!(got, n, "amount corpus row {row}");
                }
                ExpectedAmount::Set(want) => {
                    let (got_brand, got) = answered_set(&rm, "result").await;
                    assert_eq!(got_brand, brand, "amount corpus row {row} brand");
                    assert_eq!(got, want, "amount corpus row {row}");
                }
                ExpectedAmount::Bag(want) => {
                    let (got_brand, got) = answered_bag(&rm, "result").await;
                    assert_eq!(got_brand, brand, "amount corpus row {row} brand");
                    assert_eq!(got, want, "amount corpus row {row}");
                }
                ExpectedAmount::Bool(want) => {
                    let got = answered_boolean(&rm, "result").await;
                    assert_eq!(got, want, "amount corpus row {row}");
                }
            }
        }
    });
}

async fn lifecycle_outcome(scenario: &str) -> String {
    match scenario {
        "nat-deposit" => {
            let script = r#"new kitCh in {
              @ERTP!("makeIssuerKit", "C", "nat", *kitCh) |
              for (@(brand, mint, issuer) <- kitCh) {
                new amCh in {
                  @issuer!("getAmountMath", *amCh) |
                  for (@(true, am) <- amCh) {
                    new aCh, pc in {
                      @am!("make", brand, 1, *aCh) |
                      for (@(true, amount) <- aCh) {
                        @issuer!("makeEmptyPurse", *pc) |
                        for (@(true, purse) <- pc) {
                          new m1, m2 in {
                            @mint!("mintPayment", amount, *m1) |
                            for (@(true, pay1) <- m1) {
                              @mint!("mintPayment", amount, *m2) |
                              for (@(true, pay2) <- m2) {
                                new d1 in {
                                  @purse!("deposit", pay1, *d1) |
                                  for (@_ <- d1) {
                                    new d2, l2 in {
                                      @purse!("deposit", pay2, *d2) |
                                      for (@r2 <- d2) {
                                        @"second"!(r2) |
                                        @issuer!("isLive", pay2, *l2) |
                                        for (@lr2 <- l2) { @"live"!(lr2) }
                                      }
                                    }
                                  }
                                }
                              }
                            }
                          }
                        }
                      }
                    }
                  }
                }
              }
            }"#;
            let rm = play_blessed(&[script]).await;
            let n = answered_number(&rm, "second").await;
            let live = answered_boolean(&rm, "live").await;
            format!("ok:{n}:{}", if live { "live" } else { "spent" })
        }
        "nat-double-deposit" => {
            let script = r#"new kitCh in {
              @ERTP!("makeIssuerKit", "C", "nat", *kitCh) |
              for (@(brand, mint, issuer) <- kitCh) {
                new amCh in {
                  @issuer!("getAmountMath", *amCh) |
                  for (@(true, am) <- amCh) {
                    new aCh, pc in {
                      @am!("make", brand, 1, *aCh) |
                      for (@(true, amount) <- aCh) {
                        @issuer!("makeEmptyPurse", *pc) |
                        for (@(true, purse) <- pc) {
                          new m1 in {
                            @mint!("mintPayment", amount, *m1) |
                            for (@(true, pay) <- m1) {
                              new d1 in {
                                @purse!("deposit", pay, *d1) |
                                for (@_ <- d1) {
                                  new d2 in {
                                    @purse!("deposit", pay, *d2) |
                                    for (@r2 <- d2) { @"second"!(r2) }
                                  }
                                }
                              }
                            }
                          }
                        }
                      }
                    }
                  }
                }
              }
            }"#;
            let rm = play_blessed(&[script]).await;
            format!("refused:{}", refused(&rm, "second").await)
        }
        "nat-foreign-brand" => {
            let script = r#"new kitA, kitB in {
              @ERTP!("makeIssuerKit", "A", "nat", *kitA) |
              @ERTP!("makeIssuerKit", "B", "nat", *kitB) |
              for (@(brandA, mintA, issuerA) <- kitA & @(_brandB, _mintB, issuerB) <- kitB) {
                new amCh in {
                  @issuerA!("getAmountMath", *amCh) |
                  for (@(true, am) <- amCh) {
                    new aCh in {
                      @am!("make", brandA, 1, *aCh) |
                      for (@(true, amount) <- aCh) {
                        new m1 in {
                          @mintA!("mintPayment", amount, *m1) |
                          for (@(true, pay) <- m1) {
                            new pc in {
                              @issuerB!("makeEmptyPurse", *pc) |
                              for (@(true, purse) <- pc) {
                                new d in {
                                  @purse!("deposit", pay, *d) |
                                  for (@r <- d) { @"second"!(r) }
                                }
                              }
                            }
                          }
                        }
                      }
                    }
                  }
                }
              }
            }"#;
            let rm = play_blessed(&[script]).await;
            format!("refused:{}", refused(&rm, "second").await)
        }
        "nat-withdraw-insufficient" => {
            let script = r#"new kitCh in {
              @ERTP!("makeIssuerKit", "C", "nat", *kitCh) |
              for (@(brand, _mint, issuer) <- kitCh) {
                new pc in {
                  @issuer!("makeEmptyPurse", *pc) |
                  for (@(true, purse) <- pc) {
                    new w in {
                      @purse!("withdraw", (brand, 1), *w) |
                      for (@r <- w) { @"second"!(r) }
                    }
                  }
                }
              }
            }"#;
            let rm = play_blessed(&[script]).await;
            format!("refused:{}", refused(&rm, "second").await)
        }
        "nat-burn-twice" => {
            let script = r#"new kitCh in {
              @ERTP!("makeIssuerKit", "C", "nat", *kitCh) |
              for (@(brand, mint, issuer) <- kitCh) {
                new amCh in {
                  @issuer!("getAmountMath", *amCh) |
                  for (@(true, am) <- amCh) {
                    new aCh in {
                      @am!("make", brand, 1, *aCh) |
                      for (@(true, amount) <- aCh) {
                        new m1 in {
                          @mint!("mintPayment", amount, *m1) |
                          for (@(true, pay) <- m1) {
                            new b1 in {
                              @issuer!("burn", pay, *b1) |
                              for (@_ <- b1) {
                                new b2 in {
                                  @issuer!("burn", pay, *b2) |
                                  for (@r2 <- b2) { @"second"!(r2) }
                                }
                              }
                            }
                          }
                        }
                      }
                    }
                  }
                }
              }
            }"#;
            let rm = play_blessed(&[script]).await;
            format!("refused:{}", refused(&rm, "second").await)
        }
        "nat-split" => {
            let script = r#"new kitCh in {
              @ERTP!("makeIssuerKit", "C", "nat", *kitCh) |
              for (@(brand, mint, issuer) <- kitCh) {
                new amCh in {
                  @issuer!("getAmountMath", *amCh) |
                  for (@(true, am) <- amCh) {
                    new aCh in {
                      @am!("make", brand, 5, *aCh) |
                      for (@(true, amount) <- aCh) {
                        new m1 in {
                          @mint!("mintPayment", amount, *m1) |
                          for (@(true, pay) <- m1) {
                            new sch in {
                              @pay!("split", (brand, 2), (brand, 3), *sch) |
                              for (@sr <- sch) {
                                match sr {
                                  (true, (p1, p2)) => {
                                    new g1, g2 in {
                                      @issuer!("getAmountOf", p1, *g1) |
                                      @issuer!("getAmountOf", p2, *g2) |
                                      for (@r1 <- g1 & @r2 <- g2) {
                                        match (r1, r2) {
                                          ((true, n1), (true, n2)) => {
                                            @"n1"!(n1) | @"n2"!(n2)
                                          }
                                          _ => { @"n1"!(0) | @"n2"!(0) }
                                        }
                                      }
                                    }
                                  }
                                  _ => { @"n1"!(0) | @"n2"!(0) }
                                }
                              }
                            }
                          }
                        }
                      }
                    }
                  }
                }
              }
            }"#;
            let rm = play_blessed(&[script]).await;
            let n1 = amount_value(&one(&rm, "n1").await);
            let n2 = amount_value(&one(&rm, "n2").await);
            format!("ok:{n1},{n2}")
        }
        "set-duplicate-mint" => {
            let script = r#"new kitCh in {
              @ERTP!("makeIssuerKit", "C", "set", *kitCh) |
              for (@(brand, mint, issuer) <- kitCh) {
                new amCh in {
                  @issuer!("getAmountMath", *amCh) |
                  for (@(true, am) <- amCh) {
                    new aCh, bCh in {
                      @am!("make", brand, Set("a"), *aCh) |
                      @am!("make", brand, Set("a", "b"), *bCh) |
                      for (@(true, amountA) <- aCh & @(true, amountB) <- bCh) {
                        new m1 in {
                          @mint!("mintPayment", amountA, *m1) |
                          for (@(true, payA) <- m1) {
                            new m2 in {
                              @mint!("mintPayment", amountB, *m2) |
                              // The liveness read is ordered after the refusal reply.
                              for (@r2 <- m2) {
                                @"second"!(r2) |
                                new l2 in {
                                  @issuer!("isLive", payA, *l2) |
                                  for (@lv <- l2) { @"live"!(lv) }
                                }
                              }
                            }
                          }
                        }
                      }
                    }
                  }
                }
              }
            }"#;
            let rm = play_blessed(&[script]).await;
            let reason = refused(&rm, "second").await;
            let live = answered_boolean(&rm, "live").await;
            format!("refused:{reason}:{}", if live { "live" } else { "spent" })
        }
        "copyBag-deposit" => {
            let script = r#"new kitCh in {
              @ERTP!("makeIssuerKit", "C", "copyBag", *kitCh) |
              for (@(brand, mint, issuer) <- kitCh) {
                new amCh in {
                  @issuer!("getAmountMath", *amCh) |
                  for (@(true, am) <- amCh) {
                    new aCh, bCh, pc in {
                      @am!("make", brand, {"a": 1}, *aCh) |
                      @am!("make", brand, {"a": 2, "b": 1}, *bCh) |
                      for (@(true, amountA) <- aCh & @(true, amountB) <- bCh) {
                        @issuer!("makeEmptyPurse", *pc) |
                        for (@(true, purse) <- pc) {
                          new m1, m2 in {
                            @mint!("mintPayment", amountA, *m1) |
                            @mint!("mintPayment", amountB, *m2) |
                            for (@(true, payA) <- m1 & @(true, payB) <- m2) {
                              new d1 in {
                                @purse!("deposit", payA, *d1) |
                                for (@_ <- d1) {
                                  new d2 in {
                                    @purse!("deposit", payB, *d2) |
                                    for (@r2 <- d2) { @"second"!(r2) }
                                  }
                                }
                              }
                            }
                          }
                        }
                      }
                    }
                  }
                }
              }
            }"#;
            let rm = play_blessed(&[script]).await;
            let (_, bag) = answered_bag(&rm, "second").await;
            let body = bag
                .iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>()
                .join(",");
            format!("ok:B{body}")
        }
        "nat-aggregate-cap" => {
            let script = r#"new kitCh in {
              @ERTP!("makeIssuerKit", "C", "nat", *kitCh) |
              for (@(brand, mint, issuer) <- kitCh) {
                new amCh in {
                  @issuer!("getAmountMath", *amCh) |
                  for (@(true, am) <- amCh) {
                    new aCh, bCh in {
                      @am!("make", brand, 9223372036854775807, *aCh) |
                      @am!("make", brand, 1, *bCh) |
                      for (@(true, amountA) <- aCh & @(true, amountB) <- bCh) {
                        new m1 in {
                          @mint!("mintPayment", amountA, *m1) |
                          for (@(true, payA) <- m1) {
                            new m2 in {
                              @mint!("mintPayment", amountB, *m2) |
                              // The liveness read is ordered after the refusal reply.
                              for (@r2 <- m2) {
                                @"second"!(r2) |
                                new l2 in {
                                  @issuer!("isLive", payA, *l2) |
                                  for (@lv <- l2) { @"live"!(lv) }
                                }
                              }
                            }
                          }
                        }
                      }
                    }
                  }
                }
              }
            }"#;
            let rm = play_blessed(&[script]).await;
            format!("refused:{}", refused(&rm, "second").await)
        }
        "nat-foreign-issuer" => {
            let script = r#"new kitA, kitB in {
              @ERTP!("makeIssuerKit", "A", "nat", *kitA) |
              @ERTP!("makeIssuerKit", "B", "nat", *kitB) |
              for (@(brandA, mintA, issuerA) <- kitA & @(_brandB, _mintB, issuerB) <- kitB) {
                new amCh in {
                  @issuerA!("getAmountMath", *amCh) |
                  for (@(true, am) <- amCh) {
                    new aCh in {
                      @am!("make", brandA, 1, *aCh) |
                      for (@(true, amount) <- aCh) {
                        new m1 in {
                          @mintA!("mintPayment", amount, *m1) |
                          for (@(true, pay) <- m1) {
                            new g in {
                              @issuerB!("getAmountOf", pay, *g) |
                              for (@r <- g) { @"second"!(r) }
                            }
                          }
                        }
                      }
                    }
                  }
                }
              }
            }"#;
            let rm = play_blessed(&[script]).await;
            format!("refused:{}", refused(&rm, "second").await)
        }
        "nat-refused-deposit-retry" => {
            let script = r#"new kitA, kitB in {
              @ERTP!("makeIssuerKit", "A", "nat", *kitA) |
              @ERTP!("makeIssuerKit", "B", "nat", *kitB) |
              for (@(brandA, mintA, issuerA) <- kitA & @(_brandB, _mintB, issuerB) <- kitB) {
                new amCh in {
                  @issuerA!("getAmountMath", *amCh) |
                  for (@(true, am) <- amCh) {
                    new aCh in {
                      @am!("make", brandA, 1, *aCh) |
                      for (@(true, amount) <- aCh) {
                        new m1 in {
                          @mintA!("mintPayment", amount, *m1) |
                          for (@(true, pay) <- m1) {
                            new pB in {
                              @issuerB!("makeEmptyPurse", *pB) |
                              for (@(true, purseB) <- pB) {
                                new d1 in {
                                  @purseB!("deposit", pay, *d1) |
                                  for (@r1 <- d1) {
                                    @"refusal"!(r1) |
                                    new pA in {
                                      @issuerA!("makeEmptyPurse", *pA) |
                                      for (@(true, purseA) <- pA) {
                                        new d2 in {
                                          @purseA!("deposit", pay, *d2) |
                                          // The liveness read is ordered after the retry reply.
                                          for (@r2 <- d2) {
                                            @"retry"!(r2) |
                                            new l2 in {
                                              @issuerA!("isLive", pay, *l2) |
                                              for (@lv <- l2) { @"live"!(lv) }
                                            }
                                          }
                                        }
                                      }
                                    }
                                  }
                                }
                              }
                            }
                          }
                        }
                      }
                    }
                  }
                }
              }
            }"#;
            let rm = play_blessed(&[script]).await;
            let _ = refused(&rm, "refusal").await;
            let n = answered_number(&rm, "retry").await;
            let live = answered_boolean(&rm, "live").await;
            format!("ok:{n}:{}", if live { "live" } else { "spent" })
        }
        "nat-split-mismatch" => {
            let script = r#"new kitCh in {
              @ERTP!("makeIssuerKit", "C", "nat", *kitCh) |
              for (@(brand, mint, issuer) <- kitCh) {
                new amCh in {
                  @issuer!("getAmountMath", *amCh) |
                  for (@(true, am) <- amCh) {
                    new aCh in {
                      @am!("make", brand, 5, *aCh) |
                      for (@(true, amount) <- aCh) {
                        new m1 in {
                          @mint!("mintPayment", amount, *m1) |
                          for (@(true, pay) <- m1) {
                            new sch in {
                              @pay!("split", (brand, 2), (brand, 2), *sch) |
                              for (@sr <- sch) {
                                match sr {
                                  (false, reason) => { @"split-reason"!(reason) }
                                  _ => { @"split-reason"!("unexpected success") }
                                } |
                                new lch, gch in {
                                  @issuer!("isLive", pay, *lch) |
                                  @issuer!("getAmountOf", pay, *gch) |
                                  for (@lv <- lch & @amt <- gch) {
                                    @"live"!(lv) |
                                    @"amount"!(amt)
                                  }
                                }
                              }
                            }
                          }
                        }
                      }
                    }
                  }
                }
              }
            }"#;
            let rm = play_blessed(&[script]).await;
            let reason = RhoString::unapply(&one(&rm, "split-reason").await)
                .expect("split refusal reason")
                .to_string();
            let live = answered_boolean(&rm, "live").await;
            let amount = answered_number(&rm, "amount").await;
            format!(
                "refused:{reason}:{}:{amount}",
                if live { "live" } else { "spent" }
            )
        }
        "rev-bearer-split" => {
            let driver = format!(
                r#"
new Ledger(`rho:rchain:ertp:ledger`), deployerId(`rho:rchain:deployerId`), rch in {{
  @ERTP!("getRevIssuer", *rch) |
  for (@(revBrand, issuer) <- rch) {{
    new pc in {{
      @issuer!("makeEmptyPurse", *pc) |
      for (@(true, purse) <- pc) {{
        new fc in {{
          @purse!("revFund", *deployerId, 10, *fc) |
          for (@_ <- fc) {{
            new wc in {{
              @purse!("withdraw", (revBrand, 6), *wc) |
              for (@(true, payment) <- wc) {{
                new sch in {{
                  @payment!("split", 2, 4, *sch) |
                  for (@sr <- sch) {{
                    match sr {{
                      (true, (p1, p2)) => {{
                        new lch in {{
                          @issuer!("isLive", payment, *lch) |
                          for (@lv <- lch) {{
                            @"parent-live"!(lv) |
                            new rd1 in {{
                              @p1!("redeem", 2, "{payee}", *rd1) |
                              for (@_ <- rd1) {{
                                new rd2 in {{
                                  @p2!("redeem", 4, "{payee}", *rd2) |
                                  for (@_ <- rd2) {{ @"done"!(true) }}
                                }}
                              }}
                            }}
                          }}
                        }}
                      }}
                      _ => {{ @"parent-live"!(false) }}
                    }}
                  }}
                }}
              }}
            }}
          }}
        }}
      }}
    }}
  }}
}}
"#,
                payee = PAYEE
            );
            let (rm, verdicts) = play_rev_block(&[driver]).await;
            for (i, verdict) in verdicts.iter().enumerate() {
                assert!(verdict.is_none(), "deploy #{i} failed: {verdict:?}");
            }
            let live = answered_boolean(&rm, "parent-live").await;
            let paid = vault_balance(&rm, PAYEE).await;
            format!("ok:{paid}:{}", if live { "live" } else { "spent" })
        }
        other => panic!("unknown lifecycle corpus scenario {other}"),
    }
}

#[test]
fn lean_ertp_lifecycle_corpus_agrees() {
    with_big_stack(async {
        let corpus = include_str!("../../spec/conformance/ertp.tsv");
        let rows: Vec<&str> = corpus
            .lines()
            .filter(|l| l.starts_with("ertp-lifecycle\t"))
            .collect();
        assert_eq!(
            rows.len(),
            13,
            "the lifecycle corpus is pinned at thirteen rows"
        );
        for row in rows {
            let f: Vec<&str> = row.split('\t').collect();
            assert_eq!(f.len(), 4, "malformed lifecycle corpus row: {row}");
            assert_eq!(f[0], "ertp-lifecycle");
            let expected_kind = match f[1] {
                "set-duplicate-mint" => "set",
                "copyBag-deposit" => "copyBag",
                "rev-bearer-split" => "rev",
                _ => "nat",
            };
            assert_eq!(f[2], expected_kind, "lifecycle corpus row {row} kind");
            let got = lifecycle_outcome(f[1]).await;
            assert_eq!(got, f[3], "lifecycle corpus row {row}");
        }
    });
}

#[test]
fn a_public_rev_payment_splits_and_redeems_without_its_purse() {
    with_big_stack(async {
        let driver = format!(
            r#"
new Ledger(`rho:rchain:ertp:ledger`), deployerId(`rho:rchain:deployerId`), rch in {{
  @ERTP!("getRevIssuer", *rch) |
  for (@(revBrand, issuer) <- rch) {{
    new pc in {{
      @issuer!("makeEmptyPurse", *pc) |
      for (@(true, purse) <- pc) {{
        new fc in {{
          @purse!("revFund", *deployerId, 10, *fc) |
          for (@_ <- fc) {{
            new wc in {{
              @purse!("withdraw", (revBrand, 6), *wc) |
              for (@(true, payment) <- wc) {{
                new sch in {{
                  @payment!("split", 2, 4, *sch) |
                  for (@sr <- sch) {{
                    match sr {{
                      (true, (p1, p2)) => {{
                        new lch in {{
                          @issuer!("isLive", payment, *lch) |
                          for (@lv <- lch) {{
                            @"parent-live"!(lv) |
                            new rd1 in {{
                              @p1!("redeem", 2, "{payee}", *rd1) |
                              for (@r1 <- rd1) {{
                                @"redeem1"!(r1) |
                                new rd2 in {{
                                  @p2!("redeem", 4, "{payee}", *rd2) |
                                  for (@r2 <- rd2) {{
                                    @"redeem2"!(r2) |
                                    new bc in {{
                                      @purse!("getCurrentAmount", *bc) |
                                      for (@b <- bc) {{ @"purse-after"!(b) }}
                                    }}
                                  }}
                                }}
                              }}
                            }}
                          }}
                        }}
                      }}
                      _ => {{ @"parent-live"!(false) }}
                    }}
                  }}
                }}
              }}
            }}
          }}
        }}
      }}
    }}
  }}
}}
"#,
            payee = PAYEE,
        );
        let (rm, verdicts) = play_rev_block(&[driver]).await;
        for (i, verdict) in verdicts.iter().enumerate() {
            assert!(verdict.is_none(), "deploy #{i} failed: {verdict:?}");
        }
        assert!(!answered_boolean(&rm, "parent-live").await);
        assert_eq!(answered_number(&rm, "redeem1").await, 0);
        assert_eq!(answered_number(&rm, "redeem2").await, 0);
        assert_eq!(answered_number(&rm, "purse-after").await, 4);
        assert_eq!(vault_balance(&rm, PAYEE).await, 6);
        assert_eq!(reserve_balance(&rm).await, 4);
    });
}

// --------------------------------------------------------------------------------------------------
// Sibling-block merge: independent purse cells both survive
// --------------------------------------------------------------------------------------------------

const MERGE_DEPLOYER: [u8; 65] = [1u8; 65];
const MERGE_BLOCK_NUMBER: i64 = 2;

fn merge_fixed_rand() -> Blake2b512Random {
    Blake2b512Random::from_init(&[0u8; 32])
}

fn merge_deploy(term: &str, sig: u8) -> SignedDeployData {
    SignedDeployData {
        data: DeployData {
            attachments: Vec::new(),
            term: term.to_string(),
            timestamp: 0,
            phlo_price: 1,
            phlo_limit: 5_000_000,
            valid_after_block_number: 0,
            shard_id: "root".to_string(),
        },
        deployer: MERGE_DEPLOYER.to_vec(),
        sig: vec![sig; 65],
        sig_algorithm: "secp256k1".to_string(),
    }
}

/// Fund the block deployer and mark it trusted, then checkpoint. This mirrors
/// the merge fixture in `n420_boundary_merge.rs`.
async fn seed_merge_deployer(rm: &RuntimeManager) -> Blake2b256Hash {
    let native = NativeSystemState::new(rm.runtime().native_store());
    let pk = PublicKey::new(MERGE_DEPLOYER.to_vec());
    let addr = RevAddress::from_public_key(&pk)
        .expect("the merge test key is a valid address")
        .to_base58();
    native.set_vault_balance(
        &addr,
        NonNegI64::try_from(1_000_000_000).expect("a test balance"),
    );
    native.set_trusted(&BTreeSet::from([Validator::new(MERGE_DEPLOYER)]));
    rm.runtime()
        .create_checkpoint()
        .await
        .expect("seeding checkpoint")
        .root
}

struct PlayedMergeBlock {
    hash: BlockHash,
    post: Blake2b256Hash,
    index: BlockIndex,
}

async fn play_merge_block(
    rm: &RuntimeManager,
    hash_byte: u8,
    sender: [u8; 65],
    pre: Blake2b256Hash,
    term: &str,
) -> PlayedMergeBlock {
    let block_data = BlockData {
        block_number: BlockHeight::try_from(MERGE_BLOCK_NUMBER).expect("height"),
        sender: PublicKey::new(sender.to_vec()),
        seq_num: SeqNum::try_from(0).expect("seq"),
        timestamp: 0,
    };
    let terms = vec![merge_deploy(term, hash_byte)];
    let (post, user, _system) = rm
        .compute_state(&pre, &terms, &[], &merge_fixed_rand(), block_data, &pre)
        .await
        .expect("compute_state");

    let usr: Vec<_> = user.iter().map(|u| u.deploy.clone()).collect();
    let mergeable: Vec<NumberChannelsDiff> = user.iter().map(|u| u.mergeable.clone()).collect();
    let sidecar = match rm
        .load_native_changes(post.as_bytes(), sender.as_ref(), 0)
        .await
        .expect("sidecar read")
        .expect("the block's sidecar")
    {
        SidecarRecord::Attributed(e) => e,
        other => panic!("a played block's sidecar must be attributed; got {other:?}"),
    };
    let executor = RevAddress::from_public_key(&PublicKey::new(sender.to_vec()))
        .expect("executor")
        .to_base58();
    let index = BlockIndex::apply(
        BlockHash::new([hash_byte; 32]),
        &usr,
        &[],
        pre,
        post,
        rm.get_history_repo(),
        &mergeable,
        sidecar,
        executor,
    )
    .await
    .expect("block index");

    PlayedMergeBlock {
        hash: BlockHash::new([hash_byte; 32]),
        post,
        index,
    }
}

/// Two sibling blocks deposit two payments into two independent purses. The
/// state cells are distinct, so the merge keeps both chains and both balances.
#[test]
fn sibling_independent_deposits_merge_and_both_balances_survive() {
    with_big_stack(async {
        let (rm, genesis_post, verdicts) =
            play_and_report(&[deploy_signed_by(ERTP_RHO, ERTP_SEED)], &[]).await;
        for (i, verdict) in verdicts.iter().enumerate() {
            assert!(verdict.is_none(), "genesis deploy #{i} failed: {verdict:?}");
        }
        rm.runtime()
            .reset(genesis_post)
            .await
            .expect("reset to the genesis post-state");
        let start = seed_merge_deployer(&rm).await;

        let setup_term = format!(
            r#"new rl(`rho:registry:lookup`), ch in {{
             rl!(`{uri}`, *ch) |
             for (@(_, ERTP) <- ch) {{
               new kitCh in {{
                 @ERTP!("makeIssuerKit", "MERGE", "nat", *kitCh) |
                 for (@(brand, mint, issuer) <- kitCh) {{
                   new amCh in {{
                     @issuer!("getAmountMath", *amCh) |
                     for (@(true, am) <- amCh) {{
                       new aCh in {{
                         @am!("make", brand, 1, *aCh) |
                         for (@(true, amount) <- aCh) {{
                           new mA, mB in {{
                             @mint!("mintPayment", amount, *mA) |
                             @mint!("mintPayment", amount, *mB) |
                             for (@(true, payA) <- mA & @(true, payB) <- mB) {{
                               new pA, pB in {{
                                 @issuer!("makeEmptyPurse", *pA) |
                                 @issuer!("makeEmptyPurse", *pB) |
                                 for (@(true, purseA) <- pA & @(true, purseB) <- pB) {{
                                   @"merge-setup"!((issuer, purseA, payA, purseB, payB))
                                 }}
                               }}
                             }}
                           }}
                         }}
                       }}
                     }}
                   }}
                 }}
               }}
             }}
           }}"#,
            uri = ertp_uri()
        );
        let setup = play_merge_block(&rm, 0x71, MERGE_DEPLOYER, start, &setup_term).await;

        let left_term = r#"for (@(_issuer, purseA, payA, _purseB, _payB) <<- @"merge-setup") {
      new d in {
        @purseA!("deposit", payA, *d) |
        for (@r <- d) { @"deposit-a"!(r) }
      }
    }"#;
        let right_term = r#"for (@(_issuer, _purseA, _payA, purseB, payB) <<- @"merge-setup") {
      new d in {
        @purseB!("deposit", payB, *d) |
        for (@r <- d) { @"deposit-b"!(r) }
      }
    }"#;
        let left = play_merge_block(&rm, 0x72, [3u8; 65], setup.post, left_term).await;
        let right = play_merge_block(&rm, 0x73, [4u8; 65], setup.post, right_term).await;

        let indexes: BTreeMap<BlockHash, Arc<BlockIndex>> = [&left, &right]
            .into_iter()
            .map(|b| (b.hash, Arc::new(b.index.clone())))
            .collect();
        let lookup = move |h: BlockHash| {
            let found = indexes.get(&h).cloned();
            async move { found.ok_or_else(|| format!("no index for {h:?}")) }
        };
        let scope = MergeScope {
            fork_blocks: BTreeSet::new(),
            final_scope: BTreeSet::new(),
            conflict_scope: [left.hash, right.hash].into_iter().collect(),
            ancestry: BTreeMap::new(),
        };
        let outcome = MergeScope::merge(
            &scope,
            setup.post,
            &RejectionsMap::new(),
            rm.get_history_repo(),
            &lookup,
            |_| 0,
        )
        .await
        .expect("the sibling merge runs");

        let merged = rm
            .play_exploratory_deploy(
                r#"for (@(issuer, purseA, payA, purseB, payB) <<- @"merge-setup") {
                  new a, b, la, lb in {
                    @purseA!("getCurrentAmount", *a) |
                    @purseB!("getCurrentAmount", *b) |
                    @issuer!("isLive", payA, *la) |
                    @issuer!("isLive", payB, *lb) |
                    for (@ra <- a & @rb <- b & @rla <- la & @rlb <- lb) {
                      @"out"!((ra, rb, rla, rlb))
                    }
                  }
                }"#,
                &StateHash::new(*outcome.state.as_bytes()),
            )
            .await
            .expect("the merged-state read runs");
        assert_eq!(merged.data.len(), 1, "one merged-state observation");
        let tuple = RhoTupleN::unapply(&merged.data[0]).expect("probe tuple");
        let a = RhoTupleN::unapply(&tuple[0]).expect("purse A reply");
        let b = RhoTupleN::unapply(&tuple[1]).expect("purse B reply");
        let la = RhoTupleN::unapply(&tuple[2]).expect("payment A liveness");
        let lb = RhoTupleN::unapply(&tuple[3]).expect("payment B liveness");
        assert_eq!(
            (amount_value(&a[1]), amount_value(&b[1])),
            (1, 1),
            "both actual purse balances must survive the merge"
        );
        assert_eq!(
            (RhoBoolean::unapply(&la[1]), RhoBoolean::unapply(&lb[1])),
            (Some(false), Some(false)),
            "both payments must be actually spent at the merged root"
        );
        assert_eq!(
            outcome.report.rejected_chains, 0,
            "independent purse cells must not reject either sibling: {:?}",
            outcome.report
        );
        assert!(
            outcome.report.unapplied_kept_writes.is_empty()
                && outcome.report.unapplied_kept_datums.is_empty()
                && outcome.report.unapplied_kept_konts.is_empty(),
            "the merge must apply both siblings' writes: {:?}",
            outcome.report
        );
    });
}

#[test]
fn sibling_same_payment_deposits_conflict_and_stale_base_are_rejected() {
    with_big_stack(async {
        let (rm, genesis_post, verdicts) =
            play_and_report(&[deploy_signed_by(ERTP_RHO, ERTP_SEED)], &[]).await;
        for (i, verdict) in verdicts.iter().enumerate() {
            assert!(verdict.is_none(), "genesis deploy #{i} failed: {verdict:?}");
        }
        rm.runtime().reset(genesis_post).await.expect("reset");
        let start = seed_merge_deployer(&rm).await;
        let setup_term = format!(
            r#"new rl(`rho:registry:lookup`), ch in {{
             rl!(`{uri}`, *ch) |
             for (@(_, ERTP) <- ch) {{
               new kitCh in {{
                 @ERTP!("makeIssuerKit", "SAME", "nat", *kitCh) |
                 for (@(brand, mint, issuer) <- kitCh) {{
                   new amCh in {{
                     @issuer!("getAmountMath", *amCh) |
                     for (@(true, am) <- amCh) {{
                       new aCh in {{
                         @am!("make", brand, 5, *aCh) |
                         for (@(true, amount) <- aCh) {{
                           new mPay, pA, pB in {{
                             @mint!("mintPayment", amount, *mPay) |
                             @issuer!("makeEmptyPurse", *pA) |
                             @issuer!("makeEmptyPurse", *pB) |
                             for (@(true, pay) <- mPay & @(true, purseA) <- pA & @(true, purseB) <- pB) {{
                               @"merge-same-setup"!((issuer, purseA, purseB, pay))
                             }}
                           }}
                         }}
                       }}
                     }}
                   }}
                 }}
               }}
             }}
           }}"#,
            uri = ertp_uri()
        );
        let setup = play_merge_block(&rm, 0x81, MERGE_DEPLOYER, start, &setup_term).await;
        let left_term = r#"for (@(_issuer, purseA, _purseB, pay) <<- @"merge-same-setup") {
          new d in { @purseA!("deposit", pay, *d) | for (@r <- d) { @"same-a"!(r) } }
        }"#;
        let right_term = r#"for (@(_issuer, _purseA, purseB, pay) <<- @"merge-same-setup") {
          new d in { @purseB!("deposit", pay, *d) | for (@r <- d) { @"same-b"!(r) } }
        }"#;
        let left = play_merge_block(&rm, 0x82, [3u8; 65], setup.post, left_term).await;
        let right = play_merge_block(&rm, 0x83, [4u8; 65], setup.post, right_term).await;
        let indexes: BTreeMap<BlockHash, Arc<BlockIndex>> = [&left, &right]
            .into_iter()
            .map(|b| (b.hash, Arc::new(b.index.clone())))
            .collect();
        let lookup = move |h: BlockHash| {
            let found = indexes.get(&h).cloned();
            async move { found.ok_or_else(|| format!("no index for {h:?}")) }
        };

        // Both branches start at the same base: the usual conflict path.
        let scope = MergeScope {
            fork_blocks: BTreeSet::new(),
            final_scope: BTreeSet::new(),
            conflict_scope: [left.hash, right.hash].into_iter().collect(),
            ancestry: BTreeMap::new(),
        };
        let outcome = MergeScope::merge(
            &scope,
            setup.post,
            &RejectionsMap::new(),
            rm.get_history_repo(),
            &lookup,
            |_| 0,
        )
        .await
        .expect("conflict merge");
        assert_eq!(
            (outcome.report.kept_chains, outcome.report.rejected_chains),
            (1, 1),
            "one payment consumption survives: {:?}",
            outcome.report
        );
        assert_eq!(
            outcome.report.base_rejected_chains, 0,
            "a same-base conflict is not a stale-base rejection"
        );
        assert!(
            outcome.report.rejections_without_a_conflict.is_empty(),
            "the losing deposit has a conflict reason: {:?}",
            outcome.report
        );

        // The devnet shape: the left branch is already in the merge base and
        // the right chain arrives from their common ancestor. Its consumed
        // payment is no longer in the base, so it must be rejected as a whole.
        let stale_scope = MergeScope {
            fork_blocks: BTreeSet::new(),
            final_scope: BTreeSet::new(),
            conflict_scope: BTreeSet::from([right.hash]),
            ancestry: BTreeMap::new(),
        };
        let stale = MergeScope::merge(
            &stale_scope,
            left.post,
            &RejectionsMap::new(),
            rm.get_history_repo(),
            &lookup,
            |_| 0,
        )
        .await
        .expect("stale merge");
        assert_eq!(
            (stale.report.kept_chains, stale.report.rejected_chains),
            (0, 1),
            "a chain reading a consumed base payment is rejected: {:?}",
            stale.report
        );
        assert_eq!(stale.report.base_rejected_chains, 1);
        assert_eq!(
            stale.state, left.post,
            "the losing stale branch leaves the advanced base unchanged"
        );

        let probe = r#"for (@(issuer, purseA, purseB, pay) <<- @"merge-same-setup") {
          new a, b, l in {
            @purseA!("getCurrentAmount", *a) |
            @purseB!("getCurrentAmount", *b) |
            @issuer!("isLive", pay, *l) |
            for (@ra <- a & @rb <- b & @rl <- l) { @"out"!((ra, rb, rl)) }
          }
        }"#;
        for (state, expected) in [
            (outcome.state, None),
            (stale.state, Some((5i64, 0i64, false))),
        ] {
            let observed = rm
                .play_exploratory_deploy(probe, &StateHash::new(*state.as_bytes()))
                .await
                .expect("merged-state probe");
            assert_eq!(observed.data.len(), 1, "one probe reply");
            let tuple = RhoTupleN::unapply(&observed.data[0]).expect("probe tuple");
            let a = RhoTupleN::unapply(&tuple[0]).expect("purse A reply");
            let b = RhoTupleN::unapply(&tuple[1]).expect("purse B reply");
            let l = RhoTupleN::unapply(&tuple[2]).expect("liveness reply");
            let amount_a = amount_value(&a[1]);
            let amount_b = amount_value(&b[1]);
            let live = RhoBoolean::unapply(&l[1]).expect("live boolean");
            assert!(!live, "the shared payment is spent exactly once");
            assert!(
                (amount_a, amount_b) == (5, 0) || (amount_a, amount_b) == (0, 5),
                "exactly one purse is credited, got ({amount_a}, {amount_b})"
            );
            if let Some(expected) = expected {
                assert_eq!((amount_a, amount_b, live), expected);
            }
        }
    });
}

#[test]
fn independent_deposits_survive_an_advanced_merge_base() {
    with_big_stack(async {
        let (rm, genesis_post, verdicts) =
            play_and_report(&[deploy_signed_by(ERTP_RHO, ERTP_SEED)], &[]).await;
        for (i, verdict) in verdicts.iter().enumerate() {
            assert!(verdict.is_none(), "genesis deploy #{i} failed: {verdict:?}");
        }
        rm.runtime().reset(genesis_post).await.expect("reset");
        let start = seed_merge_deployer(&rm).await;
        let setup_term = format!(
            r#"new rl(`rho:registry:lookup`), ch in {{
             rl!(`{uri}`, *ch) |
             for (@(_, ERTP) <- ch) {{
               new kitCh in {{
                 @ERTP!("makeIssuerKit", "INDEP", "nat", *kitCh) |
                 for (@(brand, mint, issuer) <- kitCh) {{
                   new amCh in {{
                     @issuer!("getAmountMath", *amCh) |
                     for (@(true, am) <- amCh) {{
                       new a1, a2 in {{
                         @am!("make", brand, 5, *a1) |
                         @am!("make", brand, 7, *a2) |
                         for (@(true, amount1) <- a1 & @(true, amount2) <- a2) {{
                           new m1, m2, p1, p2 in {{
                             @mint!("mintPayment", amount1, *m1) |
                             @mint!("mintPayment", amount2, *m2) |
                             @issuer!("makeEmptyPurse", *p1) |
                             @issuer!("makeEmptyPurse", *p2) |
                             for (@(true, pay1) <- m1 & @(true, pay2) <- m2 &
                                  @(true, purse1) <- p1 & @(true, purse2) <- p2) {{
                               @"merge-indep-setup"!((issuer, purse1, purse2, pay1, pay2))
                             }}
                           }}
                         }}
                       }}
                     }}
                   }}
                 }}
               }}
             }}
           }}"#,
            uri = ertp_uri()
        );
        let setup = play_merge_block(&rm, 0x84, MERGE_DEPLOYER, start, &setup_term).await;
        let left_term = r#"for (@(_issuer, purse1, _purse2, pay1, _pay2) <<- @"merge-indep-setup") {
          new d in { @purse1!("deposit", pay1, *d) | for (@r <- d) { @"indep-a"!(r) } }
        }"#;
        let right_term = r#"for (@(_issuer, _purse1, purse2, _pay1, pay2) <<- @"merge-indep-setup") {
          new d in { @purse2!("deposit", pay2, *d) | for (@r <- d) { @"indep-b"!(r) } }
        }"#;
        let left = play_merge_block(&rm, 0x85, [3u8; 65], setup.post, left_term).await;
        let right = play_merge_block(&rm, 0x86, [4u8; 65], setup.post, right_term).await;
        let indexes: BTreeMap<BlockHash, Arc<BlockIndex>> = [&left, &right]
            .into_iter()
            .map(|b| (b.hash, Arc::new(b.index.clone())))
            .collect();
        let lookup = move |h: BlockHash| {
            let found = indexes.get(&h).cloned();
            async move { found.ok_or_else(|| format!("no index for {h:?}")) }
        };
        // `left.post` is the advanced base; `right` still reads `setup.post`.
        // Its payment and purse are untouched there, so it must merge.
        let scope = MergeScope {
            fork_blocks: BTreeSet::new(),
            final_scope: BTreeSet::new(),
            conflict_scope: BTreeSet::from([right.hash]),
            ancestry: BTreeMap::new(),
        };
        let outcome = MergeScope::merge(
            &scope,
            left.post,
            &RejectionsMap::new(),
            rm.get_history_repo(),
            &lookup,
            |_| 0,
        )
        .await
        .expect("independent stale merge");
        assert_eq!(
            (outcome.report.kept_chains, outcome.report.rejected_chains),
            (1, 0),
            "the untouched independent deposit must survive: {:?}",
            outcome.report
        );
        assert_eq!(outcome.report.base_rejected_chains, 0);
        let probe = r#"for (@(issuer, purse1, purse2, pay1, pay2) <<- @"merge-indep-setup") {
          new a, b, l1, l2 in {
            @purse1!("getCurrentAmount", *a) |
            @purse2!("getCurrentAmount", *b) |
            @issuer!("isLive", pay1, *l1) |
            @issuer!("isLive", pay2, *l2) |
            for (@ra <- a & @rb <- b & @rl1 <- l1 & @rl2 <- l2) {
              @"out"!((ra, rb, rl1, rl2))
            }
          }
        }"#;
        let observed = rm
            .play_exploratory_deploy(probe, &StateHash::new(*outcome.state.as_bytes()))
            .await
            .expect("independent merge probe");
        assert_eq!(observed.data.len(), 1);
        let tuple = RhoTupleN::unapply(&observed.data[0]).expect("probe tuple");
        let a = RhoTupleN::unapply(&tuple[0]).expect("purse 1 reply");
        let b = RhoTupleN::unapply(&tuple[1]).expect("purse 2 reply");
        let l1 = RhoTupleN::unapply(&tuple[2]).expect("payment 1 liveness");
        let l2 = RhoTupleN::unapply(&tuple[3]).expect("payment 2 liveness");
        assert_eq!((amount_value(&a[1]), amount_value(&b[1])), (5, 7));
        assert_eq!(
            (RhoBoolean::unapply(&l1[1]), RhoBoolean::unapply(&l2[1])),
            (Some(false), Some(false))
        );
    });
}

#[test]
fn stale_concurrent_mint_over_an_advanced_base_is_rejected() {
    with_big_stack(async {
        let (rm, genesis_post, verdicts) =
            play_and_report(&[deploy_signed_by(ERTP_RHO, ERTP_SEED)], &[]).await;
        for (i, verdict) in verdicts.iter().enumerate() {
            assert!(verdict.is_none(), "genesis deploy #{i} failed: {verdict:?}");
        }
        rm.runtime().reset(genesis_post).await.expect("reset");
        let start = seed_merge_deployer(&rm).await;
        let setup_term = format!(
            r#"new rl(`rho:registry:lookup`), ch in {{
             rl!(`{uri}`, *ch) |
             for (@(_, ERTP) <- ch) {{
               new kitCh in {{
                 @ERTP!("makeIssuerKit", "MAX", "nat", *kitCh) |
                 for (@(brand, mint, issuer) <- kitCh) {{
                   new amCh in {{
                     @issuer!("getAmountMath", *amCh) |
                     for (@(true, am) <- amCh) {{
                       new aCh in {{
                         @am!("make", brand, 9223372036854775807, *aCh) |
                         for (@(true, amount) <- aCh) {{
                           @"merge-max-setup"!((mint, amount))
                         }}
                       }}
                     }}
                   }}
                 }}
               }}
             }}
           }}"#,
            uri = ertp_uri()
        );
        let setup = play_merge_block(&rm, 0x87, MERGE_DEPLOYER, start, &setup_term).await;
        let mint_term = r#"for (@(mint, amount) <<- @"merge-max-setup") {
          new m in { @mint!("mintPayment", amount, *m) | for (@r <- m) { @"max-mint"!(r) } }
        }"#;
        let left = play_merge_block(&rm, 0x88, [3u8; 65], setup.post, mint_term).await;
        let right = play_merge_block(&rm, 0x89, [4u8; 65], setup.post, mint_term).await;
        let indexes: BTreeMap<BlockHash, Arc<BlockIndex>> = [&left, &right]
            .into_iter()
            .map(|b| (b.hash, Arc::new(b.index.clone())))
            .collect();
        let lookup = move |h: BlockHash| {
            let found = indexes.get(&h).cloned();
            async move { found.ok_or_else(|| format!("no index for {h:?}")) }
        };
        let scope = MergeScope {
            fork_blocks: BTreeSet::new(),
            final_scope: BTreeSet::new(),
            conflict_scope: BTreeSet::from([right.hash]),
            ancestry: BTreeMap::new(),
        };
        let outcome = MergeScope::merge(
            &scope,
            left.post,
            &RejectionsMap::new(),
            rm.get_history_repo(),
            &lookup,
            |_| 0,
        )
        .await
        .expect("stale mint merge");
        assert_eq!(
            (outcome.report.kept_chains, outcome.report.rejected_chains),
            (0, 1),
            "the second maximum mint reads a supply the base consumed: {:?}",
            outcome.report
        );
        assert_eq!(outcome.report.base_rejected_chains, 1);
        assert_eq!(
            outcome.state, left.post,
            "no second maximum payment can land"
        );
    });
}

#[test]
fn independent_invention_exchange_runs_against_both_issuers() {
    let body = include_str!("fixtures/ertp-exchange/exchange.rho").to_string();
    with_big_stack(async move {
        let (rm, verdicts) = play_blessed_report(&[&body]).await;
        assert!(
            verdicts.iter().all(Option::is_none),
            "the exchange fixture must deploy cleanly: {verdicts:?}"
        );
        assert!(
            boolean(&rm, "exchange-success").await,
            "the one exchange contract must complete with both issuers"
        );
        assert!(
            boolean(&rm, "exchange-amount-refusal").await,
            "an amount mismatch must refuse and leave both payments live"
        );
        assert!(
            boolean(&rm, "exchange-foreign-brand-refusal").await,
            "a foreign payment must be refused at the other issuer and stay live"
        );
    });
}

// --------------------------------------------------------------------------------------------------
// Measured phlo cost of the ERTP operations (ephemeral headroom / state growth proxy)
// --------------------------------------------------------------------------------------------------

/// The production-path phlo costs for mint, deposit, withdraw and the REV boundary flows. The
/// printed lines are captured in `spec/audit/evidence/ertp-law129-20261217/raw/phlo.log`; the
/// assertions pin the baseline so a silent cost change fails here.
#[test]
fn ertp_operation_phlo_costs_are_measured() {
    with_big_stack(async {
        let kit = r#"new kitCh in {
          @ERTP!("makeIssuerKit", "M", "nat", *kitCh) |
          for (@(brand, _mint, _issuer) <- kitCh) { @"done-kit"!(true) }
        }"#;
        let mint = r#"new kitCh in {
          @ERTP!("makeIssuerKit", "M", "nat", *kitCh) |
          for (@(brand, mint, issuer) <- kitCh) {
            new amCh in {
              @issuer!("getAmountMath", *amCh) |
              for (@(true, am) <- amCh) {
                new aCh in {
                  @am!("make", brand, 1, *aCh) |
                  for (@(true, amount) <- aCh) {
                    new mCh in {
                      @mint!("mintPayment", amount, *mCh) |
                      for (@(true, pay) <- mCh) {
                        new gCh in {
                          @issuer!("getAmountOf", pay, *gCh) |
                          for (@r <- gCh) { @"done-mint"!(r) }
                        }
                      }
                    }
                  }
                }
              }
            }
          }
        }"#;
        let deposit = r#"new kitCh in {
          @ERTP!("makeIssuerKit", "M", "nat", *kitCh) |
          for (@(brand, mint, issuer) <- kitCh) {
            new amCh in {
              @issuer!("getAmountMath", *amCh) |
              for (@(true, am) <- amCh) {
                new aCh in {
                  @am!("make", brand, 1, *aCh) |
                  for (@(true, amount) <- aCh) {
                    new mCh, pCh in {
                      @mint!("mintPayment", amount, *mCh) |
                      @issuer!("makeEmptyPurse", *pCh) |
                      for (@(true, pay) <- mCh & @(true, purse) <- pCh) {
                        new dCh in {
                          @purse!("deposit", pay, *dCh) |
                          for (@(true, newBalance) <- dCh) {
                            @"deposit-reply"!((true, newBalance)) |
                            new bCh in {
                              @purse!("getCurrentAmount", *bCh) |
                              for (@r <- bCh) { @"done-deposit"!(r) }
                            }
                          }
                        }
                      }
                    }
                  }
                }
              }
            }
          }
        }"#;
        let withdraw = r#"new kitCh in {
          @ERTP!("makeIssuerKit", "M", "nat", *kitCh) |
          for (@(brand, mint, issuer) <- kitCh) {
            new amCh in {
              @issuer!("getAmountMath", *amCh) |
              for (@(true, am) <- amCh) {
                new aCh in {
                  @am!("make", brand, 5, *aCh) |
                  for (@(true, amount) <- aCh) {
                    new mCh, pCh in {
                      @mint!("mintPayment", amount, *mCh) |
                      @issuer!("makeEmptyPurse", *pCh) |
                      for (@(true, pay) <- mCh & @(true, purse) <- pCh) {
                        new dCh in {
                          @purse!("deposit", pay, *dCh) |
                          for (@(true, _) <- dCh) {
                            new wCh in {
                              @purse!("withdraw", (brand, 2), *wCh) |
                              for (@(true, payment) <- wCh) {
                                new bCh, gCh in {
                                  @purse!("getCurrentAmount", *bCh) |
                                  @issuer!("getAmountOf", payment, *gCh) |
                                  for (@b <- bCh & @g <- gCh) {
                                    @"done-withdraw"!(b) |
                                    @"withdraw-paid"!(g)
                                  }
                                }
                              }
                            }
                          }
                        }
                      }
                    }
                  }
                }
              }
            }
          }
        }"#;

        let (rm, costs) = play_blessed_costs(&[kit, mint, deposit, withdraw]).await;
        assert!(boolean(&rm, "done-kit").await);
        assert_eq!(answered_number(&rm, "done-mint").await, 1);
        assert_eq!(answered_number(&rm, "deposit-reply").await, 1);
        assert_eq!(answered_number(&rm, "done-deposit").await, 1);
        assert_eq!(answered_number(&rm, "done-withdraw").await, 3);
        assert_eq!(answered_number(&rm, "withdraw-paid").await, 2);
        assert_eq!(
            costs,
            vec![88_607, 153_511, 216_286, 281_008],
            "the ERTP phlo baseline moved: kit/mint/deposit/withdraw"
        );
        for (name, cost) in [
            ("kit", costs[0]),
            ("mint", costs[1]),
            ("deposit", costs[2]),
            ("withdraw", costs[3]),
        ] {
            println!("ertp-phlo {name} {cost}");
        }

        let rev_fund = r#"new deployerId(`rho:rchain:deployerId`), issCh, purCh, fCh in {
          @ERTP!("getRevIssuer", *issCh) |
          for (@(_revBrand, issuer) <- issCh) {
            @issuer!("makeEmptyPurse", *purCh) |
            for (@(true, purse) <- purCh) {
              @purse!("revFund", *deployerId, 10, *fCh) |
              for (@(true, funded) <- fCh) {
                @"rev-fund-reply"!((true, funded)) |
                new bCh in {
                  @purse!("getCurrentAmount", *bCh) |
                  for (@r <- bCh) { @"done-rev-fund"!(r) }
                }
              }
            }
          }
        }"#
        .to_string();
        let rev_redeem = r#"new deployerId(`rho:rchain:deployerId`), issCh, purCh, fCh, rCh in {
          @ERTP!("getRevIssuer", *issCh) |
          for (@(_revBrand, issuer) <- issCh) {
            @issuer!("makeEmptyPurse", *purCh) |
            for (@(true, purse) <- purCh) {
              @purse!("revFund", *deployerId, 10, *fCh) |
              for (@(true, _funded) <- fCh) {
                @purse!("revRedeem", 4, "PAYEE_ADDR", *rCh) |
                for (@(true, remaining) <- rCh) {
                  @"rev-redeem-reply"!((true, remaining)) |
                  new bCh in {
                    @purse!("getCurrentAmount", *bCh) |
                    for (@r <- bCh) { @"done-rev-redeem"!(r) }
                  }
                }
              }
            }
          }
        }"#
        .replace("PAYEE_ADDR", PAYEE);
        let rev_withdraw = r#"new deployerId(`rho:rchain:deployerId`), issCh, purCh, fCh, wCh in {
          @ERTP!("getRevIssuer", *issCh) |
          for (@(revBrand, issuer) <- issCh) {
            @issuer!("makeEmptyPurse", *purCh) |
            for (@(true, purse) <- purCh) {
              @purse!("revFund", *deployerId, 10, *fCh) |
              for (@(true, _funded) <- fCh) {
                @purse!("withdraw", (revBrand, 2), *wCh) |
                for (@(true, payment) <- wCh) {
                  @"rev-withdraw-payment"!(payment) |
                  new bCh in {
                    @purse!("getCurrentAmount", *bCh) |
                    for (@r <- bCh) { @"done-rev-withdraw"!(r) }
                  }
                }
              }
            }
          }
        }"#
        .to_string();
        let rev_split =
            r#"new deployerId(`rho:rchain:deployerId`), issCh, purCh, fCh, wCh, sCh in {
          @ERTP!("getRevIssuer", *issCh) |
          for (@(revBrand, issuer) <- issCh) {
            @issuer!("makeEmptyPurse", *purCh) |
            for (@(true, purse) <- purCh) {
              @purse!("revFund", *deployerId, 10, *fCh) |
              for (@(true, _funded) <- fCh) {
                @purse!("withdraw", (revBrand, 6), *wCh) |
                for (@(true, payment) <- wCh) {
                  @payment!("split", 2, 4, *sCh) |
                  for (@sr <- sCh) {
                    match sr {
                      (true, _children) => {
                        new lCh in {
                          @issuer!("isLive", payment, *lCh) |
                          for (@lv <- lCh) { @"done-rev-split"!(lv) }
                        }
                      }
                      _ => { @"done-rev-split"!((false, false)) }
                    }
                  }
                }
              }
            }
          }
        }"#
            .to_string();

        let (rm, verdicts, costs) =
            play_rev_block_with_costs(&[rev_fund, rev_redeem, rev_withdraw, rev_split]).await;
        for (i, verdict) in verdicts.iter().enumerate() {
            assert!(
                verdict.is_none(),
                "REV measured deploy #{i} failed: {verdict:?}"
            );
        }
        assert_eq!(answered_number(&rm, "rev-fund-reply").await, 10);
        assert_eq!(answered_number(&rm, "done-rev-fund").await, 10);
        assert_eq!(answered_number(&rm, "rev-redeem-reply").await, 6);
        assert_eq!(answered_number(&rm, "done-rev-redeem").await, 6);
        assert_capability(
            &one(&rm, "rev-withdraw-payment").await,
            "the measured REV withdrawal payment",
        );
        assert_eq!(answered_number(&rm, "done-rev-withdraw").await, 8);
        assert!(
            !answered_boolean(&rm, "done-rev-split").await,
            "the measured REV split must leave the parent payment spent"
        );
        assert_eq!(
            costs,
            vec![75_708, 81_862, 115_393, 193_264],
            "the REV phlo baseline moved: fund/redeem/withdraw/split"
        );
        for (name, cost) in [
            ("rev-fund", costs[0]),
            ("rev-redeem", costs[1]),
            ("rev-withdraw", costs[2]),
            ("rev-split", costs[3]),
        ] {
            println!("ertp-phlo {name} {cost}");
        }
    });
}

/// A fabricated payment process cannot borrow a purse's credit capability. It has no access to
/// the kit's private guard, so it cannot answer the guard-keyed challenge; the purse never sends
/// it the credit capability, and the issuer never trusts a quoted value or liveness answer.
#[test]
fn a_fabricated_payment_cannot_credit_a_purse() {
    with_big_stack(async {
        let script = r#"new kitCh in {
          @ERTP!("makeIssuerKit", "AUTH", "nat", *kitCh) |
          for (@(brand, _mint, issuer) <- kitCh) {
            new pc in {
              @issuer!("makeEmptyPurse", *pc) |
              for (@(true, purse) <- pc) {
                new fake, n, bch, bc in {
                  contract fake(@"deposit", @credit, ret) = {
                    new r in {
                      @credit!(brand, 1000000, *r) |
                      for (@x <- r) { @"credit-was-called"!(x) | ret!((true, 1000000)) }
                    }
                  } |
                  @purse!("deposit", *fake, *n) |
                  for (@dr <- n) { @"fake-deposit"!(dr) } |
                  @issuer!("burn", *fake, *bch) |
                  for (@br <- bch) { @"fake-burn"!(br) } |
                  new q, l in {
                    @issuer!("getAmountOf", *fake, *q) |
                    for (@qr <- q) { @"fake-amount"!(qr) }
                  } |
                  new q2, l2 in {
                    @issuer!("isLive", *fake, *l2) |
                    for (@lr <- l2) { @"fake-live"!(lr) }
                  } |
                  @purse!("getCurrentAmount", *bc) |
                  for (@b <- bc) { @"balance"!(b) }
                }
              }
            }
          }
        }"#;
        let rm = play_blessed(&[script]).await;
        assert!(read(&rm, "fake-deposit").await.is_empty());
        assert!(read(&rm, "fake-burn").await.is_empty());
        assert!(read(&rm, "fake-amount").await.is_empty());
        assert!(read(&rm, "fake-live").await.is_empty());
        assert!(
            read(&rm, "credit-was-called").await.is_empty(),
            "the purse credit capability must never reach a payment without the guard proof"
        );
        assert_eq!(answered_number(&rm, "balance").await, 0);
    });
}

/// The REV purse uses the same guard-keyed proof, so a fabricated REV payment cannot inflate the
/// purse's reserve claim.
#[test]
fn a_fabricated_rev_payment_cannot_credit_a_rev_purse() {
    with_big_stack(async {
        let script = r#"new issCh in {
          @ERTP!("getRevIssuer", *issCh) |
          for (@(revBrand, issuer) <- issCh) {
            new pc in {
              @issuer!("makeEmptyPurse", *pc) |
              for (@(true, purse) <- pc) {
                new fake, n, bc in {
                  contract fake(@"deposit", @credit, ret) = {
                    new r in {
                      @credit!(revBrand, 1000000, *r) |
                      for (@x <- r) { @"rev-credit-was-called"!(x) | ret!((true, 1000000)) }
                    }
                  } |
                  @purse!("deposit", *fake, *n) |
                  for (@dr <- n) { @"rev-fake-deposit"!(dr) } |
                  @purse!("getCurrentAmount", *bc) |
                  for (@b <- bc) { @"rev-balance"!(b) }
                }
              }
            }
          }
        }"#;
        let rm = play_blessed(&[script]).await;
        assert!(read(&rm, "rev-fake-deposit").await.is_empty());
        assert!(
            read(&rm, "rev-credit-was-called").await.is_empty(),
            "the REV purse credit capability must never reach a payment without the guard proof"
        );
        assert_eq!(answered_number(&rm, "rev-balance").await, 0);
    });
}

/// A fake payment that answers the challenge by replying `(true, ...)` on the ordinary reply
/// channel is not accepted: only a proof arriving on the guard-keyed channel can authorize a
/// deposit, and the reply channel carries refusals only.
#[test]
fn a_fake_payment_positive_reply_is_not_accepted() {
    with_big_stack(async {
        let script = r#"new kitCh in {
          @ERTP!("makeIssuerKit", "FAKE-REPLY", "nat", *kitCh) |
          for (@(_brand, _mint, issuer) <- kitCh) {
            new pc in {
              @issuer!("makeEmptyPurse", *pc) |
              for (@(true, purse) <- pc) {
                new fake, dch in {
                  contract fake(@"verify", @expectedBrand, @nonce, @reply) = {
                    @reply!((true, (expectedBrand, 999)))
                  } |
                  @purse!("deposit", *fake, *dch) |
                  for (@r <- dch) { @"fake-positive"!(r) }
                }
              }
            }
          }
        }"#;
        let rm = play_blessed(&[script]).await;
        assert_eq!(refused(&rm, "fake-positive").await, "no such payment");
    });
}

/// A forwarding proxy cannot relay a genuine payment's guard proof and receive the purse's credit
/// capability: the proof names the genuine payment facet, and the purse delegates credit to that
/// responder, never to the proxy. The relayed genuine payment is consumed and the purse credited
/// exactly once; the proxy's own `deposit` arm never runs.
#[test]
fn a_relaying_fake_payment_cannot_steal_purse_credit() {
    with_big_stack(async {
        let script = r#"new kitCh in {
          @ERTP!("makeIssuerKit", "RELAY", "nat", *kitCh) |
          for (@(brand, mint, issuer) <- kitCh) {
            new amCh in {
              @issuer!("getAmountMath", *amCh) |
              for (@(true, am) <- amCh) {
                new aCh in {
                  @am!("make", brand, 7, *aCh) |
                  for (@(true, amount) <- aCh) {
                    new mCh, pCh in {
                      @mint!("mintPayment", amount, *mCh) |
                      @issuer!("makeEmptyPurse", *pCh) |
                      for (@(true, genuinePay) <- mCh & @(true, purse) <- pCh) {
                        new fake, dCh in {
                          contract fake(@"verify", @expectedBrand, @nonce, @reply) = {
                            @genuinePay!("verify", expectedBrand, nonce, reply)
                          } |
                          contract fake(@"deposit", @credit, ret) = {
                            @"fake-credit-called"!(true) |
                            new rch in {
                              @credit!(brand, 1000000, *rch) |
                              for (@r <- rch) { ret!((true, 1000000)) }
                            }
                          } |
                          @purse!("deposit", *fake, *dCh) |
                          for (@r <- dCh) {
                            @"relay-deposit"!(r) |
                            new bc, lc in {
                              @purse!("getCurrentAmount", *bc) |
                              @issuer!("isLive", genuinePay, *lc) |
                              for (@b <- bc) { @"relay-balance"!(b) } |
                              for (@l <- lc) { @"relay-live"!(l) }
                            }
                          }
                        }
                      }
                    }
                  }
                }
              }
            }
          }
        }"#;
        let rm = play_blessed(&[script]).await;
        assert_eq!(answered_number(&rm, "relay-deposit").await, 7);
        assert_eq!(answered_number(&rm, "relay-balance").await, 7);
        assert!(
            read(&rm, "fake-credit-called").await.is_empty(),
            "the forwarding proxy must never receive the purse's credit capability"
        );
        assert!(!answered_boolean(&rm, "relay-live").await);
    });
}

/// The issuer's aggregate set and copyBag capacity uses the canonical amount bounds. Minting the
/// first 256 members succeeds; the next disjoint element/label is refused by the bounded aggregate
/// representation rather than silently growing an unbounded issuer cell.
#[test]
fn an_issuer_capacity_refuses_the_element_past_the_aggregate_bound() {
    with_big_stack(async {
        let set_elements = (0..256)
            .map(|i| format!("\"s{i}\""))
            .collect::<Vec<_>>()
            .join(", ");
        let set_template = r#"new kitCh in {
          @ERTP!("makeIssuerKit", "CAPSET", "set", *kitCh) |
          for (@(brand, mint, issuer) <- kitCh) {
            new amCh in {
              @issuer!("getAmountMath", *amCh) |
              for (@(true, am) <- amCh) {
                new aCh, bCh in {
                  @am!("make", brand, Set(SET_ELEMENTS), *aCh) |
                  @am!("make", brand, Set("extra"), *bCh) |
                  for (@(true, amountA) <- aCh & @(true, amountB) <- bCh) {
                    new m1 in {
                      @mint!("mintPayment", amountA, *m1) |
                      for (@(true, _payA) <- m1) {
                        new m2 in {
                          @mint!("mintPayment", amountB, *m2) |
                          for (@r2 <- m2) { @"set-second"!(r2) }
                        }
                      }
                    }
                  }
                }
              }
            }
          }
        }"#;
        let set_script = set_template.replace("SET_ELEMENTS", &set_elements);

        let bag_entries = (0..256)
            .map(|i| format!("\"b{i}\": 1"))
            .collect::<Vec<_>>()
            .join(", ");
        let bag_template = r#"new kitCh in {
          @ERTP!("makeIssuerKit", "CAPBAG", "copyBag", *kitCh) |
          for (@(brand, mint, issuer) <- kitCh) {
            new amCh in {
              @issuer!("getAmountMath", *amCh) |
              for (@(true, am) <- amCh) {
                new aCh, bCh in {
                  @am!("make", brand, {BAG_ENTRIES}, *aCh) |
                  @am!("make", brand, {"extra": 1}, *bCh) |
                  for (@(true, amountA) <- aCh & @(true, amountB) <- bCh) {
                    new m1 in {
                      @mint!("mintPayment", amountA, *m1) |
                      for (@(true, _payA) <- m1) {
                        new m2 in {
                          @mint!("mintPayment", amountB, *m2) |
                          for (@r2 <- m2) { @"bag-second"!(r2) }
                        }
                      }
                    }
                  }
                }
              }
            }
          }
        }"#;
        let bag_script = bag_template.replace("BAG_ENTRIES", &bag_entries);

        let rm = play_blessed(&[&set_script, &bag_script]).await;
        assert_eq!(
            refused(&rm, "set-second").await,
            "an ERTP set amount holds at most 256 elements (got 257)"
        );
        assert_eq!(
            refused(&rm, "bag-second").await,
            "an ERTP copyBag amount holds at most 256 labels (got 257)"
        );
    });
}

fn encoded_set_len(labels: &[String]) -> usize {
    let elements = labels
        .iter()
        .map(|label| RhoString::apply(label.clone()))
        .collect();
    let par = from_expr(Expr::ESet(par_set(elements)));
    <Par as Serialize<Par>>::encode(&par).len()
}

fn encoded_bag_len(labels: &[String]) -> usize {
    let kvs = labels
        .iter()
        .map(|label| (RhoString::apply(label.clone()), RhoNumber::apply(1)))
        .collect();
    let par = from_expr(Expr::EMap(par_map(kvs)));
    <Par as Serialize<Par>>::encode(&par).len()
}

/// Find a label set whose canonical set/map encoding has exactly `target` bytes. The 17 labels
/// stay under the per-element/label 1 KiB bound, so this isolates the aggregate 16 KiB boundary.
fn boundary_labels(prefix: &str, target: usize, measure: fn(&[String]) -> usize) -> Vec<String> {
    for fixed_len in [980usize, 975, 970, 965, 960, 955, 950, 945, 940, 935, 930] {
        let base: Vec<String> = (0..16)
            .map(|i| format!("{prefix}{i:02}{}", "x".repeat(fixed_len)))
            .collect();
        let mut lo = 0usize;
        let mut hi = 1000usize;
        while lo < hi {
            let mid = (lo + hi) / 2;
            let mut candidate = base.clone();
            candidate.push(format!("{prefix}16{}", "x".repeat(mid)));
            if measure(&candidate) >= target {
                hi = mid;
            } else {
                lo = mid + 1;
            }
        }
        for k in lo.saturating_sub(2)..=(lo + 2).min(1000) {
            let mut candidate = base.clone();
            candidate.push(format!("{prefix}16{}", "x".repeat(k)));
            if measure(&candidate) == target {
                return candidate;
            }
        }
    }
    panic!("could not construct labels with encoded length {target}");
}

/// Split a full label set into two disjoint parts, both within `limit`, so their canonical union
/// is the original set. Used to make the combined aggregate land exactly on the next byte.
fn split_within_bound(
    labels: &[String],
    measure: fn(&[String]) -> usize,
    limit: usize,
) -> (Vec<String>, Vec<String>) {
    let mut head = labels.to_vec();
    let mut tail = Vec::new();
    while measure(&head) > limit && head.len() > 1 {
        tail.push(head.pop().expect("non-empty head"));
    }
    assert!(
        measure(&head) <= limit,
        "head must fit the per-amount bound"
    );
    assert!(
        measure(&tail) <= limit,
        "tail must fit the per-amount bound"
    );
    assert!(
        !tail.is_empty(),
        "the split must leave a second amount to mint"
    );
    (head, tail)
}

fn set_literal(labels: &[String]) -> String {
    labels
        .iter()
        .map(|label| format!("\"{label}\""))
        .collect::<Vec<_>>()
        .join(", ")
}

fn bag_literal(labels: &[String]) -> String {
    labels
        .iter()
        .map(|label| format!("\"{label}\": 1"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The canonical amount and aggregate representations enforce the 16 KiB encoded-byte boundary:
/// a 16,384-byte amount is accepted and minted; a 16,385-byte amount is refused at construction
/// before a payment exists; and for both Set and CopyBag, minting two disjoint valid amounts whose
/// combined canonical aggregate is exactly 16,385 bytes is refused with `got 16385`. The accepted
/// 16,384-byte payment burns back to its exact original contents. Re-minting the previously refused
/// small amount succeeds after that burn; for Set this also shows the refused element was not left
/// in issuance, while CopyBag counts are additive and that re-mint is not claimed to prove the
/// rejected counts were absent.
#[test]
fn an_issuer_capacity_enforces_the_exact_aggregate_byte_bound() {
    with_big_stack(async {
        let set_ok = boundary_labels("s", 16_384, encoded_set_len);
        let set_over = boundary_labels("o", 16_385, encoded_set_len);
        let bag_ok = boundary_labels("b", 16_384, encoded_bag_len);
        let bag_over = boundary_labels("c", 16_385, encoded_bag_len);
        assert_eq!(encoded_set_len(&set_ok), 16_384);
        assert_eq!(encoded_set_len(&set_over), 16_385);
        assert_eq!(encoded_bag_len(&bag_ok), 16_384);
        assert_eq!(encoded_bag_len(&bag_over), 16_385);
        let (set_head, set_tail) = split_within_bound(&set_over, encoded_set_len, 16_384);
        let (bag_head, bag_tail) = split_within_bound(&bag_over, encoded_bag_len, 16_384);
        assert_eq!(encoded_set_len(&set_over), 16_385);
        assert_eq!(encoded_bag_len(&bag_over), 16_385);

        let set_script = r#"new kitCh in {
          @ERTP!("makeIssuerKit", "BYTESET", "set", *kitCh) |
          for (@(brand, mint, issuer) <- kitCh) {
            new amCh in {
              @issuer!("getAmountMath", *amCh) |
              for (@(true, am) <- amCh) {
                new aCh, bCh in {
                  @am!("make", brand, Set(SET_FIRST), *aCh) |
                  @am!("make", brand, Set("z"), *bCh) |
                  for (@(true, amountA) <- aCh & @(true, amountB) <- bCh) {
                    new m1 in {
                      @mint!("mintPayment", amountA, *m1) |
                      for (@(true, payA) <- m1) {
                        new m2 in {
                          @mint!("mintPayment", amountB, *m2) |
                          for (@r2 <- m2) {
                            @"set-byte"!(r2) |
                            new burnCh in {
                              @issuer!("burn", payA, *burnCh) |
                              for (@br <- burnCh) {
                                @"set-burned"!(br) |
                                new m3 in {
                                  @mint!("mintPayment", amountB, *m3) |
                                  for (@r3 <- m3) { @"set-after-burn"!(r3) }
                                }
                              }
                            }
                          }
                        }
                      }
                    }
                  }
                }
              }
            }
          }
        }"#
        .replace("SET_FIRST", &set_literal(&set_ok));
        let set_over_script = r#"new kitCh in {
          @ERTP!("makeIssuerKit", "BYTESETOVER", "set", *kitCh) |
          for (@(brand, mint, issuer) <- kitCh) {
            new amCh in {
              @issuer!("getAmountMath", *amCh) |
              for (@(true, am) <- amCh) {
                new aCh in {
                  @am!("make", brand, Set(SET_OVER), *aCh) |
                  for (@(true, amount) <- aCh) {
                    new m1 in {
                      @mint!("mintPayment", amount, *m1) |
                      for (@r <- m1) { @"set-over"!(r) }
                    }
                  }
                }
              }
            }
          }
        }"#
        .replace("SET_OVER", &set_literal(&set_over));

        let bag_script = r#"new kitCh in {
          @ERTP!("makeIssuerKit", "BYTEBAG", "copyBag", *kitCh) |
          for (@(brand, mint, issuer) <- kitCh) {
            new amCh in {
              @issuer!("getAmountMath", *amCh) |
              for (@(true, am) <- amCh) {
                new aCh, bCh in {
                  @am!("make", brand, {BAG_FIRST}, *aCh) |
                  @am!("make", brand, {"z": 1}, *bCh) |
                  for (@(true, amountA) <- aCh & @(true, amountB) <- bCh) {
                    new m1 in {
                      @mint!("mintPayment", amountA, *m1) |
                      for (@(true, payA) <- m1) {
                        new m2 in {
                          @mint!("mintPayment", amountB, *m2) |
                          for (@r2 <- m2) {
                            @"bag-byte"!(r2) |
                            new burnCh in {
                              @issuer!("burn", payA, *burnCh) |
                              for (@br <- burnCh) {
                                @"bag-burned"!(br) |
                                new m3 in {
                                  @mint!("mintPayment", amountB, *m3) |
                                  for (@r3 <- m3) { @"bag-after-burn"!(r3) }
                                }
                              }
                            }
                          }
                        }
                      }
                    }
                  }
                }
              }
            }
          }
        }"#
        .replace("BAG_FIRST", &bag_literal(&bag_ok));
        let bag_over_script = r#"new kitCh in {
          @ERTP!("makeIssuerKit", "BYTEBAGOVER", "copyBag", *kitCh) |
          for (@(brand, mint, issuer) <- kitCh) {
            new amCh in {
              @issuer!("getAmountMath", *amCh) |
              for (@(true, am) <- amCh) {
                new aCh in {
                  @am!("make", brand, {BAG_OVER}, *aCh) |
                  for (@(true, amount) <- aCh) {
                    new m1 in {
                      @mint!("mintPayment", amount, *m1) |
                      for (@r <- m1) { @"bag-over"!(r) }
                    }
                  }
                }
              }
            }
          }
        }"#
        .replace("BAG_OVER", &bag_literal(&bag_over));

        let set_union_script = r#"new kitCh in {
          @ERTP!("makeIssuerKit", "BYTESETUNION", "set", *kitCh) |
          for (@(brand, mint, issuer) <- kitCh) {
            new amCh in {
              @issuer!("getAmountMath", *amCh) |
              for (@(true, am) <- amCh) {
                new aCh, bCh in {
                  @am!("make", brand, Set(SET_HEAD), *aCh) |
                  @am!("make", brand, Set(SET_TAIL), *bCh) |
                  for (@(true, amountA) <- aCh & @(true, amountB) <- bCh) {
                    new m1 in {
                      @mint!("mintPayment", amountA, *m1) |
                      for (@(true, _) <- m1) {
                        new m2 in {
                          @mint!("mintPayment", amountB, *m2) |
                          for (@r <- m2) { @"set-union-refused"!(r) }
                        }
                      }
                    }
                  }
                }
              }
            }
          }
        }"#
        .replace("SET_HEAD", &set_literal(&set_head))
        .replace("SET_TAIL", &set_literal(&set_tail));
        let bag_union_script = r#"new kitCh in {
          @ERTP!("makeIssuerKit", "BYTEBAGUNION", "copyBag", *kitCh) |
          for (@(brand, mint, issuer) <- kitCh) {
            new amCh in {
              @issuer!("getAmountMath", *amCh) |
              for (@(true, am) <- amCh) {
                new aCh, bCh in {
                  @am!("make", brand, {BAG_HEAD}, *aCh) |
                  @am!("make", brand, {BAG_TAIL}, *bCh) |
                  for (@(true, amountA) <- aCh & @(true, amountB) <- bCh) {
                    new m1 in {
                      @mint!("mintPayment", amountA, *m1) |
                      for (@(true, _) <- m1) {
                        new m2 in {
                          @mint!("mintPayment", amountB, *m2) |
                          for (@r <- m2) { @"bag-union-refused"!(r) }
                        }
                      }
                    }
                  }
                }
              }
            }
          }
        }"#
        .replace("BAG_HEAD", &bag_literal(&bag_head))
        .replace("BAG_TAIL", &bag_literal(&bag_tail));

        let rm = play_blessed(&[
            &set_script,
            &bag_script,
            &set_union_script,
            &bag_union_script,
        ])
        .await;
        let set_reason = refused(&rm, "set-byte").await;
        assert!(
            set_reason.starts_with("an ERTP set amount is at most 16384 bytes (got "),
            "unexpected set byte refusal: {set_reason}"
        );
        let (_, burned_labels) = answered_set(&rm, "set-burned").await;
        let mut expected_labels = set_ok.clone();
        expected_labels.sort();
        assert_eq!(burned_labels, expected_labels);
        let after_set = value(&rm, "set-after-burn").await;
        assert_capability(
            &after_set,
            "the set payment minted after burning the preserved amount",
        );
        let bag_reason = refused(&rm, "bag-byte").await;
        assert!(
            bag_reason.starts_with("an ERTP copyBag amount is at most 16384 bytes (got "),
            "unexpected copyBag byte refusal: {bag_reason}"
        );
        let (_, burned_bag) = answered_bag(&rm, "bag-burned").await;
        let expected_bag: BTreeMap<String, i64> =
            bag_ok.iter().map(|label| (label.clone(), 1)).collect();
        assert_eq!(burned_bag, expected_bag);
        let after_bag = value(&rm, "bag-after-burn").await;
        assert_capability(
            &after_bag,
            "the copyBag payment minted after burning the preserved amount",
        );
        // This checks the preserved payment's contents and a later mint. CopyBag counts are
        // additive, so it does not by itself prove the rejected aggregate mint left no counts.
        let set_union_reason = refused(&rm, "set-union-refused").await;
        assert_eq!(
            set_union_reason, "an ERTP set amount is at most 16384 bytes (got 16385)",
            "the combined Set aggregate must refuse at exactly 16,385 bytes"
        );
        let bag_union_reason = refused(&rm, "bag-union-refused").await;
        assert_eq!(
            bag_union_reason, "an ERTP copyBag amount is at most 16384 bytes (got 16385)",
            "the combined CopyBag aggregate must refuse at exactly 16,385 bytes"
        );
        let (_rm, over_verdicts) = play_blessed_report(&[&set_over_script, &bag_over_script]).await;
        assert_eq!(over_verdicts.len(), 2, "two over-bound probes ran");
        let set_over_failure = over_verdicts[0]
            .as_ref()
            .expect("the 16,385-byte set amount must be refused before a payment exists");
        assert!(
            set_over_failure.contains("an ERTP set amount is at most 16384 bytes (got 16385)"),
            "unexpected over-bound set verdict: {set_over_failure}"
        );
        let bag_over_failure = over_verdicts[1]
            .as_ref()
            .expect("the 16,385-byte copyBag amount must be refused before a payment exists");
        assert!(
            bag_over_failure.contains("an ERTP copyBag amount is at most 16384 bytes (got 16385)"),
            "unexpected over-bound copyBag verdict: {bag_over_failure}"
        );
    });
}

/// A payment that has been spent stays spent after the block commits: its amount query
/// refuses as consumed and its liveness is false. The authentication is the payment's
/// guard-keyed proof, not a retained native registry leaf.
#[test]
fn a_spent_payment_refuses_amount_and_liveness_after_commit() {
    with_big_stack(async {
        let script = r#"new kitCh in {
          @ERTP!("makeIssuerKit", "COMMITTED", "nat", *kitCh) |
          for (@(brand, mint, issuer) <- kitCh) {
            new amCh in {
              @issuer!("getAmountMath", *amCh) |
              for (@(true, am) <- amCh) {
                new aCh in {
                  @am!("make", brand, 1, *aCh) |
                  for (@(true, amount) <- aCh) {
                    new mCh in {
                      @mint!("mintPayment", amount, *mCh) |
                      for (@(true, pay) <- mCh) {
                        new pCh in {
                          @issuer!("makeEmptyPurse", *pCh) |
                          for (@(true, purse) <- pCh) {
                            new dCh in {
                              @purse!("deposit", pay, *dCh) |
                              for (@(true, _) <- dCh) {
                                new lCh, aCh2, tCh in {
                                  @issuer!("isLive", pay, *lCh) |
                                  @issuer!("getAmountOf", pay, *aCh2) |
                                  @pay!("getLedgerToken", *tCh) |
                                  for (@lr <- lCh) { @"spent-live"!(lr) } |
                                  for (@ar <- aCh2) { @"spent-amount"!(ar) } |
                                  for (@(true, token) <- tCh) { @"pay-token"!(token) }
                                }
                              }
                            }
                          }
                        }
                      }
                    }
                  }
                }
              }
            }
          }
        }"#;
        let rm = play_blessed(&[script]).await;
        assert!(!answered_boolean(&rm, "spent-live").await);
        assert_eq!(
            refused(&rm, "spent-amount").await,
            "that payment has already been consumed"
        );
        let token = one(&rm, "pay-token").await;
        assert!(
            RhoName::unapply(&token).is_some(),
            "the payment ledger token must be an unforgeable capability: {token:?}"
        );
    });
}
