//! Root-bound accounting witness for the test-only pooled issuer (#758).
//! The original fixture is not edited: two observational sends expose private
//! channel names only in this disposable runtime. No native dispatch changes.
use super::*;
use rchain_crypto::hash::blake2b256_hash::Blake2b256Hash;
use rchain_rholang::native_state::{Amount, NativeSystemState};
use rchain_rholang::runtime::RhoRuntime;
use std::collections::{BTreeMap, BTreeSet};

type Root = Blake2b256Hash;
const REFS: &str = "759-refinement-cells";
const POOL: &str = "759-refinement-pool";
const TAG: &str = "759-step-result";

fn observed_source() -> String {
    let state = "      state!((0, {})) |";
    let pool = "      for (@backend <- ready) {\n        new revIssuer, revWithdraw, revGuest in {";
    assert_eq!(CANDIDATE.matches(state).count(), 1);
    assert_eq!(CANDIDATE.matches(pool).count(), 1);
    CANDIDATE
        .replace(state, &format!("      @\"{REFS}\"!((brand, *state, *buckets)) |\n{state}"))
        .replace(pool, &format!("      for (@backend <- ready) {{\n        @\"{POOL}\"!((revBrand, *pool)) |\n        new revIssuer, revWithdraw, revGuest in {{"))
}

fn key(p: &Par) -> String {
    let n = RhoName::unapply(p).expect("holding must be an unforgeable name");
    blake2b256::hash(&n.id)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn tuple(p: &Par, len: usize) -> &[Par] {
    let ps = RhoTupleN::unapply(p).expect("tuple");
    assert_eq!(ps.len(), len);
    ps
}

fn nat(p: &Par) -> i64 {
    let n = RhoNumber::unapply(p).expect("Nat in runtime Int range");
    assert!(n >= 0);
    n
}

fn amounts(p: &Par) -> BTreeMap<String, i64> {
    let rows = RhoMap::unapply(p).expect("complete holding map");
    let m: BTreeMap<_, _> = rows.iter().map(|(k, v)| (key(k), nat(v))).collect();
    assert_eq!(m.len(), rows.len(), "duplicate holding");
    m
}

async fn cell(runtime: &RhoRuntime, channel: Par) -> Par {
    let vals = runtime
        .get_data_par(&SortedProc::new(channel))
        .await
        .expect("root cell");
    assert_eq!(vals.len(), 1, "missing or multiple committed cell values");
    vals[0].clone()
}

async fn tag(runtime: &RhoRuntime, name: &str) -> Par {
    cell(runtime, RhoString::apply(name.to_owned())).await
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
struct Accounting {
    scope: String,
    reserve: i64,
    sender: i64,
    payee: i64,
    pool: i64,
    supply: i64,
    purses: BTreeMap<String, i64>,
    live: BTreeMap<String, i64>,
    spent: BTreeSet<String>,
    // Completed operation boundaries only. These are derived under the
    // single-operation fixture's scope, not sampled mid-native-call.
    funding: i64,
    payout: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
struct Snapshot {
    root: String,
    accounting: Accounting,
}

impl Accounting {
    fn valid(&self) -> bool {
        let mut all = BTreeSet::new();
        let unique = self
            .purses
            .keys()
            .chain(self.live.keys())
            .chain(self.spent.iter())
            .all(|k| all.insert(k));
        let total: i128 = self
            .purses
            .values()
            .chain(self.live.values())
            .map(|n| i128::from(*n))
            .sum();
        unique
            && self
                .purses
                .values()
                .chain(self.live.values())
                .all(|n| *n >= 0)
            && self.reserve >= 0
            && self.sender >= 0
            && self.payee >= 0
            && self.funding == 0
            && self.payout == 0
            && total == i128::from(self.supply)
            && self.supply == self.pool
            && self.pool == self.reserve
            && i128::from(self.sender) + i128::from(self.payee) + i128::from(self.reserve) == 100
    }
}

async fn snapshot(rm: &RuntimeManager, root: &Root) -> Snapshot {
    let rt = rm
        .fork_play_runtime(*root)
        .await
        .expect("fork at exact committed root");
    let refs = tag(&rt, REFS).await;
    let parts = tuple(&refs, 3);
    let pool_ref = tag(&rt, POOL).await;
    let pool_parts = tuple(&pool_ref, 2);
    let brand = rchain_rholang::system_processes::rev_brand();
    assert_eq!(RhoName::unapply(&parts[0]).expect("brand").id, brand);
    assert_eq!(parts[0], pool_parts[0]);
    let pool_id = &RhoName::unapply(&pool_parts[1]).expect("pool token").id;
    let state = cell(&rt, parts[1].clone()).await;
    let ledger = tuple(&state, 2);
    let supply = nat(&ledger[0]);
    let purses = amounts(&ledger[1]);
    let mut live = BTreeMap::new();
    let mut spent = BTreeSet::new();
    for idx in 0..16 {
        let bucket = cell(
            &rt,
            RhoTupleN::apply(vec![parts[2].clone(), RhoNumber::apply(idx)]),
        )
        .await;
        let ps = tuple(&bucket, 2);
        for (id, amount) in amounts(&ps[0]) {
            assert!(
                live.insert(id, amount).is_none(),
                "payment repeated across buckets"
            );
        }
        for (id, flag) in RhoMap::unapply(&ps[1]).expect("spent map") {
            assert_eq!(RhoBoolean::unapply(flag), Some(true));
            assert!(
                spent.insert(key(id)),
                "spent payment repeated across buckets"
            );
        }
    }
    let native = NativeSystemState::new(rt.native_store());
    let holding = native
        .ertp_holding(&brand, pool_id)
        .await
        .expect("native pool read");
    let pool = match holding {
        None => {
            assert_eq!(supply, 0);
            0
        }
        Some(h) => {
            assert!(h.live);
            match h.amount {
                Amount::Nat(n) => i64::from(n),
                _ => panic!("non-Nat REV pool"),
            }
        }
    };
    let read_vault = |address: String| {
        let native = &native;
        async move {
            i64::from(
                native
                    .vault_balance(&address)
                    .await
                    .expect("native vault")
                    .unwrap_or_else(NonNegI64::zero),
            )
        }
    };
    // The fixture serializes settlement on the issuer cell. At this boundary
    // that cell and every bucket are present, the native holding is readable,
    // and no unmatched funding/payout gap is allowed. These are deliberately
    // completed-effect observations, not samples of a suspended native call.
    assert_eq!(supply, pool, "unresolved native settlement gap");
    let a = Accounting {
        scope: format!(
            "{}:{}:{}:{}",
            key(&parts[0]),
            key(&parts[1]),
            key(&parts[2]),
            key(&pool_parts[1])
        ),
        reserve: read_vault(rchain_rholang::system_processes::rev_reserve()).await,
        sender: read_vault(rev_deployer_vault().rev_address.to_base58()).await,
        payee: read_vault(PAYEE.to_owned()).await,
        pool,
        supply,
        purses,
        live,
        spent,
        funding: 0,
        payout: 0,
    };
    assert!(a.valid(), "full pool backing: {a:?}");
    Snapshot {
        root: root.to_hex(),
        accounting: a,
    }
}

#[derive(Clone, Copy)]
enum Effect<'a> {
    NewPurse(&'a str),
    Fund(&'a str),
    Withdraw(&'a str, &'a str),
    Deposit(&'a str, &'a str),
    Refuse,
    Redeem(&'a str),
}

// Exact identity-sensitive state transition, with the two multi-effect
// settlement operations mapped to fund;credit and earmark;pay respectively.
fn check(before: &Snapshot, after: &Snapshot, pre: &str, post: &str, effect: Effect<'_>) -> bool {
    if before.root != pre
        || after.root != post
        || !before.accounting.valid()
        || !after.accounting.valid()
    {
        return false;
    }
    let mut expected = before.accounting.clone();
    match effect {
        Effect::NewPurse(id) => {
            if expected.purses.insert(id.to_owned(), 0).is_some() {
                return false;
            }
        }
        Effect::Fund(id) => {
            let Some(p) = expected.purses.get_mut(id) else {
                return false;
            };
            *p += 10;
            expected.reserve += 10;
            expected.pool += 10;
            expected.supply += 10;
            expected.sender -= 10;
        }
        Effect::Withdraw(id, payment) => {
            let Some(p) = expected.purses.get_mut(id) else {
                return false;
            };
            if *p < 4 || expected.live.contains_key(payment) || expected.spent.contains(payment) {
                return false;
            }
            *p -= 4;
            expected.live.insert(payment.to_owned(), 4);
        }
        Effect::Deposit(id, payment) => {
            if expected.live.remove(payment) != Some(4)
                || !expected.spent.insert(payment.to_owned())
            {
                return false;
            }
            let Some(p) = expected.purses.get_mut(id) else {
                return false;
            };
            *p += 4;
        }
        Effect::Refuse => {}
        Effect::Redeem(id) => {
            let Some(p) = expected.purses.get_mut(id) else {
                return false;
            };
            if *p < 3 {
                return false;
            }
            *p -= 3;
            expected.reserve -= 3;
            expected.pool -= 3;
            expected.supply -= 3;
            expected.payee += 3;
        }
    }
    expected == after.accounting
        && pooled_path(&before.accounting, &after.accounting, effect, None).is_some()
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
struct Book {
    reserve: i128,
    purse: i128,
    others: i128,
    live: i128,
    funding: i128,
    payout: i128,
}
impl Book {
    fn from_accounting(a: &Accounting, id: Option<&str>) -> Self {
        let purse = i128::from(id.and_then(|k| a.purses.get(k)).copied().unwrap_or(0));
        Self {
            reserve: i128::from(a.reserve),
            purse,
            others: a.purses.values().map(|n| i128::from(*n)).sum::<i128>() - purse,
            live: a.live.values().map(|n| i128::from(*n)).sum(),
            funding: i128::from(a.funding),
            payout: i128::from(a.payout),
        }
    }
    fn margin(&self) -> i128 {
        self.reserve - self.purse - self.others - self.live - self.funding - self.payout
    }
    fn safe(&self) -> bool {
        [
            self.reserve,
            self.purse,
            self.others,
            self.live,
            self.funding,
            self.payout,
            self.margin(),
        ]
        .into_iter()
        .all(|v| v >= 0)
    }
}

// Exact Book/Move equations from rev-settlement-spec@13a2b89. Intermediate
// books are abstract decompositions of completed effects, NOT runtime roots.
fn effect_purse(effect: Effect<'_>) -> Option<&str> {
    match effect {
        Effect::NewPurse(id)
        | Effect::Fund(id)
        | Effect::Withdraw(id, _)
        | Effect::Deposit(id, _)
        | Effect::Redeem(id) => Some(id),
        Effect::Refuse => None,
    }
}
fn pooled_path(
    before: &Accounting,
    after: &Accounting,
    effect: Effect<'_>,
    selected: Option<&str>,
) -> Option<Vec<(&'static str, Book)>> {
    let id = effect_purse(effect).or(selected);
    let mut b = Book::from_accounting(before, selected);
    let margin = b.margin();
    let mut path = vec![("before", b.clone())];
    if id != selected {
        let amount = Book::from_accounting(before, id).purse;
        if amount > b.others {
            return None;
        }
        b.others = b.purse + (b.others - amount);
        b.purse = amount;
        path.push(("selectPurse", b.clone()));
    }
    match effect {
        Effect::NewPurse(_) | Effect::Refuse => path.push(("observe", b.clone())),
        Effect::Fund(_) => {
            b.reserve += 10;
            b.funding += 10;
            path.push(("fund", b.clone()));
            b.funding -= 10;
            b.purse += 10;
            path.push(("credit", b.clone()));
        }
        Effect::Withdraw(_, _) => {
            b.purse -= 4;
            b.live += 4;
            path.push(("withdraw", b.clone()));
        }
        Effect::Deposit(_, _) => {
            b.live -= 4;
            b.purse += 4;
            path.push(("deposit", b.clone()));
        }
        Effect::Redeem(_) => {
            b.purse -= 3;
            b.payout += 3;
            path.push(("earmark", b.clone()));
            b.reserve -= 3;
            b.payout -= 3;
            path.push(("pay", b.clone()));
        }
    }
    if b != Book::from_accounting(after, id)
        || path.iter().any(|(_, s)| !s.safe() || s.margin() != margin)
    {
        return None;
    }
    Some(path)
}
fn verify_transition(
    before: &Snapshot,
    after: &Snapshot,
    pre: &Root,
    post: &Root,
    effect: Effect<'_>,
    selected: &mut Option<String>,
) {
    assert!(check(before, after, &pre.to_hex(), &post.to_hex(), effect));
    let path = pooled_path(
        &before.accounting,
        &after.accounting,
        effect,
        selected.as_deref(),
    )
    .expect("connected model path");
    if let Some(id) = effect_purse(effect) {
        *selected = Some(id.to_owned());
    }
    println!(
        "ERTP_759_MOVE {}",
        serde_json::json!({"pre":pre.to_hex(),"post":post.to_hex(),
        "abstract_path":path})
    );
}

async fn step(
    rm: &RuntimeManager,
    pre: &Root,
    i: u8,
    body: &str,
    expected: bool,
) -> (Root, Snapshot) {
    let body = body.replace(TAG, &format!("{TAG}-{i}"));
    let term = driver_by(&ertp_uri(), &body, REV_SEED).data.term;
    let deploy = deploy_signed_by_at(&term, REV_SEED, 0);
    let rand = Blake2b512Random::from_init(&[61 + i; 32]);
    let fringe = common::fringe_state(1);
    rm.runtime().reset(*pre).await.expect("exact pre-state");
    let (post, users, systems) = rm
        .compute_state(pre, &[deploy], &[], &rand, BlockData::empty(), &fringe)
        .await
        .expect("play transition");
    assert_eq!(users.len(), 1);
    assert!(
        users[0].eval_result.succeeded(),
        "{:?}",
        users[0].eval_result.errors
    );
    assert!(!users[0].deploy.is_failed);
    assert!(users[0].deploy.system_deploy_error.is_none());
    let processed: Vec<_> = users.into_iter().map(|u| u.deploy).collect();
    let processed_sys: Vec<_> = systems.into_iter().map(|u| u.deploy).collect();
    let played = snapshot(rm, &post).await;
    let played_rt = rm
        .fork_play_runtime(post)
        .await
        .expect("play observation root");
    let answer = tag(&played_rt, &format!("{TAG}-{i}")).await;
    let parts = tuple(&answer, 2);
    assert_eq!(RhoBoolean::unapply(&parts[0]), Some(expected));
    match i {
        3 => assert_eq!(RhoNumber::unapply(&parts[1]), Some(10)),
        5 => assert_eq!(RhoNumber::unapply(&parts[1]), Some(4)),
        6 => assert_eq!(
            RhoString::unapply(&parts[1]),
            Some("that payment has already been deposited")
        ),
        7 => assert_eq!(RhoString::unapply(&parts[1]), Some("insufficient funds")),
        8 => assert_eq!(RhoNumber::unapply(&parts[1]), Some(1)),
        _ => {}
    }
    let (replayed, _) = rm
        .replay_compute_state(
            pre,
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
        .expect("strict replay");
    assert_eq!(post, replayed, "play/replay root");
    assert_eq!(
        played,
        snapshot(rm, &replayed).await,
        "root-bound replay accounting"
    );
    let replay_rt = rm
        .fork_play_runtime(replayed)
        .await
        .expect("replay observation root");
    assert_eq!(answer, tag(&replay_rt, &format!("{TAG}-{i}")).await);
    println!(
        "ERTP_759_REFINEMENT {}",
        serde_json::json!({"step":i,"pre":pre.to_hex(),"post":played,
        "replay":replayed.to_hex(),"deploy_errored":false,"operation_accepted":expected})
    );
    (post, played)
}

fn new_id(before: &BTreeMap<String, i64>, after: &BTreeMap<String, i64>) -> String {
    let mut ids = after.keys().filter(|id| !before.contains_key(*id));
    let id = ids.next().expect("new identity").clone();
    assert!(ids.next().is_none());
    id
}

#[test]
fn pooled_rev_committed_runtime_refines_accounting_history() {
    with_big_stack(async {
        let (rm, genesis, verdicts) = play_and_report(
            &[deploy_signed_by(&observed_source(), ERTP_SEED)],
            &[rev_deployer_vault()],
        )
        .await;
        assert_eq!(verdicts, vec![None]);
        let initial = snapshot(&rm, &genesis).await;
        assert!(
            initial.accounting.purses.is_empty()
                && initial.accounting.live.is_empty()
                && initial.accounting.spent.is_empty()
        );
        assert_eq!(initial.accounting.reserve, 0);
        println!(
            "ERTP_759_REFINEMENT {}",
            serde_json::json!({"step":"initial","post":initial})
        );
        // A distinct result channel per completed operation avoids stale
        // responses. Read-only peeks preserve the exact same object handles.
        let left = r#"
new r in { @ERTP!("getRevIssuer", *r) | for (@(brand, issuer) <- r) {
 new p in { @issuer!("makeEmptyPurse", *p) | for (@(true, purse) <- p) {
 @"759-left"!((brand,purse)) | @"759-step-result"!((true,0))
 } }
} }"#;
        let right = r#"
new r in { @ERTP!("getRevIssuer", *r) | for (@(brand, issuer) <- r) {
 new p in { @issuer!("makeEmptyPurse", *p) | for (@(true, purse) <- p) {
 @"759-right"!((brand,purse)) | @"759-step-result"!((true,0))
 } }
} }"#;
        let fund = r#"
for (@(_,purse) <<- @"759-left") {
 new id(`rho:rchain:deployerId`), reply in {
 @purse!("revFund", *id, 10, *reply) |
 for (@answer <- reply) { @"759-step-result"!(answer) }
 }
}"#;
        let withdraw = r#"
for (@(brand,purse) <<- @"759-left") {
 new w in { @purse!("withdraw", (brand,4), *w) |
 for (@(true,payment) <- w) {
   new tokenCh in {
     @payment!("getLedgerToken", *tokenCh) |
     for (@(true,token) <- tokenCh) {
       @"759-payment"!(payment) | @"759-payment-token"!(token) |
       @"759-step-result"!((true,payment))
     }
   }
 }
 }
}"#;
        let deposit = r#"
for (@(_,purse) <<- @"759-right") {
 for (@payment <<- @"759-payment") {
 new reply in { @purse!("deposit", payment, *reply) |
 for (@answer <- reply) { @"759-step-result"!(answer) } }
 }
}"#;
        let duplicate = r#"
for (@(_,purse) <<- @"759-left") {
 for (@payment <<- @"759-payment") {
 new reply in { @purse!("deposit", payment, *reply) |
 for (@answer <- reply) { @"759-step-result"!(answer) } }
 }
}"#;
        let redeem = |amount| {
            format!(
                r#"
for (@(_,purse) <<- @"759-right") {{
 new reply in {{ @purse!("revRedeem", {amount}, "{PAYEE}", *reply) |
 for (@answer <- reply) {{ @"759-step-result"!(answer) }} }}
}}"#
            )
        };
        let mut selected = None;
        let (r1, a1) = step(&rm, &genesis, 1, left, true).await;
        let l = new_id(&initial.accounting.purses, &a1.accounting.purses);
        verify_transition(
            &initial,
            &a1,
            &genesis,
            &r1,
            Effect::NewPurse(&l),
            &mut selected,
        );
        let (r2, a2) = step(&rm, &r1, 2, right, true).await;
        let r = new_id(&a1.accounting.purses, &a2.accounting.purses);
        verify_transition(&a1, &a2, &r1, &r2, Effect::NewPurse(&r), &mut selected);
        let (r3, a3) = step(&rm, &r2, 3, fund, true).await;
        verify_transition(&a2, &a3, &r2, &r3, Effect::Fund(&l), &mut selected);
        let (r4, a4) = step(&rm, &r3, 4, withdraw, true).await;
        let payment = new_id(&a3.accounting.live, &a4.accounting.live);
        let token_rt = rm.fork_play_runtime(r4).await.expect("withdrawal root");
        assert_eq!(payment, key(&tag(&token_rt, "759-payment-token").await));
        let left_handle = tag(&token_rt, "759-left").await;
        let right_handle = tag(&token_rt, "759-right").await;
        let expected_brand = RhoName::apply_bytes(rchain_rholang::system_processes::rev_brand());
        assert_eq!(tuple(&left_handle, 2)[0], expected_brand);
        assert_eq!(tuple(&right_handle, 2)[0], expected_brand);
        assert_ne!(tuple(&left_handle, 2)[1], tuple(&right_handle, 2)[1]);

        verify_transition(
            &a3,
            &a4,
            &r3,
            &r4,
            Effect::Withdraw(&l, &payment),
            &mut selected,
        );
        let (r5, a5) = step(&rm, &r4, 5, deposit, true).await;
        verify_transition(
            &a4,
            &a5,
            &r4,
            &r5,
            Effect::Deposit(&r, &payment),
            &mut selected,
        );
        let (r6, a6) = step(&rm, &r5, 6, duplicate, false).await;
        verify_transition(&a5, &a6, &r5, &r6, Effect::Refuse, &mut selected);
        let (r7, a7) = step(&rm, &r6, 7, &redeem(5), false).await;
        verify_transition(&a6, &a7, &r6, &r7, Effect::Refuse, &mut selected);
        let (r8, a8) = step(&rm, &r7, 8, &redeem(3), true).await;
        verify_transition(&a7, &a8, &r7, &r8, Effect::Redeem(&r), &mut selected);
        assert_eq!(
            (
                a8.accounting.purses[&l],
                a8.accounting.purses[&r],
                a8.accounting.reserve
            ),
            (6, 1, 7)
        );
        // Adversarial evidence controls. These mutate the extracted observation,
        // not the real runtime or production native state.
        let mut bad = a5.clone();
        bad.accounting.live.insert(payment.clone(), 4);
        assert!(!check(
            &a4,
            &bad,
            &r4.to_hex(),
            &r5.to_hex(),
            Effect::Deposit(&r, &payment)
        ));
        bad = a4.clone();
        bad.accounting.live.clear();
        assert!(!check(
            &a3,
            &bad,
            &r3.to_hex(),
            &r4.to_hex(),
            Effect::Withdraw(&l, &payment)
        ));
        bad = a4.clone();
        bad.accounting.purses.insert(payment.clone(), 0);
        assert!(!bad.accounting.valid());
        bad = a4.clone();
        *bad.accounting.live.get_mut(&payment).unwrap() = 3;
        assert!(!bad.accounting.valid());
        assert!(!check(
            &a5,
            &a5,
            &r5.to_hex(),
            &r5.to_hex(),
            Effect::Deposit(&r, &payment)
        ));
        bad = a6.clone();
        bad.accounting.reserve += 1;
        assert!(!bad.accounting.valid());
        assert!(!check(&a5, &a8, &r5.to_hex(), &r8.to_hex(), Effect::Refuse));
        assert!(!check(&a5, &a6, &r4.to_hex(), &r6.to_hex(), Effect::Refuse));
        bad = a6.clone();
        bad.root = r7.to_hex();
        assert!(!check(
            &a5,
            &bad,
            &r5.to_hex(),
            &r6.to_hex(),
            Effect::Refuse
        ));
        bad = a6.clone();
        bad.accounting.scope = "other issuer".into();
        assert!(!check(
            &a5,
            &bad,
            &r5.to_hex(),
            &r6.to_hex(),
            Effect::Refuse
        ));
        println!("ERTP_759_REFINEMENT PASS exact accounting transitions and ten negative evidence controls");
    });
}
