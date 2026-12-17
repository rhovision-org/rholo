//! **The ERTP object API** — `casper/src/genesis/resources/ERTP.rho` over the native issuer ledger
//! (`rho:rchain:ertp:ledger`, W2.1). Issue #249, condition 3.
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
use rchain_crypto::hash::blake2b256;
use rchain_crypto::hash::blake2b512_random::Blake2b512Random;
use rchain_crypto::private_key::PrivateKey;
use rchain_crypto::signatures::secp256k1::Secp256k1;
use rchain_crypto::signatures::signatures_alg::SignaturesAlg;
use rchain_models::ast::{Expr, Par};
use rchain_models::casper::protocol::casper_message::{DeployData, SignedDeployData};
use rchain_models::par_ops::from_expr;
use rchain_models::rholang::RhoType::{
    RhoBoolean, RhoMap, RhoName, RhoNumber, RhoSet, RhoString, RhoTupleN,
};
use rchain_models::sorted::SortedProc;
use rchain_rholang::native_state::PosGenesis;
use rchain_rholang::system_processes::BlockData;
use rchain_shared::refined::NonNegI64;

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
    play_contract(ERTP_RHO, bodies).await
}

async fn play_contract(source: &str, bodies: &[&str]) -> RuntimeManager {
    let mut terms = vec![deploy_signed_by(source, ERTP_SEED)];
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
async fn answered_number(rm: &RuntimeManager, tag: &str) -> i64 {
    let v = value(rm, tag).await;
    RhoNumber::unapply(&v).unwrap_or_else(|| panic!("`{tag}` must answer an Int: {v:?}"))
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
        assert_eq!(answered_number(&rm, "get-value").await, 5);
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
    play_rev_contract(ERTP_RHO, bodies).await
}

async fn play_rev_contract(
    source: &str,
    bodies: &[String],
) -> (RuntimeManager, Vec<Option<String>>) {
    let (rm, genesis_post, verdicts) = play_and_report(
        &[deploy_signed_by(source, ERTP_SEED)],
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
    (rm, verdicts)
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
/// The authority is a Rust constant (`system_processes.rs::rev_authority`) that is **never replied
/// on any channel**. It is safe to hardcode for one reason, and this test is where that reason is
/// measured rather than asserted: no Rholang term can construct a `GPrivate`, so the authority can
/// never be *presented*. A name-shaped forgery — any name the caller does hold — reaches the ledger
/// and is refused there, with a reply.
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
          for (@_ <- mch) { @"rev-issuer-answered-mint"!(true) } |
          // …and the ledger refuses any name but the authority.
          new thief, ret in {
            Ledger!("mint", revBrand, *thief, 1, *ret) |
            for (@mr <- ret) { @"rev-forged-mint"!(mr) }
          }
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
        assert_eq!(
            refused(&rm, "rev-forged-mint").await,
            "only the name that registered the brand may mint it",
            "a forged authority must not mint REV"
        );
    });
}

/// **A forged authority that is not a name at all is refused too — by failing the deploy.**
///
/// One driver per spelling, because each refusal is a *deploy* refusal and would otherwise poison the
/// reporting deploy's tags. The message is the point: "an unforgeable name" is the gate that makes a
/// hardcoded authority safe, and it is a refusal — the deploy is not accepted and no state moves —
/// rather than a crash or, worse, a silent no-op.
#[test]
fn a_rev_mint_whose_authority_is_not_a_name_is_refused() {
    with_big_stack(async {
        // A byte array, a string that *names* the authority, `Nil`, and an empty list — four ways a
        // caller might try to spell a name it does not have.
        let spellings: &[(&str, &str)] = &[
            ("byte-array-shaped", "[1, 2, 3]"),
            ("string-shaped", "\"rchain:rev:authority\""),
            ("Nil", "Nil"),
            ("list-shaped", "[]"),
        ];
        let drivers: Vec<String> = spellings
            .iter()
            .map(|(_, spelling)| {
                format!(
                    r#"new Ledger(`rho:rchain:ertp:ledger`), bch, ret in {{
                         Ledger!("revBrand", *bch) |
                         for (@(true, revBrand) <- bch) {{
                           Ledger!("mint", revBrand, {spelling}, 1, *ret)
                         }}
                       }}"#
                )
            })
            .collect();
        let (_rm, verdicts) = play_rev(&drivers, &[]).await;
        for (i, (label, _)) in spellings.iter().enumerate() {
            let verdict = verdicts
                .get(i + 1)
                .unwrap_or_else(|| panic!("{label}: deploy #{i} must have a verdict"));
            let error = verdict.as_ref().unwrap_or_else(|| {
                panic!("{label}: a mint with a non-name authority must not be accepted")
            });
            assert!(
                error.contains("unforgeable name"),
                "{label}: the refusal must name its reason, got {error}"
            );
        }
    });
}

/// **REV round-trips through the vault boundary: funded in, redeemed out, and the reserve holds
/// exactly what the difference says.**
///
/// `revFund` moves REV from the *caller's own vault* (derived from `deployerId`, never from a
/// supplied address) into the reserve and then credits the purse; `revRedeem` pays a named address
/// out of the reserve and then debits the purse. Both orders are deliberate, and both are checked
/// here against the vault layer read directly: after 10 in and 4 out the funder is down 10, the payee
/// is up 4, and the reserve holds 6 — so a REV holding is **backed**, not conjured.
///
/// The withdrawal at the end moves 2 more out of the purse and is *not* a vault movement: it is an
/// ERTP-internal transfer, which is why the reserve stays at 6.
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

/// **An overlapping set deposit is refused and the payment stays live.** The purse's balance is
/// unchanged and the payment still reports the amount it held; the refusal happens before the
/// ledger consumes the payment.
#[test]
fn a_set_purse_refuses_an_overlapping_deposit_and_keeps_the_payment_live() {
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
                        @"first-deposit"!(dr) |
                        new bCh in {
                          @am!("make", brand, Set("row 2", "row 3"), *bCh) |
                          for (@(true, overlapping) <- bCh) {
                            new p2ch in {
                              @mint!("mintPayment", overlapping, *p2ch) |
                              for (@(true, payment2) <- p2ch) {
                                new dc2 in {
                                  @purse!("deposit", payment2, *dc2) |
                                  for (@dr2 <- dc2) {
                                    @"overlap-deposit"!(dr2) |
                                    new lc in {
                                      @issuer!("isLive", payment2, *lc) |
                                      for (@lr <- lc) {
                                        @"payment2-live"!(lr) |
                                        new gc in {
                                          @issuer!("getAmountOf", payment2, *gc) |
                                          for (@gr <- gc) {
                                            @"payment2-amount"!(gr) |
                                            new bc in {
                                              @purse!("getCurrentAmount", *bc) |
                                              for (@br <- bc) { @"purse-after"!(br) }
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
          }
        }
      }
    }
  }
}
"#])
        .await;

        let (brand, _, _) = kit(&rm, "kit").await;
        let (deposited_brand, deposited) = answered_set(&rm, "first-deposit").await;
        assert_eq!(deposited_brand, brand);
        assert_eq!(deposited, vec!["row 1".to_string(), "row 2".to_string()]);
        let overlap_reason = refused(&rm, "overlap-deposit").await;
        assert_eq!(
            overlap_reason,
            "the sets overlap: adding set amounts is a disjoint union"
        );
        assert!(
            answered_boolean(&rm, "payment2-live").await,
            "a refused deposit must leave the payment live"
        );
        let (amount_brand, amount) = answered_set(&rm, "payment2-amount").await;
        assert_eq!(amount_brand, brand);
        assert_eq!(amount, vec!["row 2".to_string(), "row 3".to_string()]);
        let (purse_brand, purse_after) = answered_set(&rm, "purse-after").await;
        assert_eq!(purse_brand, brand);
        assert_eq!(purse_after, vec!["row 1".to_string(), "row 2".to_string()]);
    });
}

/// **A set purse deposits and withdraws sets, and a consumed payment is not live.** The balance is
/// `(brand, set)` — the kind-discoverable shape the header documents — and `isLive` follows the
/// ledger's liveness bit rather than the holder's mere existence.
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

// An alternative install for the #758 decision. Never replace a registered witness.
const CANDIDATE: &str = include_str!("fixtures/ertp_758.rho");

/// Candidate #758: cap is aggregate across live payments and purses, not per amount.
#[test]
fn nat_kit_caps_total_supply_and_releases_capacity_only_after_burn() {
    with_big_stack(async {
        let rm = play_contract(
            CANDIDATE,
            &[r#"
new k in {
  @ERTP!("makeIssuerKit", *k) |
  for (@(brand, mint, issuer) <- k) {
    new p in {
      @mint!("mintPayment", (brand, 9223372036854775807), *p) |
      for (@(true, payment) <- p) {
        new cap, purseCh in {
          @mint!("mintPayment", (brand, 1), *cap) |
          for (@r <- cap) {
            @"cap-refused"!(r) |
            @issuer!("makeEmptyPurse", *purseCh)
          } |

          for (@(true, purse) <- purseCh) {
            new d in {
              @purse!("deposit", payment, *d) |
              for (@r <- d) {
                @"at-cap"!(r) |
                new cap2, w in {
                  @mint!("mintPayment", (brand, 1), *cap2) |
                  for (@r2 <- cap2) {
                    @"cap-held"!(r2) |
                    @purse!("withdraw", (brand, 9223372036854775807), *w) |
                    for (@(true, withdrawn) <- w) {
                    new b in {
                      @issuer!("burn", withdrawn, *b) |
                      for (@burned <- b) {
                        @"cap-burned"!(burned) |
                        new again in {
                          @mint!("mintPayment", (brand, 9223372036854775807), *again) |
                          for (@r3 <- again) { @"capacity-reopened"!(r3) }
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
"#],
        )
        .await;
        assert_eq!(
            refused(&rm, "cap-refused").await,
            "aggregate supply limit exceeded"
        );
        assert_eq!(
            refused(&rm, "cap-held").await,
            "aggregate supply limit exceeded"
        );
        assert_eq!(answered_number(&rm, "at-cap").await, i64::MAX);
        assert_eq!(answered_amount(&rm, "cap-burned").await.1, i64::MAX);
        assert_capability(
            &value(&rm, "capacity-reopened").await,
            "replacement payment",
        );
    });
}

/// Candidate #758: a zero-valued payment is still a linear live right.
#[test]
fn nat_zero_payment_is_consumed_once() {
    with_big_stack(async {
        let rm = play_contract(
            CANDIDATE,
            &[r#"
new k in {
  @ERTP!("makeIssuerKit", *k) |
  for (@(brand, mint, issuer) <- k) {
    new p, q in {
      @mint!("mintPayment", (brand, 0), *p) |
      @issuer!("makeEmptyPurse", *q) |
      for (@(true, payment) <- p & @(true, purse) <- q) {
        new before in {
          @issuer!("isLive", payment, *before) |
          for (@l <- before) {
            @"zero-live-before"!(l) |
            new d in {
              @purse!("deposit", payment, *d) |
              for (@r <- d) {
                @"zero-first"!(r) |
                new after, again in {
                  @issuer!("isLive", payment, *after) |
                  for (@l2 <- after) { @"zero-live-after"!(l2) } |
                  @purse!("deposit", payment, *again) |
                  for (@r2 <- again) { @"zero-second"!(r2) }
                }
              }
            }
          }
        }
      }
    }
  }
}
"#],
        )
        .await;
        assert!(answered_boolean(&rm, "zero-live-before").await);
        assert_eq!(answered_number(&rm, "zero-first").await, 0);
        assert!(!answered_boolean(&rm, "zero-live-after").await);
        assert_eq!(
            refused(&rm, "zero-second").await,
            "that payment has already been deposited"
        );
    });
}

/// #758 comparison: an ordinary Nat issuer changes its own holdings without
/// changing the observed REV purse, reserve, or funded vault.
/// Full enumeration is intentionally tested separately on an uncheckpointed store.
#[test]
fn rho_nat_issuer_is_independent_of_native_rev_backing() {
    with_big_stack(async {
        let fund = r#"
new deployerId(`rho:rchain:deployerId`), r in {
  @ERTP!("getRevIssuer", *r) |
  for (@(brand, issuer) <- r) {
    new p in {
      @issuer!("makeEmptyPurse", *p) |
      for (@(true, purse) <- p) {
        new f in {
          @purse!("revFund", *deployerId, 10, *f) |
          for (@x <- f) {
            @"boundary-funded"!(x) |
            @"boundary-rev-purse"!(purse)
          }
        }
      }
    }
  }
}
"#
        .to_string();
        let nat = r#"
new k in {
  @ERTP!("makeIssuerKit", *k) |
  for (@(brand, mint, issuer) <- k) {
    @"boundary-nat-brand"!(brand) |
    new p, q in {
      @mint!("mintPayment", (brand, 7), *p) |
      @issuer!("makeEmptyPurse", *q) |
      for (@(true, payment) <- p & @(true, purse) <- q) {
        new d in {
          @purse!("deposit", payment, *d) |
          for (@x <- d) { @"boundary-nat"!(x) }
        }
      }
    }
  }
}
"#
        .to_string();
        let observe = r#"
for (@purse <- @"boundary-rev-purse") {
  new balance in {
    @purse!("getCurrentAmount", *balance) |
    for (@x <- balance) { @"boundary-rev-after-nat"!(x) }
  }
}
"#
        .to_string();
        let (rm, verdicts) = play_rev_contract(CANDIDATE, &[fund, nat, observe]).await;
        for (i, verdict) in verdicts.iter().enumerate() {
            assert!(verdict.is_none(), "deploy #{i} failed: {verdict:?}");
        }
        assert_eq!(answered_number(&rm, "boundary-funded").await, 10);
        assert_eq!(answered_number(&rm, "boundary-nat").await, 7);
        let native =
            rchain_rholang::native_state::NativeSystemState::new(rm.runtime().native_store());
        let nat_brand = one(&rm, "boundary-nat-brand").await;
        let brand = &RhoName::unapply(&nat_brand)
            .expect("candidate Nat brand")
            .id;
        assert_ne!(*brand, rchain_rholang::system_processes::rev_brand());
        assert_eq!(answered_number(&rm, "boundary-rev-after-nat").await, 10);
        assert_eq!(reserve_balance(&rm).await, 10);
        assert_eq!(
            vault_balance(&rm, &rev_deployer_vault().rev_address.to_base58()).await,
            90
        );

        // A history-backed store supports keyed reads, not complete enumeration.
        // Both instruments must fail closed; this does not enumerate Nat holdings.
        let claim_error = native.ertp_total_value(brand).await.unwrap_err();
        assert!(claim_error.contains("base history"), "{claim_error}");
        let vault_error = native.total_value().await.unwrap_err();
        assert!(vault_error.contains("base history"), "{vault_error}");
    });
}

/// The test-only issuer explicitly refuses the asset kinds deferred by #758.
#[test]
fn candidate_issuer_refuses_deferred_asset_kinds() {
    with_big_stack(async {
        let rm = play_contract(
            CANDIDATE,
            &[r#"
new s, b, c in {
  @ERTP!("makeIssuerKit", "Tickets", "set", *s) |
  for (@x <- s) { @"narrow-set"!(x) } |
  @ERTP!("makeIssuerKit", "Tickets", "copyBag", *b) |
  for (@x <- b) { @"narrow-bag"!(x) } |
  @ERTP!("makeIssuerKit", "Tickets", "copySet", *c) |
  for (@x <- c) { @"narrow-copyset"!(x) }
}
"#],
        )
        .await;
        for tag in ["narrow-set", "narrow-bag", "narrow-copyset"] {
            assert_eq!(
                refused(&rm, tag).await,
                "unsupported asset kind (supported: nat)"
            );
        }
    });
}

/// #758: independently initialized runtimes agree on the committed roots,
/// and play/replay plus resets preserve the observed Nat lifecycle.
#[test]
fn nat_issuer_roots_and_observations_survive_replay_and_reset() {
    with_big_stack(async {
        use std::collections::BTreeMap;
        let terms = [
            r#"
new k in {
  @ERTP!("makeIssuerKit", *k) |
  for (@(brand, mint, issuer) <- k) {
    new p, q in {
      @mint!("mintPayment", (brand, 7), *p) |
      @issuer!("makeEmptyPurse", *q) |
      for (@(true, payment) <- p & @(true, purse) <- q) {
        @"replay-fixture-1"!((purse, payment, issuer)) |
        @"replay-created"!(true)
      }
    }
  }
}
"#,
            r#"
for (@(purse, payment, issuer) <- @"replay-fixture-1") {
  new d in {
    @purse!("deposit", payment, *d) |
    for (@r <- d) {
      @"replay-deposit"!(r) |
      @"replay-fixture-2"!((purse, payment, issuer))
    }
  }
}
"#,
            r#"
for (@(purse, payment, issuer) <- @"replay-fixture-2") {
  new balance, live in {
    @purse!("getCurrentAmount", *balance) |
    @issuer!("isLive", payment, *live) |
    for (@b <- balance) { @"replay-balance"!(b) } |
    for (@l <- live) { @"replay-live"!(l) }
  }
}
"#,
        ];
        let mut histories = Vec::new();
        for replica in 0..2 {
            let (rm, genesis, verdicts) = play_and_report(
                &[deploy_signed_by(CANDIDATE, ERTP_SEED)],
                &[rev_deployer_vault()],
            )
            .await;
            assert_eq!(verdicts, vec![None]);
            let mut pre = genesis;
            let mut roots = vec![pre.clone()];
            for (i, term) in terms.iter().enumerate() {
                rm.runtime()
                    .reset(pre.clone())
                    .await
                    .expect("reset to committed pre-state");
                let rand = Blake2b512Random::from_init(&[31 + i as u8; 32]);
                let fringe = common::fringe_state(1);
                let (post, users, systems) = rm
                    .compute_state(
                        &pre,
                        &[deploy_signed_by_at(
                            &driver_by(&ertp_uri(), term, REV_SEED).data.term,
                            REV_SEED,
                            0,
                        )],
                        &[],
                        &rand,
                        BlockData::empty(),
                        &fringe,
                    )
                    .await
                    .expect("play");
                assert_eq!(users.len(), 1);
                assert!(
                    users[0].eval_result.succeeded(),
                    "{:?}",
                    users[0].eval_result.errors
                );
                assert!(
                    !users[0].deploy.is_failed,
                    "replica {replica} step {i}: {:?}",
                    users[0].deploy.system_deploy_error
                );
                assert!(users[0].deploy.system_deploy_error.is_none());
                assert_ne!(post, pre, "each fixture block must change the state");
                let processed: Vec<_> = users.into_iter().map(|r| r.deploy).collect();
                let processed_sys: Vec<_> = systems.into_iter().map(|r| r.deploy).collect();
                let (replayed, _) = rm
                    .replay_compute_state(
                        &pre,
                        &processed,
                        &processed_sys,
                        &rand,
                        BlockData::empty(),
                        &fringe,
                        &BTreeMap::new(),
                        true,
                        &PosGenesis::default(),
                        &[],
                    )
                    .await
                    .expect("replay");
                assert_eq!(post, replayed, "replica {replica} step {i}");
                println!(
                    "ERTP_REPLAY_ROOT replica={replica} step={i} root={}",
                    post.to_hex()
                );
                rm.runtime()
                    .reset(post.clone())
                    .await
                    .expect("reset to committed post-state");
                match i {
                    0 => assert!(boolean(&rm, "replay-created").await),
                    1 => assert_eq!(answered_number(&rm, "replay-deposit").await, 7),
                    2 => {
                        assert_eq!(answered_number(&rm, "replay-balance").await, 7);
                        assert!(!answered_boolean(&rm, "replay-live").await);
                    }
                    _ => unreachable!(),
                }
                roots.push(post.clone());
                pre = post;
            }
            // The runtime is at the newest root here. First establish that its
            // future observations are present: this is the no-op reset control.
            assert_eq!(answered_number(&rm, "replay-balance").await, 7);
            assert!(!answered_boolean(&rm, "replay-live").await);
            for (index, root) in roots
                .iter()
                .enumerate()
                .rev()
                .skip(1)
                .chain(roots.iter().enumerate().skip(1))
            {
                rm.runtime().reset(*root).await.expect("cross-root reset");
                for (tag, introduced) in [
                    ("replay-created", 1usize),
                    ("replay-deposit", 2),
                    ("replay-balance", 3),
                    ("replay-live", 3),
                    ("replay-fixture-1", 1),
                    ("replay-fixture-2", 2),
                ] {
                    let present = match tag {
                        "replay-fixture-1" => index == 1,
                        "replay-fixture-2" => index == 2,
                        _ => index >= introduced,
                    };
                    assert_eq!(
                        read(&rm, tag).await.len(),
                        usize::from(present),
                        "replica {replica}, root {index}, tag {tag}"
                    );
                }
                if index >= 1 {
                    assert!(boolean(&rm, "replay-created").await);
                }
                if index >= 2 {
                    assert_eq!(answered_number(&rm, "replay-deposit").await, 7);
                }
                if index >= 3 {
                    assert_eq!(answered_number(&rm, "replay-balance").await, 7);
                    assert!(!answered_boolean(&rm, "replay-live").await);
                }
                println!(
                    "ERTP_RESET_759 replica={replica} index={index} root={}",
                    root.to_hex()
                );
            }
            histories.push(roots);
        }
        assert_eq!(
            histories[0], histories[1],
            "independent runtime root histories"
        );
    });
}

/// A payment crosses two independently obtained issuer handles. The destination
/// cannot redeem more than its own balance even when the pool has enough.
#[test]
fn rev_two_lookups_preserve_backing_and_reject_second_spend() {
    with_big_stack(async {
        let fund = r#"
new id(`rho:rchain:deployerId`), r in {
  @ERTP!("getRevIssuer", *r) |
  for (@(brand, issuer) <- r) {
    new p in {
      @issuer!("makeEmptyPurse", *p) |
      for (@(true, left) <- p) {
        new f in {
          @left!("revFund", *id, 10, *f) |
          for (@funded <- f) {
            @"funded"!(funded) |
            new w in {
              @left!("withdraw", (brand, 4), *w) |
              for (@(true, payment) <- w) {
                @"pending-payment"!((left, payment))
              }
            }
          }
        }
      }
    }
  }
}
"#
        .to_string();
        let deposit = r#"
new r in {
  @ERTP!("getRevIssuer", *r) |
  for (@(_, issuer) <- r & @(left, payment) <- @"pending-payment") {
    new p, live in {
      @issuer!("makeEmptyPurse", *p) |
      @issuer!("isLive", payment, *live) |
      for (@(true, right) <- p & @before <- live) {
        @"live-before"!(before) |
        new d in {
          @right!("deposit", payment, *d) |
          for (@credited <- d) {
            @"credited"!(credited) |
            new again, after in {
              @left!("deposit", payment, *again) |
              @issuer!("isLive", payment, *after) |
              for (@duplicate <- again & @spent <- after) {
                @"second"!(duplicate) | @"live-after"!(spent) |
                @"pair"!((left, right))
              }
            }
          }
        }
      }
    }
  }
}
"#
        .to_string();
        let redeem = r#"
for (@(left, right) <- @"pair") {
  new over in {
    @right!("revRedeem", 5, "PAYEE", *over) |
    for (@bad <- over) {
      @"over"!(bad) |
      new ok in {
        @right!("revRedeem", 3, "PAYEE", *ok) |
        for (@paid <- ok) {
          @"paid"!(paid) |
          new a, b in {
            @left!("getCurrentAmount", *a) |
            @right!("getCurrentAmount", *b) |
            for (@x <- a & @y <- b) { @"left"!(x) | @"right"!(y) }
          }
        }
      }
    }
  }
}
"#
        .replace("PAYEE", PAYEE);
        let drivers = [fund, deposit, redeem];
        for (label, source) in [("genesis", ERTP_RHO), ("pooled", CANDIDATE)] {
            let (rm, verdicts) = play_rev_contract(source, &drivers).await;
            assert_eq!(verdicts, vec![None; 3], "{label}");
            assert_eq!(answered_number(&rm, "funded").await, 10);
            assert!(answered_boolean(&rm, "live-before").await);
            assert_eq!(answered_number(&rm, "credited").await, 4);
            assert!(!answered_boolean(&rm, "live-after").await);
            assert_eq!(
                refused(&rm, "second").await,
                "that payment has already been deposited"
            );
            assert_eq!(refused(&rm, "over").await, "insufficient funds");
            assert_eq!(answered_number(&rm, "paid").await, 1);
            let left = answered_number(&rm, "left").await;
            let right = answered_number(&rm, "right").await;
            let reserve = reserve_balance(&rm).await;
            let payee = vault_balance(&rm, PAYEE).await;
            let sender = vault_balance(&rm, &rev_deployer_vault().rev_address.to_base58()).await;
            assert_eq!(
                (left, right, reserve, payee, sender),
                (6, 1, 7, 3, 90),
                "{label}"
            );
            assert_eq!(left + right, reserve);
            assert_eq!(sender + payee + reserve, 100);
        }
    });
}

/// Direct custody has a distinct fourth dependency. No public purse is involved.
#[test]
fn raw_rev_withdraw_splits_a_redeemable_holding() {
    with_big_stack(async {
        let driver = r#"
new ledger(`rho:rchain:ertp:ledger`), id(`rho:rchain:deployerId`), purse, f in {
  ledger!("revFund", *id, 5, *purse, *f) |
  for (@(true, 5) <- f) {
    new w in {
      ledger!("revWithdraw", *purse, 2, *w) |
      for (@(true, part) <- w) {
        new rd in {
          ledger!("revRedeem", part, 2, "PAYEE", *rd) |
          for (@paid <- rd) {
            @"split-paid"!(paid) |
            new repeat in {
              ledger!("revRedeem", part, 2, "PAYEE", *repeat) |
              for (@bad <- repeat) { @"split-again"!(bad) }
            }
          }
        }
      }
    }
  }
}
"#
        .replace("PAYEE", PAYEE);
        let (rm, verdicts) = play_rev_contract(CANDIDATE, &[driver]).await;
        assert_eq!(verdicts, vec![None]);
        assert_eq!(answered_number(&rm, "split-paid").await, 0);
        assert_eq!(refused(&rm, "split-again").await, "insufficient funds");
        assert_eq!(vault_balance(&rm, PAYEE).await, 2);
        assert_eq!(reserve_balance(&rm).await, 3);
        assert_eq!(
            vault_balance(&rm, &rev_deployer_vault().rev_address.to_base58()).await,
            95
        );
    });
}

#[path = "ertp_refinement_759/mod.rs"]
mod refinement_759;

#[path = "ertp_enumeration_759/mod.rs"]
mod enumeration_759;

#[path = "ertp_compatibility_759/mod.rs"]
mod compatibility_759;

/// Baseline corpus for one existing operation only. Tests the production genesis alias, not CANDIDATE.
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
    assert!(rows.iter().any(|r| r.2.is_some()));
    assert!(rows.iter().any(|r| r.2.is_none()));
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

/// Sequential Nat custody and payment liveness through the shipped genesis alias.
/// The emitted trace does not stand in for REV, cross-brand, merge or crash-atomicity laws.
#[test]
fn lean_ertp_nat_transfer_corpus() {
    let mut seen = std::collections::BTreeSet::new();
    let rows: Vec<_> = include_str!("../../spec/conformance/ertp-nat-transfer.tsv")
        .lines()
        .map(|line| {
            let f: Vec<_> = line.split('\t').collect();
            assert_eq!(f.len(), 8, "invalid trace row: {line}");
            assert_eq!(f[0], "ertp-nat-transfer");
            let vals: Vec<i64> = f[1..5]
                .iter()
                .map(|n| n.parse().expect("trace amount is a Rholang Int"))
                .collect();
            assert!(vals.iter().all(|n| *n >= 0));
            assert!(vals[1] > 0 && vals[1] <= vals[0]);
            assert!(seen.insert((vals[0], vals[1])));
            let live_before = f[5].parse::<bool>().expect("valid before-liveness");
            let live_after = f[6].parse::<bool>().expect("valid after-liveness");
            assert_eq!(
                f[7], "refused",
                "a consumed payment cannot be deposited again"
            );
            (vals[0], vals[1], vals[2], vals[3], live_before, live_after)
        })
        .collect();
    assert_eq!(
        rows.len(),
        3,
        "the emitted case count is part of this witness"
    );
    let create = r#"
new kitCh in {
  @ERTP!("makeIssuerKit", *kitCh) |
  for (@(brand, mint, issuer) <- kitCh) {
    new leftCh, rightCh, initCh in {
      @issuer!("makeEmptyPurse", *leftCh) |
      @issuer!("makeEmptyPurse", *rightCh) |
      @mint!("mintPayment", (brand, ISSUED), *initCh) |
      for (@(true, left) <- leftCh & @(true, right) <- rightCh & @(true, initial) <- initCh) {
        new seedCh in {
          @left!("deposit", initial, *seedCh) |
          for (@seed <- seedCh) {
            @"TRACE-seed"!(seed) |
            new outCh in {
              @left!("withdraw", (brand, MOVED), *outCh) |
              for (@(true, pay) <- outCh) {
                @"TRACE-same-id"!(pay == initial) |
                @"TRACE-pending"!((issuer, left, right, pay))
              }
            }
          }
        }
      }
    }
  }
}
"#;
    let finish = r#"
for (@(issuer, left, right, pay) <- @"TRACE-pending") {
  new liveCh, amtCh in {
    @issuer!("isLive", pay, *liveCh) |
    @issuer!("getAmountOf", pay, *amtCh) |
    for (@live <- liveCh & @amt <- amtCh) {
      @"TRACE-before"!(live) | @"TRACE-amount"!(amt) |
      new depositCh in {
        @right!("deposit", pay, *depositCh) |
        for (@result <- depositCh) {
          @"TRACE-deposit"!(result) |
          new secondCh in {
            @left!("deposit", pay, *secondCh) |
            for (@second <- secondCh) {
              @"TRACE-second"!(second) |
              new afterCh, leftCh, rightCh in {
                @issuer!("isLive", pay, *afterCh) |
                @left!("getCurrentAmount", *leftCh) |
                @right!("getCurrentAmount", *rightCh) |
                for (@after <- afterCh & @leftAmt <- leftCh & @rightAmt <- rightCh) {
                  @"TRACE-after"!(after) | @"TRACE-left"!(leftAmt) | @"TRACE-right"!(rightAmt)
                }
              }
            }
          }
        }
      }
    }
  }
}
"#;
    let mut bodies = Vec::new();
    for (i, (issued, moved, _, _, _, _)) in rows.iter().enumerate() {
        let tag = format!("nat-transfer-{i}");
        bodies.push(
            create
                .replace("TRACE", &tag)
                .replace("ISSUED", &issued.to_string())
                .replace("MOVED", &moved.to_string()),
        );
        bodies.push(finish.replace("TRACE", &tag));
    }
    with_big_stack(async move {
        let refs: Vec<&str> = bodies.iter().map(String::as_str).collect();
        let rm = play_blessed(&refs).await;
        for (i, (issued, moved, left, right, before, after)) in rows.into_iter().enumerate() {
            let tag = |field: &str| format!("nat-transfer-{i}-{field}");
            assert_eq!(answered_number(&rm, &tag("seed")).await, issued);
            assert!(
                !boolean(&rm, &tag("same-id")).await,
                "withdrawal must return a fresh payment"
            );
            assert_eq!(answered_number(&rm, &tag("amount")).await, moved);
            assert_eq!(answered_boolean(&rm, &tag("before")).await, before);
            assert_eq!(answered_number(&rm, &tag("deposit")).await, moved);
            assert_eq!(
                refused(&rm, &tag("second")).await,
                "that payment has already been deposited"
            );
            assert_eq!(answered_boolean(&rm, &tag("after")).await, after);
            let got_left = answered_number(&rm, &tag("left")).await;
            let got_right = answered_number(&rm, &tag("right")).await;
            assert_eq!((got_left, got_right), (left, right));
            assert_eq!(
                i128::from(got_left) + i128::from(got_right),
                i128::from(issued)
            );
        }
    });
}
