//! End-to-end execution-pipeline integration tests (parse → normalize → reduce → rspace → hash).
//!
//! These assemble a real `RhoRuntime` + `ReplayRhoRuntime` over an in-memory store and drive a
//! deploy through the full stack, pinning post-state hashes against committed golden vectors and
//! asserting the Scala-independent `replay == play` determinism invariant (Law 11).

mod common;

use rchain_crypto::hash::blake2b256_hash::Blake2b256Hash;
use rchain_crypto::hash::blake2b512_random::Blake2b512Random;
use rchain_models::ast::{Expr, GPrivate, GUnforgeable};
use rchain_models::par_ops::from_expr;
use rchain_models::runtime::BindPattern;
use rchain_models::sorted::SortedProc;
use rchain_models::types::{is_closed, Closed};
use rchain_rholang::accounting::Cost;
use rchain_rholang::env::Env;
use rchain_rholang::errors::RholangError;
use rchain_rholang::registry::registry_bootstrap_ast;
use rchain_rholang::scheduler::EffectMode;
use rchain_rspace::history::history::empty_root_hash_value;
use rchain_rspace::trace::event::Event;
use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use common::{build_runtime, build_runtime_pair, build_runtime_with_mode, load_golden};

/// A fixed, deterministic random seed so post-state hashes are reproducible.
fn fixed_rand() -> Blake2b512Random {
    Blake2b512Random::from_init(&[0u8; 32])
}

fn chan(name: &str) -> SortedProc {
    SortedProc::new(from_expr(Expr::GString(name.to_string())))
}

/// Assert `hash` matches the committed golden vector for `case`.
fn assert_state_hash(case: &str, hash: &[u8]) {
    let want =
        load_golden(case, "execution").unwrap_or_else(|| panic!("missing golden case {case}"));
    assert_eq!(
        rchain_shared::base16::encode(hash),
        want,
        "golden mismatch for {case}"
    );
}

#[tokio::test]
async fn execute_deploy_produces_datum() {
    let (rt, _replay) = build_runtime_pair().await;
    let res = rt
        .evaluate(r#"@"chan"!(42)"#, &fixed_rand())
        .await
        .expect("evaluate");
    assert!(res.succeeded(), "unexpected errors: {:?}", res.errors);
    let data = rt.get_data_par(&chan("chan")).await.expect("get_data_par");
    assert_eq!(data, vec![from_expr(Expr::GInt(42))]);
}

/// **The runtime's reads beyond `get_data_par`.** `RhoRuntime` exposes five reads over its tuplespace,
/// and four of them had never run: every test that reads uses `get_data_par`. They are the surface the
/// deploy-result and reporting paths read through (`get_data`, `get_joins`, `get_continuation`,
/// `get_continuation_par`, `consume_result`), so a port bug in one is a silently missing answer rather
/// than a visible failure — the same shape as the API routes pinned in `node/tests/api_surface.rs`.
///
/// The empty case is asserted for each: a channel with nothing on it must answer an empty list and not
/// an error, which is the convention the whole port uses for "not there" (and the reason a missing
/// sidecar, not a missing datum, is the dangerous case).
#[tokio::test]
async fn the_runtime_reads_data_joins_and_waiting_continuations() {
    let (rt, _replay) = build_runtime_pair().await;
    // A datum on `chan`, and a `for` left *waiting* on `cont` (nothing is ever sent there).
    rt.evaluate(
        // `*x`: a receive pattern binds `x` as a *name*, so using it as a process needs the
        // dereference — without it the runtime reports `UnexpectedProcContext`, which is how this
        // term was written the first time.
        // A two-channel `for` on `x`/`y` leaves a *join* waiting (only `x` ever receives), which is
        // the only way `get_joins` has something to answer beyond the empty list.
        r#"@"chan"!(42) | for (x <- @"cont") { @"out"!(*x) } | @"x"!(1) | for (a <- @"x"; b <- @"y") { @"out"!(0) }"#,
        &fixed_rand(),
    )
    .await
    .expect("evaluate");

    // The raw datum, and its shape.
    let data = rt.get_data(&chan("chan")).await.expect("get_data");
    assert_eq!(data.len(), 1, "one datum on the channel");
    assert_eq!(data[0].a.pars.len(), 1, "carrying one par");

    // Nothing there: empty lists, not errors. (The two reads answer different element types, so
    // they are asserted rather than tabulated — a table would need the type erased.)
    assert!(
        rt.get_data(&chan("nothing-here"))
            .await
            .expect("get_data")
            .is_empty(),
        "get_data on an untouched channel is empty"
    );
    assert!(
        rt.get_joins(&chan("nothing-here"))
            .await
            .expect("get_joins")
            .is_empty(),
        "get_joins on an untouched channel is empty"
    );

    // The join index, and the semantics it records. A single-channel `for` waiting on `cont` is one
    // join naming that channel; the two-channel `for` on `x`/`y` has already **consumed `x`'s datum**,
    // so it waits on its *remaining* channel `y` — which is why `x` reports nothing and `y` reports
    // the join. (Measured, not assumed: the first version of this assertion expected the join to name
    // both channels and returned nothing for `x`.) That partial match is the detail worth pinning: a
    // multi-channel receive is not waiting on all of its channels, it is waiting on the ones still
    // unsatisfied, and a caller recovering stranded continuations reads the index accordingly.
    let joins = rt.get_joins(&chan("cont")).await.expect("get_joins");
    assert_eq!(joins.len(), 1, "the `for` on cont is registered as a join");
    assert_eq!(joins[0].len(), 1, "naming its one channel: {joins:?}");
    assert_eq!(
        rt.get_joins(&chan("y")).await.expect("get_joins").len(),
        1,
        "the partially-matched two-channel `for` waits on its remaining channel"
    );
    assert!(
        rt.get_joins(&chan("x"))
            .await
            .expect("get_joins")
            .is_empty(),
        "and no longer on `x`, whose datum the join attempt consumed"
    );

    // The waiting continuation, raw and as a `Par`.
    let conts = rt
        .get_continuation(&[chan("cont")])
        .await
        .expect("get_continuation");
    assert_eq!(conts.len(), 1, "the `for` is waiting on `cont`");
    let as_pars = rt
        .get_continuation_par(&[chan("cont")])
        .await
        .expect("get_continuation_par");
    assert_eq!(as_pars.len(), 1, "and it is readable as a `Par` too");
    let (patterns, body) = &as_pars[0];
    assert_eq!(patterns.len(), 1, "the pattern is a single bind");
    assert_eq!(
        body.sends.len(),
        1,
        "the body is the `for`'s par — one send, not the empty par: {body:?}"
    );

    // `consume_result` needs one pattern per channel (the space asserts the arity), and with nothing
    // on the channel it is `None` — the reported "no result yet". The waiting continuation on `cont`
    // is *also* `None`, and that is the semantic worth pinning: a consume matches **data**, so a
    // `for` with nothing to receive from is not a result. A caller that read `Some` here would be
    // taking a continuation for an answer.
    let wildcard = BindPattern {
        patterns: vec![],
        remainder: None,
        free_count: 0,
    };
    for channel in ["nothing-here", "cont"] {
        let none = rt
            .consume_result(&[chan(channel)], std::slice::from_ref(&wildcard))
            .await
            .expect("consume_result");
        assert!(
            none.is_none(),
            "consume_result on `{channel}` has no datum to match, so there is no result"
        );
    }
}

#[tokio::test]
async fn execute_deploy_state_hash_is_deterministic() {
    let (a, _) = build_runtime_pair().await;
    let (b, _) = build_runtime_pair().await;
    a.evaluate(r#"@"chan"!(42)"#, &fixed_rand()).await.unwrap();
    b.evaluate(r#"@"chan"!(42)"#, &fixed_rand()).await.unwrap();
    let ha = a.create_checkpoint().await.unwrap().root;
    let hb = b.create_checkpoint().await.unwrap().root;
    assert_eq!(ha, hb);
    assert_state_hash("exec_deploy_42", ha.as_bytes());
}

#[tokio::test]
async fn replay_matches_play() {
    let (rt, rrt) = build_runtime_pair().await;
    let rand = fixed_rand();
    rt.evaluate(r#"@"chan"!(42)"#, &rand).await.unwrap();
    let cp = rt.create_checkpoint().await.unwrap();

    // Replay from the empty pre-state against the recorded play log.
    rrt.reset(empty_root_hash_value()).await.unwrap();
    rrt.rig(cp.log.clone()).await;
    rrt.evaluate(r#"@"chan"!(42)"#, &rand).await.unwrap();
    rrt.check_replay_data()
        .await
        .expect("replay data consistent");

    let replay_cp = rrt.create_checkpoint().await.unwrap();
    assert_eq!(cp.root, replay_cp.root);
    assert_state_hash("replay_deploy_42", replay_cp.root.as_bytes());
}

#[tokio::test]
async fn empty_state_bootstrap_is_deterministic() {
    let (rt, _replay) = build_runtime_pair().await;
    rt.reset(empty_root_hash_value()).await.unwrap();
    let bootstrap = Closed::new(registry_bootstrap_ast()).expect("registry bootstrap is closed");
    rt.inj(&bootstrap, &Env::new(), &fixed_rand())
        .await
        .unwrap();
    let root = rt.create_checkpoint().await.unwrap().root;
    assert_state_hash("empty_state", root.as_bytes());
}

#[tokio::test]
async fn failing_deploy_is_captured_not_propagated() {
    let (rt, _replay) = build_runtime_pair().await;
    // `1 + "a"` is a well-formed term whose reduction is a type error (Int + String).
    let res = rt
        .evaluate(r#"@"chan"!(1 + "a")"#, &fixed_rand())
        .await
        .expect("evaluate returns Ok");
    assert!(res.failed(), "expected a captured failure");
    assert!(!res.errors.is_empty());
    // The post-state is still checkpointable.
    rt.create_checkpoint()
        .await
        .expect("checkpoint after failed deploy");
}

#[tokio::test]
async fn two_waiting_peeks_keep_one_published_datum_in_play_and_replay() {
    let (rt, replay) = common::build_runtime_pair_with_join_cleanup(Some(
        rchain_rspace::rspace::JoinCleanupMode::PreserveWaiting,
    ))
    .await;
    let rand = fixed_rand();
    let shared = chan("shared-export");
    let registered = rt
        .evaluate(
            r#"for (@x <<- @"shared-export") { @"reader-one"!(x) } | for (@y <<- @"shared-export") { @"reader-two"!(y) }"#,
            &rand,
        )
        .await
        .unwrap();
    assert!(registered.succeeded(), "{:?}", registered.errors);
    assert_eq!(
        rt.get_continuation_par(&[shared.clone()])
            .await
            .unwrap()
            .len(),
        2
    );
    let before = rt.create_checkpoint().await.unwrap();

    let publish = r#"@"shared-export"!(42)"#;
    let published = rt.evaluate(publish, &rand).await.unwrap();
    assert!(published.succeeded(), "{:?}", published.errors);
    for reader in ["reader-one", "reader-two", "shared-export"] {
        assert_eq!(
            rt.get_data_par(&chan(reader)).await.unwrap(),
            vec![from_expr(Expr::GInt(42))],
            "{reader}"
        );
    }
    assert!(rt.get_continuation_par(&[shared]).await.unwrap().is_empty());
    let after = rt.create_checkpoint().await.unwrap();

    replay.reset(before.root).await.unwrap();
    replay.rig(after.log.clone()).await;
    let replayed = replay.evaluate(publish, &rand).await.unwrap();
    assert!(replayed.succeeded(), "{:?}", replayed.errors);
    replay.check_replay_data().await.unwrap();
    assert_eq!(replay.create_checkpoint().await.unwrap().root, after.root);
}

/// Law 130b: three peeks on one channel, one send. Under `PreserveWaiting` each peek fires
/// exactly once and the datum stays on the channel.
#[tokio::test]
async fn three_waiting_peeks_each_wake_once_and_keep_the_datum() {
    let (rt, _) = common::build_runtime_pair_with_join_cleanup(Some(
        rchain_rspace::rspace::JoinCleanupMode::PreserveWaiting,
    ))
    .await;
    let rand = fixed_rand();
    let shared = chan("shared-export-three");
    let registered = rt
        .evaluate(
            r#"for (@x <<- @"shared-export-three") { @"three-r1"!(x) } |
               for (@y <<- @"shared-export-three") { @"three-r2"!(y) } |
               for (@z <<- @"shared-export-three") { @"three-r3"!(z) }"#,
            &rand,
        )
        .await
        .unwrap();
    assert!(registered.succeeded(), "{:?}", registered.errors);
    assert_eq!(
        rt.get_continuation_par(&[shared.clone()])
            .await
            .unwrap()
            .len(),
        3
    );
    let publish = r#"@"shared-export-three"!(7)"#;
    let published = rt.evaluate(publish, &rand).await.unwrap();
    assert!(published.succeeded(), "{:?}", published.errors);
    for reader in ["three-r1", "three-r2", "three-r3", "shared-export-three"] {
        assert_eq!(
            rt.get_data_par(&chan(reader)).await.unwrap(),
            vec![from_expr(Expr::GInt(7))],
            "{reader}"
        );
    }
    assert!(rt.get_continuation_par(&[shared]).await.unwrap().is_empty());
}

#[tokio::test]
async fn peek_and_persistent_work() {
    let (rt, _) = build_runtime_pair().await;
    let rand = fixed_rand();

    // Peek (`<<-`): read without consuming.
    rt.evaluate(
        r#"new c in { c!(42) | for (@x <<- c) { @"peek"!(x) } }"#,
        &rand,
    )
    .await
    .unwrap();
    assert_eq!(
        rt.get_data_par(&chan("peek")).await.unwrap(),
        vec![from_expr(Expr::GInt(42))]
    );

    // Persistent send (`!!`): datum stays across two consumes.
    rt.evaluate(
        r#"new c in { c!!(42) | for (@x <- c) { @"p1"!(x) } | for (@y <- c) { @"p2"!(y) } }"#,
        &rand,
    )
    .await
    .unwrap();
    assert_eq!(
        rt.get_data_par(&chan("p1")).await.unwrap(),
        vec![from_expr(Expr::GInt(42))]
    );
    assert_eq!(
        rt.get_data_par(&chan("p2")).await.unwrap(),
        vec![from_expr(Expr::GInt(42))]
    );
}

/// **Law 4a's freshness clause and Law 4b.** `new` allocates a *fresh* unforgeable name — a name no
/// other `new` can collide with, and which is not a free variable — and the reduction introduces no
/// free variable the term did not already have.
///
/// The mechanism is `alloc` (`rholang/src/reduce.rs:1962-1981`): each fresh name is one `rand.next()`
/// bound to `Par { unforgeables: [GPrivate { id }] }`, and the RNG state is advanced *past* the
/// allocation before the body runs — the fix for issue #19, whose bug was a nested `new` drawing the
/// same bytes as its parent. That is this test's falsifier: it sends two `new`s' names to one
/// channel and requires their ids to differ, so reverting the RNG advance fails it. The second
/// clause is the datum's shape — exactly one `GPrivate`, with `is_closed` true — because a name that
/// arrived as a free variable would be neither.
///
/// (Law 4a's *other* half — a send and its matching receive reducing to the receive's body — is
/// already asserted by `peek_and_persistent_work`'s `@"peek"!(x)` carrying the sent `42`, and by
/// `list_channel_matches`.)
#[tokio::test]
async fn law4_new_allocates_fresh_names_and_the_reduct_is_closed() {
    let (rt, _) = build_runtime_pair().await;
    let r = rt
        .evaluate(
            r#"new a in { @"out"!(*a) | new b in { @"out"!(*b) } }"#,
            &fixed_rand(),
        )
        .await
        .unwrap();
    assert!(r.succeeded(), "the term errors: {:?}", r.errors);

    let data = rt.get_data_par(&chan("out")).await.unwrap();
    assert_eq!(
        data.len(),
        2,
        "both fresh names reach the channel: {data:?}"
    );

    let ids: Vec<Vec<u8>> = data
        .iter()
        .map(|p| match p.unforgeables.as_slice() {
            [GUnforgeable::GPrivate(GPrivate { id })] => id.clone(),
            other => panic!("a `new`-bound name must be exactly one GPrivate, got {other:?}"),
        })
        .collect();
    assert_ne!(
        ids[0], ids[1],
        "a nested `new` must not reuse its parent's bytes — issue #19"
    );
    for datum in &data {
        assert!(
            is_closed(datum),
            "the reduct must hold no free variable: {datum:?}"
        );
    }
}

#[tokio::test]
async fn list_channel_matches() {
    let (rt, _) = build_runtime_pair().await;
    let rand = fixed_rand();

    // The blessed `MakeNode` shape: a contract binds `@node` (a PROC var) and sends on the
    // list-as-channel `@[node, *storeToken]`; a receive on `@["key", *storeToken]` must see it.
    let r = rt
        .evaluate(r#"new storeToken, Make in { contract Make(@initVal, @node) = { @[node, *storeToken]!(initVal) } | Make!(7, "key") | for (@x <- @["key", *storeToken]) { @"listch"!(x) } }"#, &rand)
        .await
        .unwrap();
    assert!(r.succeeded(), "list-as-channel term errors: {:?}", r.errors);
    assert_eq!(
        rt.get_data_par(&chan("listch")).await.unwrap(),
        vec![from_expr(Expr::GInt(7))]
    );
}

/// The reduction corpus shared by the scheduler differential tests: same-channel races, joins,
/// re-entry, nested barriers, persistent/peek re-produces, and the S.3 cross-channel
/// counterexample term.
const REDUCTION_CORPUS: &[&str] = &[
    r#"@"chan"!(42)"#,
    r#"new c in { c!(42) | for (@x <- c) { @"out"!(x) } }"#,
    r#"new c in { c!!(42) | for (@x <- c) { @"p1"!(x) } | for (@y <- c) { @"p2"!(y) } }"#,
    r#"new c in { c!(42) | for (@x <<- c) { @"peek"!(x) } }"#,
    r#"new storeToken, Make in { contract Make(@initVal, @node) = { @[node, *storeToken]!(initVal) } | Make!(7, "key") | for (@x <- @["key", *storeToken]) { @"listch"!(x) } }"#,
    r#"@"a"!(1) | @"b"!(2) | @"c"!(3) | @"d"!(4) | @"e"!(5) | @"f"!(6) | @"g"!(7) | @"h"!(8) | @"i"!(9) | @"j"!(10)"#,
    // Same-channel race: several produces compete for one receive. Sorted (content-addressed)
    // selection picks the same sorted-first datum under both schedulers when the receive
    // commits consume-side; under relaxed a produce-side match prepends the in-flight datum,
    // so the matched datum is landing-order dependent — the final state is free (the term
    // sits in RELAXED_FREE_TERMS).
    r#"new c in { c!(1) | c!(2) | c!(3) | for (@x <- c) { @"race"!(x) } }"#,
    // Join: a multi-channel receive overlapping two sibling sends on disjoint channels.
    r#"new c, d in { c!(1) | d!(2) | for (@x <- c; @y <- d) { @"join"!([x, y]) } }"#,
    // Join race: multiple data on both join channels; sorted selection fixes the winner.
    r#"new c, d in { c!(1) | c!(2) | d!(10) | d!(20) | for (@x <- c; @y <- d) { @"joinrace"!([x, y]) } }"#,
    // Transitive re-entry: a continuation sends back on its trigger channel before the next sibling.
    r#"new c in { c!(1) | for (@x <- c) { c!(x + 10) } | for (@y <- c) { @"out"!(y) } }"#,
    // Nested `new` is a scheduling barrier between disjoint sibling effects.
    r#"new x in { @"a"!(1) | new y in { @"b"!(2) } | @"c"!(3) }"#,
    // Persistent re-produce lands after the continuation subtree, before the disjoint sibling.
    r#"new c in { c!!(42) | for (@x <- c) { @"p"!(x) } | @"after"!(0) }"#,
    // Disjoint-channel continuations reduce independently.
    r#"new c, d in { c!(1) | d!(2) | for (@x <- c) { @"oc"!(x) } | for (@y <- d) { @"od"!(y) } }"#,
    // Cross-channel race (the continuation-footprint counterexample): the receive on `c` produces
    // on `d`, a channel a *disjoint-looking* sibling also touches. A static channel-sharded
    // fork-join would let the `for(@y<-d)` consume before `d!(x)` lands; the path-ordered scheduler
    // must instead apply d!(2), d!(3), d!(1), then the receive, so `@"out"` gets 1 (sorted-first).
    r#"new c, d in { c!(1) | d!(2) | d!(3) | for (@x <- c) { d!(x) } | for (@y <- d) { @"out"!(y) } }"#,
    // Cross-channel re-entry into a join: a continuation feeds a sibling join's channel.
    r#"new c, d in { c!(1) | d!(2) | for (@x <- c) { d!(x + 10) } | for (@y <- d; @z <- c) { @"join"!([y, z]) } }"#,
];

#[tokio::test(flavor = "multi_thread")]
async fn concurrent_and_sequential_state_hashes_match() {
    // The concurrent reducer (fork-join) must produce the same post-state hash as the sequential
    // reference (concurrency off) — the executable form of the linearization theorem (Laws 4/8).
    for term in REDUCTION_CORPUS {
        let rt_c = build_runtime(true).await;
        let rt_s = build_runtime(false).await;
        let rand = fixed_rand();
        let rc = rt_c.evaluate(term, &rand).await.unwrap();
        assert!(
            rc.succeeded(),
            "concurrent deploy errors for {term}: {:?}",
            rc.errors
        );
        let rs = rt_s.evaluate(term, &rand).await.unwrap();
        assert!(
            rs.succeeded(),
            "sequential deploy errors for {term}: {:?}",
            rs.errors
        );
        let hc = rt_c.create_checkpoint().await.unwrap().root;
        let hs = rt_s.create_checkpoint().await.unwrap().root;
        assert_eq!(
            hc, hs,
            "concurrent vs sequential state hash mismatch for {term}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn gate_and_sequential_state_hashes_match() {
    // Law 21 (`gate_exec_refines_apply`): the gate scheduler — the task for effect `i` runs only
    // after the tasks for effects `0..i−1` complete — must reach the sequential reducer's state
    // exactly, including the event log (the executable half of the gate-equivalence proof).
    for term in REDUCTION_CORPUS {
        let rt_g = build_runtime_with_mode(true, EffectMode::Gate).await;
        let rt_s = build_runtime(false).await;
        let rand = fixed_rand();
        let rg = rt_g.evaluate(term, &rand).await.unwrap();
        assert!(
            rg.succeeded(),
            "gate deploy errors for {term}: {:?}",
            rg.errors
        );
        let rs = rt_s.evaluate(term, &rand).await.unwrap();
        assert!(
            rs.succeeded(),
            "sequential deploy errors for {term}: {:?}",
            rs.errors
        );
        let cg = rt_g.create_checkpoint().await.unwrap();
        let cs = rt_s.create_checkpoint().await.unwrap();
        assert_eq!(
            cg.root, cs.root,
            "gate vs sequential state hash mismatch for {term}"
        );
        assert_eq!(
            cg.log, cs.log,
            "gate vs sequential event log mismatch for {term}"
        );
    }
}

/// The channels an event touches (the per-channel projection of the event log, Law 20): the
/// trigger channel of a produce, the full source set of a consume, and both for a COMM.
fn event_channels(event: &Event) -> Vec<Blake2b256Hash> {
    match event {
        Event::Produce(p) => vec![p.channels_hash],
        Event::Consume(c) => c.channels_hashes.clone(),
        Event::Comm(comm) => {
            let mut channels = comm.consume.channels_hashes.clone();
            channels.extend(comm.produces.iter().map(|p| p.channels_hash));
            channels
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn relaxed_mode_runs_all_corpus_terms_without_error() {
    // The relaxed scheduler must reduce every corpus term to completion without error — including
    // the S.3 cross-channel counterexample and the join re-entry terms — and `evaluate` returns
    // only after the root drain has joined every spawned task, leaving a checkpointable post-state.
    for term in REDUCTION_CORPUS {
        let rt = build_runtime_with_mode(true, EffectMode::Relaxed).await;
        let res = rt.evaluate(term, &fixed_rand()).await.unwrap();
        assert!(
            res.succeeded(),
            "relaxed deploy errors for {term}: {:?}",
            res.errors
        );
        rt.create_checkpoint()
            .await
            .expect("checkpoint after relaxed deploy");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn relaxed_validated_mode_runs_corpus_without_error() {
    // The validated block-path mode (Laws 23–25) dispatches as relaxed at the rholang level —
    // the sequential-reference fallback lives on the casper block path
    // (`RuntimeManager::process_deploy`'s per-deploy re-run) — so at this level every corpus
    // term either reduces without error or fails fast with `SpeculationInvalid`, the Law 24
    // certificate signal the block path turns into the sequential fallback (the free terms'
    // relaxed runs may read state no DFS-earlier effect produced, so either outcome is sound;
    // casper/tests/scheduler.rs asserts the block path never diverges from the sequential
    // reference regardless of which path fired). No other error may surface.
    for term in REDUCTION_CORPUS {
        let rt = build_runtime_with_mode(true, EffectMode::RelaxedValidated).await;
        match rt.evaluate(term, &fixed_rand()).await {
            Ok(res) => assert!(
                res.succeeded(),
                "relaxed-validated deploy errors for {term}: {:?}",
                res.errors
            ),
            Err(RholangError::SpeculationInvalid { .. }) => {}
            Err(e) => panic!("unexpected error for {term}: {e}"),
        }
    }
}

// The former RELAXED_COMM_ONLY_TERMS classification — re-entry and root-sibling terms whose
// standalone install/store events may interleave — is subsumed by the COMM-only projection:
// those terms' per-channel COMM sequences match the sequential reference (only COMM events are
// compared at all), so `relaxed_preserves_same_channel_order` asserts them together with the
// rest of the corpus.

/// Corpus terms whose relaxed outcome is genuinely *free*: their final state — and for some,
/// even their per-channel COMM order — depends on the landing order of independent tasks, so no
/// sequential-reference assertion can be made. They are asserted only to reduce without error
/// (`relaxed_mode_runs_all_corpus_terms_without_error`); the validated block-path mode
/// (`EffectMode::RelaxedValidated`) ships the sequential fallback trace for exactly these.
///
/// The S.3 cross-channel counterexample: the continuation of the receive on `c` produces on
/// `d`, which a later-path sibling also consumes from — `@"out"` receives 1 or 2 depending on
/// the interleaving.
const RELAXED_FREE_TERMS: &[&str] = &[
    r#"new c, d in { c!(1) | d!(2) | d!(3) | for (@x <- c) { d!(x) } | for (@y <- d) { @"out"!(y) } }"#,
    // Join race: whichever produce lands first on `c` (or `d`) determines which pair the join
    // consumes, so the final state itself is free — the S.3 class, join form.
    r#"new c, d in { c!(1) | c!(2) | d!(10) | d!(20) | for (@x <- c; @y <- d) { @"joinrace"!([x, y]) } }"#,
    // Transitive re-entry: the produce matches whichever of the two receives installed first,
    // so the consumed datum (and which continuation fires) is landing-order dependent — the
    // final state is free, the S.3 class, re-entry form.
    r#"new c in { c!(1) | for (@x <- c) { c!(x + 10) } | for (@y <- c) { @"out"!(y) } }"#,
    // Cross-channel re-entry into a join: the join may match the raw `c!(1)`/`d!(2)` pair
    // before the re-entry continuation fires, so whether the continuation ever runs (and the
    // final join output) is landing-order dependent — the final state is free.
    r#"new c, d in { c!(1) | d!(2) | for (@x <- c) { d!(x + 10) } | for (@y <- d; @z <- c) { @"join"!([y, z]) } }"#,
    // Same-channel race: whichever produce lands first after the receive installs COMMs first
    // (a produce-side match prepends the in-flight datum, so the matched datum is
    // landing-order dependent, not sorted-first) — the final state is free, the S.3 class,
    // same-channel form.
    r#"new c in { c!(1) | c!(2) | c!(3) | for (@x <- c) { @"race"!(x) } }"#,
];

/// Project both logs onto every touched channel and compare the per-channel COMM *sequences*
/// (Law 20, `queue_commit_path_ordered`): same-channel commits follow the path-sorted claim
/// order, so the per-channel COMM projections are equal in sequence, not just as multisets.
/// Dispatch-time pre-claiming is what makes this executable — every claim lands in the queue at
/// dispatch time, so a late-landing earlier-path claim (the former persistent-produce
/// inversion) cannot occur. Only COMM events are compared at all: the standalone
/// install/store events interleave around a `Comm` and are not part of the relaxed contract.
fn assert_per_channel_comm_order(relaxed: &[Event], sequential: &[Event], label: &str) {
    let is_comm = |e: &Event| matches!(e, Event::Comm(_));
    let channels: BTreeSet<Blake2b256Hash> = sequential
        .iter()
        .chain(relaxed.iter())
        .filter(|e| is_comm(e))
        .flat_map(event_channels)
        .collect();
    for channel in &channels {
        let relaxed_sub: Vec<&Event> = relaxed
            .iter()
            .filter(|e| is_comm(e) && event_channels(e).contains(channel))
            .collect();
        let sequential_sub: Vec<&Event> = sequential
            .iter()
            .filter(|e| is_comm(e) && event_channels(e).contains(channel))
            .collect();
        assert_eq!(
            relaxed_sub, sequential_sub,
            "per-channel COMM order mismatch for {label} on channel {channel:?}"
        );
    }
}

/// The order-insensitive cross-check: the per-channel COMM *multisets* also match (implied by
/// the sequence equality above; kept as the independent form the relaxed-validated block path's
/// `comm_multisets_match` uses).
fn assert_per_channel_comm_multiset(relaxed: &[Event], sequential: &[Event], label: &str) {
    let is_comm = |e: &Event| matches!(e, Event::Comm(_));
    let channels: BTreeSet<Blake2b256Hash> = sequential
        .iter()
        .chain(relaxed.iter())
        .filter(|e| is_comm(e))
        .flat_map(event_channels)
        .collect();
    for channel in &channels {
        let mut relaxed_sub: Vec<&Event> = relaxed
            .iter()
            .filter(|e| is_comm(e) && event_channels(e).contains(channel))
            .collect();
        let mut sequential_sub: Vec<&Event> = sequential
            .iter()
            .filter(|e| is_comm(e) && event_channels(e).contains(channel))
            .collect();
        relaxed_sub.sort_by_key(|e| format!("{e:?}"));
        sequential_sub.sort_by_key(|e| format!("{e:?}"));
        assert_eq!(
            relaxed_sub, sequential_sub,
            "per-channel COMM multiset mismatch for {label} on channel {channel:?}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn relaxed_preserves_same_channel_order() {
    // Law 20 (executable form): the relaxed scheduler reaches the sequential reference
    // post-state and per-channel COMM *sequence* — same-channel commits follow the path-sorted
    // claim order (`queue_commit_path_ordered`), pinned by dispatch-time pre-claiming: every
    // claim lands in the queue at dispatch, so the persistent-produce inversion (a
    // late-landing earlier-path claim) cannot occur. Only COMM events are compared — the
    // standalone install/store events interleave around a Comm and are not part of the relaxed
    // contract — and the multiset cross-check runs alongside. The S.3 counterexample and the
    // other free terms are asserted to reduce without error, never here — their final state
    // is free.
    for term in REDUCTION_CORPUS {
        if RELAXED_FREE_TERMS.contains(term) {
            continue;
        }
        let rt_r = build_runtime_with_mode(true, EffectMode::Relaxed).await;

        let rt_s = build_runtime(false).await;
        let rand = fixed_rand();
        let rr = rt_r.evaluate(term, &rand).await.unwrap();
        assert!(
            rr.succeeded(),
            "relaxed deploy errors for {term}: {:?}",
            rr.errors
        );
        let rs = rt_s.evaluate(term, &rand).await.unwrap();
        assert!(
            rs.succeeded(),
            "sequential deploy errors for {term}: {:?}",
            rs.errors
        );
        let cr = rt_r.create_checkpoint().await.unwrap();
        let cs = rt_s.create_checkpoint().await.unwrap();
        assert_eq!(
            cr.root, cs.root,
            "relaxed vs sequential state hash mismatch for {term}"
        );
        assert_per_channel_comm_order(&cr.log, &cs.log, term);
        assert_per_channel_comm_multiset(&cr.log, &cs.log, term);
    }
}

#[tokio::test]
async fn match_takes_first_written_branch() {
    // Issue #10: branches were tried in reverse written order. The first branch (literal 1) must
    // win over the later catch-all.
    let (rt, _) = build_runtime_pair().await;
    let res = rt
        .evaluate(
            r#"new x in { match 1 { 1 => { @"ch"!("literal") } x => { @"ch"!("catchall") } } }"#,
            &fixed_rand(),
        )
        .await
        .expect("evaluate");
    assert!(res.succeeded(), "unexpected errors: {:?}", res.errors);
    assert_eq!(
        rt.get_data_par(&chan("ch")).await.unwrap(),
        vec![from_expr(Expr::GString("literal".to_string()))]
    );
}

#[tokio::test]
async fn match_wildcard_branch_matches() {
    // Issue #10: a `_` wildcard pattern never matched. It must catch the non-literal case.
    let (rt, _) = build_runtime_pair().await;
    let res = rt
        .evaluate(
            r#"new x in { match 5 { 0 => { @"ch"!("zero") } _ => { @"ch"!("wild") } } }"#,
            &fixed_rand(),
        )
        .await
        .expect("evaluate");
    assert!(res.succeeded(), "unexpected errors: {:?}", res.errors);
    assert_eq!(
        rt.get_data_par(&chan("ch")).await.unwrap(),
        vec![from_expr(Expr::GString("wild".to_string()))]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn unbounded_recursion_hits_depth_limit_not_stack_overflow() {
    // Issue #11: exploratory deploy of an unbounded recursive term used to overflow the tokio
    // worker stack and abort the whole process. With a generous phlo budget the recursion-depth
    // budget must stop it with a legible error, and the runtime must survive.
    let (rt, _) = build_runtime_pair().await;
    rt.cost().set(Cost::new(1_000_000_000, "test"));
    // Small budget so the test trips it quickly; the node default is much larger.
    rt.set_max_reduce_steps(2_000);
    let res = rt
        .evaluate(
            r#"new return, c in { c!(1) | contract c(@n) = { return!(n) | c!(n - 1) } }"#,
            &fixed_rand(),
        )
        .await
        .expect("evaluate returns Ok");
    assert!(
        res.failed(),
        "expected the reduction-step budget to fail the deploy"
    );
    assert!(
        res.errors
            .iter()
            .any(|e| e.to_string().contains("reduction step budget")),
        "expected a step-budget error, got: {:?}",
        res.errors
    );

    // The node-equivalent invariant: the runtime still reduces ordinary deploys afterwards.
    let ok = rt
        .evaluate(r#"@"ch2"!(42)"#, &fixed_rand())
        .await
        .expect("evaluate");
    assert!(ok.succeeded(), "runtime should still work: {:?}", ok.errors);
    assert_eq!(
        rt.get_data_par(&chan("ch2")).await.unwrap(),
        vec![from_expr(Expr::GInt(42))]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn nested_one_binder_contract_terminates() {
    // Issue #19: a one-binder contract inside a nested `new` re-fired forever. Root cause: `new`
    // passed the *pre-allocation* RNG to its body, so a nested `new` drew the same fresh-name bytes
    // as its parent; `c` collided with the outer `out`, and the contract body re-sent on its own
    // channel. The body must run with the RNG advanced past the freshly-allocated names.
    let (rt, _) = build_runtime_pair().await;
    rt.set_max_reduce_steps(2_000);
    let res = rt
        .evaluate(
            r#"new out in { new c, r in { contract c(x) = { out!("ran") } | c!(*r) } }"#,
            &fixed_rand(),
        )
        .await
        .expect("evaluate");
    assert!(
        res.succeeded(),
        "nested one-binder contract should terminate, got: {:?}",
        res.errors
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn nested_one_binder_contract_terminates_sequentially() {
    // The same issue #19 shape with the concurrent reducer disabled: the RNG bug is in the
    // scheduler-independent `New` resolution, not in the fork-join layer.
    let rt = build_runtime(false).await;
    rt.set_max_reduce_steps(2_000);
    let res = rt
        .evaluate(
            r#"new out in { new c, r in { contract c(x) = { out!("ran") } | c!(*r) } }"#,
            &fixed_rand(),
        )
        .await
        .expect("evaluate");
    assert!(
        res.succeeded(),
        "sequential nested one-binder contract should terminate, got: {:?}",
        res.errors
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn flat_one_binder_contract_terminates() {
    // Control for the issue #19 minimal pair: the same contract under a single `new`.
    let (rt, _) = build_runtime_pair().await;
    rt.set_max_reduce_steps(2_000);
    let res = rt
        .evaluate(
            r#"new out, c, r in { contract c(x) = { out!("ran") } | c!(*r) }"#,
            &fixed_rand(),
        )
        .await
        .expect("evaluate");
    assert!(
        res.succeeded(),
        "flat one-binder contract should terminate, got: {:?}",
        res.errors
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn dropping_runtime_releases_its_space() {
    // Issues #18/#23: a forked exploratory runtime was kept alive forever by two Arc cycles —
    // dispatcher → dispatch-table handler → ContractCall → dispatcher, and dispatcher → eval
    // closure → reducer → dispatcher — so every request retained its whole RSpace/hot store.
    // Dropping the runtime must now release the space.
    let rt = build_runtime(true).await;
    let weak = Arc::downgrade(rt.space());
    drop(rt);
    assert!(
        weak.upgrade().is_none(),
        "runtime kept its RSpace alive through a reference cycle"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn contract_serves_repeated_calls_via_published_name() {
    // Issue #21: a persistent receive (contract) installed by one deploy became unreachable after
    // its first produce-side COMM because RSpace removed its join records while leaving the
    // continuation installed. Two calls to the same published contract must both be served.
    let (rt, _) = build_runtime_pair().await;
    let rand = fixed_rand();

    let publish = r#"new c in { contract c(@x, ret) = { ret!(x) } | @"svc"!!(*c) }"#;
    let res = rt.evaluate(publish, &rand).await.expect("publish evaluate");
    assert!(res.succeeded(), "publish failed: {:?}", res.errors);

    // Two separate programs each look the persistently-published name up and call it once. Both
    // produce-side COMMs against the installed contract must be served (issue #21).
    for n in [1, 2] {
        let term = format!(
            r#"for (c <- @"svc") {{ new r in {{ c!({n}, *r) | for (@v <- r) {{ @"seen{n}"!(v) }} }} }}"#
        );
        let res = rt.evaluate(&term, &rand).await.expect("call evaluate");
        assert!(res.succeeded(), "call {n} failed: {:?}", res.errors);
        assert_eq!(
            rt.get_data_par(&chan(&format!("seen{n}"))).await.unwrap(),
            vec![from_expr(Expr::GInt(n))]
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn cancellation_stops_runaway_reduction() {
    // Issue #12: dropping the outer evaluation future (a wall-clock timeout) does not stop the
    // spawned continuation tasks. The reducer's cooperative cancellation flag must make the
    // detached task tree unwind, and the runtime must remain usable afterwards.
    let (rt, _) = build_runtime_pair().await;
    let rt = Arc::new(rt);
    rt.cost().set(Cost::new(1_000_000_000, "test"));
    // Step budget far away: cancellation is the only thing that can stop this.
    rt.set_max_reduce_steps(1_000_000);

    let canceller = rt.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(500)).await;
        canceller.cancel_reduce();
    });

    let res = rt
        .evaluate(
            r#"new return, loop in { loop!(0) | contract loop(@x) = { loop!(x + 1) } }"#,
            &fixed_rand(),
        )
        .await
        .expect("evaluate returns Ok");
    assert!(res.failed(), "expected cancellation to fail the deploy");
    assert!(
        res.errors
            .iter()
            .any(|e| e.to_string().contains("cancelled")),
        "expected a cancellation error, got: {:?}",
        res.errors
    );

    // The runtime survives and still reduces ordinary deploys.
    let ok = rt
        .evaluate(r#"@"ch3"!(42)"#, &fixed_rand())
        .await
        .expect("evaluate");
    assert!(ok.succeeded(), "runtime should still work: {:?}", ok.errors);
    assert_eq!(
        rt.get_data_par(&chan("ch3")).await.unwrap(),
        vec![from_expr(Expr::GInt(42))]
    );
}

/// **The golden file's provenance, asserted rather than assumed.** `execution.tsv`'s rows are
/// `rust-regression-pinned`: the rholang execution pipeline has **no** Scala oracle in `legacy/`, so
/// they pin the port against its own past behaviour and are *not* evidence of Scala agreement. This
/// test makes that explicit — if a Scala oracle is ever written, updating this assertion is the
/// deliberate act that reclassifies the file.
#[test]
fn the_execution_goldens_declare_their_provenance() {
    let rows = common::golden_rows("execution");
    assert!(!rows.is_empty(), "the golden file must have rows");
    for (id, value, provenance) in rows {
        assert!(
            !value.is_empty(),
            "{id} has an empty value: the rows are regression pins"
        );
        assert_eq!(
            provenance, "rust-regression-pinned",
            "{id}: the rholang pipeline has no Scala oracle, so a row claiming `scala-ground-truth` \
             would be a false differential claim"
        );
    }
}

/// **Golden-drift guard.** Every row of `execution.tsv` must be loaded by a test in this file: the
/// three cases below are the file's whole content, so a row added without a test (or a test that
/// stops reading a row) fails here rather than leaving an unasserted vector behind.
#[test]
fn every_execution_golden_row_is_consumed() {
    const CONSUMED: &[&str] = &["empty_state", "exec_deploy_42", "replay_deploy_42"];
    let rows = common::golden_rows("execution");
    assert_eq!(rows.len(), CONSUMED.len(), "row count");
    for case in CONSUMED {
        assert!(
            rows.iter().any(|(id, _, _)| id == case),
            "{case} is missing from the golden file"
        );
        assert!(
            load_golden(case, "execution").is_some(),
            "{case} does not load"
        );
    }
}

/// The parse is charged (AUDIT F-2).
///
/// `evaluate_with_env` sampled `total_charged()` *after* parsing, so the parse was neither charged
/// against the deploy's budget nor counted in the cost it reported. `Costs::parsing_cost` sat in the
/// cost table called from nowhere, and the Scala charges `parsingCost` ahead of `sourceToADT`. The
/// consequence was a free lunch: a `phlo_limit = 0` deploy got a full parse and normalize for nothing,
/// and the term only had to be large, not clever.
#[tokio::test]
async fn the_reported_cost_includes_the_parse() {
    let rt = build_runtime(false).await;
    let term = r#"@"chan"!(42)"#;
    let res = rt.evaluate(term, &fixed_rand()).await.expect("evaluate");
    assert!(
        res.cost.value >= term.len() as i64,
        "a {}-byte term must be charged at least its own length; got {}",
        term.len(),
        res.cost.value
    );
}

/// **`indexOf` and `contains` are charged for a scan, not for their lengths** (AUDIT F-3).
///
/// Both walk the haystack a window at a time and compare each window against the needle, so the worst
/// case is `n · m` — a haystack of `"aaa…a"` against a needle of `"aaa…b"` compares nearly the whole
/// needle at every position. The charge was `n + m`. `startsWith`/`endsWith` really are `n + m` and
/// keep that charge; the scanning pair does not.
#[tokio::test]
async fn a_substring_search_is_charged_for_its_worst_case() {
    // 2 000 characters searched for a 1 000-character needle that matches everywhere but the last
    // position: ~10⁶ comparisons, charged as 3 000 under the old `n + m`.
    let hay = "a".repeat(2_000);
    let needle = format!("{}b", "a".repeat(999));
    let term = format!(r#"@"out"!("{hay}".indexOf("{needle}"))"#);

    let tight = build_runtime(false).await;
    tight.cost().set(Cost::new(500_000, "deploy"));
    let refused = tight
        .evaluate(&term, &fixed_rand())
        .await
        .expect("no node fault");
    assert!(
        refused
            .errors
            .iter()
            .any(|e| matches!(e, RholangError::OutOfPhlogistonsError)),
        "a worst-case scan must be charged for its worst case: {:?}",
        refused.errors
    );
}

/// **The bit operations (RCHIP #12) parse and run end to end, and a left shift is charged for the
/// integer it builds** — before building it, so `1.shiftLeft(2^40)` runs out of phlo instead of
/// allocating 128 GiB. The left shift is the one bit operation whose result can outgrow its operands.
#[tokio::test]
async fn bit_operations_run_and_a_left_shift_is_charged_for_its_result() {
    let rt = build_runtime(false).await;
    let term = r#"@"out"!([12.bitAnd(10), 12.bitOr(10), 12.bitXor(10), 0.bitNot(),
        1.shiftLeft(64), (-7).shiftRight(1), (-1).shiftRightUnsigned(60),
        "f00f".hexToBytes().bitXor("ffff".hexToBytes())])"#;
    let res = rt.evaluate(term, &fixed_rand()).await.expect("evaluate");
    assert!(res.errors.is_empty(), "{:?}", res.errors);

    let tight = build_runtime(false).await;
    tight.cost().set(Cost::new(1_000_000, "deploy"));
    let refused = tight
        .evaluate(r#"@"out"!(1.shiftLeft(1099511627776))"#, &fixed_rand())
        .await
        .expect("no node fault");
    assert!(
        refused
            .errors
            .iter()
            .any(|e| matches!(e, RholangError::OutOfPhlogistonsError)),
        "a huge left shift must run out of phlo: {:?}",
        refused.errors
    );
}

/// **A set difference is charged for the product of its operands, not one of them** (AUDIT F-3).
///
/// `a.diff(b)` filters `a` by `!b.contains(p)`, and `contains` on a set is a linear scan, so the work
/// is `|a| · |b|` while the charge was `3 · |b|`. Two 500-element sets cost 1 500 phlo and compared
/// 250 000 times: the amplification is unbounded in the sizes, and it is why the per-block phlo cap
/// could not contain a block — a cap bounds work only when a phlo buys bounded work.
///
/// The budget sits above the old total and below the new one, which is what makes this a test of the
/// diff charge rather than of the parse or the produce.
#[tokio::test]
async fn a_set_difference_is_charged_for_the_product() {
    let join = |lo: i64| {
        (lo..lo + 500)
            .map(|i| i.to_string())
            .collect::<Vec<_>>()
            .join(", ")
    };
    let term = format!(
        r#"@"out"!(([{}].toSet()).diff([{}].toSet()))"#,
        join(0),
        join(1_000)
    );

    let tight = build_runtime(false).await;
    tight.cost().set(Cost::new(100_000, "deploy"));
    let refused = tight
        .evaluate(&term, &fixed_rand())
        .await
        .expect("no node fault");
    assert!(
        refused
            .errors
            .iter()
            .any(|e| matches!(e, RholangError::OutOfPhlogistonsError)),
        "a 500 x 500 difference must be charged for the product: {:?}",
        refused.errors
    );
}

/// And the charge lands on the *budget*, not merely in the report: a deploy whose phlo limit cannot
/// cover its own parse is refused before the term runs (AUDIT F-2).
///
/// The term is mostly padding, so it is long — a large parse cost — but does almost no work. That is
/// what makes this a test of the *parse* charge rather than of the reduction's own charges: a budget
/// one short of the term's length fails, and the same term with several times that budget succeeds. On
/// the old code the tight budget would also have succeeded, because the parse cost nothing and the
/// reduction is cheap — which is the free lunch the zero-phlo path gave away.
#[tokio::test]
async fn a_budget_below_the_parse_cost_refuses_the_deploy() {
    let term = format!(r#"@"chan"!(42){}"#, " ".repeat(200));
    let parse = term.len() as i64;

    let tight = build_runtime(false).await;
    tight.cost().set(Cost::new(parse - 1, "deploy"));
    let refused = tight
        .evaluate(&term, &fixed_rand())
        .await
        .expect("an unaffordable parse is a failed deploy, not a node fault");
    assert!(
        refused
            .errors
            .iter()
            .any(|e| matches!(e, RholangError::OutOfPhlogistonsError)),
        "a budget one below the parse cost must exhaust it; got {:?}",
        refused.errors
    );

    let roomy = build_runtime(false).await;
    roomy.cost().set(Cost::new(parse * 4, "deploy"));
    let ran = roomy
        .evaluate(&term, &fixed_rand())
        .await
        .expect("evaluate");
    assert!(
        ran.succeeded(),
        "the same term with room to parse must run — so the refusal above is the parse, not the work: {:?}",
        ran.errors
    );
}

/// **A message queue built on peeks delivers every item, or this test says so.** (Issue #40, porting
/// upstream `rchain/rchain#3479`.)
///
/// The queue is a linked list of channel nodes carrying `(value, next)`, and both the subscriber's
/// walk (`for (value, next <<- curr)`) and the publisher's tail read (`for (_ <<- tail)`) are **peeks**.
/// The reported symptom is that a run stops early — one to three of four items, nondeterministically,
/// for both explore and deploy, on a testnet and on a local node — so the assertion is not "it works"
/// but "all four arrive **and** the program terminates", which is what `done` pins: it is reached only
/// after the fourth publish is acked, so a run that stalls leaves it absent while `evaluate` returns.
///
/// **Two modes, and they are not symmetric.** Under `Sequential` the four deliverables are required.
/// Under `RelaxedValidated` the block-path mode may legitimately report `SpeculationInvalid` — that is
/// the Law 24 fallback, not a peek defect — so that mode is required to deliver all four *or* say so
/// (the same split `relaxed_validated_mode_runs_corpus_without_error` makes).
///
/// **Falsified by construction, and the result is the interesting part.** Replacing the program's two
/// peeks with consumes — `for (value, next <- curr)` and `for (_ <- tail)`, nothing else changed —
/// delivers **one** item of the four, which is the reported symptom exactly. So the symptom is
/// peek-specific, the port's peek path does not exhibit it, and this test can fail for the reason it
/// exists rather than only for a bad fixture.
///
/// **What this test is the only witness for.** Peek is deliberately outside the Lean domain — the
/// model says so (`spec/RChain/Surface.lean`: "`peek` is `<<-` and is out of the domain", and
/// `Corpus.lean` records that a peek "would have to state its own verdict rather than derive") — so no
/// law row covers the linear-read path this program exercises end to end. The family has been fixed
/// before (#19, #20, #22, #23) and this is its customer; before this test, nothing ran the whole queue.
#[tokio::test(flavor = "multi_thread")]
async fn a_message_queue_built_on_peeks_delivers_every_item() {
    // The issue's program, with the harness's stdout replaced by a `@"log"` channel — the repository's
    // tests read channels, not stdout — and `done` added so termination is observable rather than
    // inferred from `evaluate` returning.
    const QUEUE: &str = r#"
new listener, mq, seq in {
  seq!(0) |
  contract listener(value, ack) = {
    for (n <- seq) {
      @"log"!(*n, *value) | seq!(*n + 1) | ack!(Nil)
    }
  } |
  contract mq(ret) = {
    new head, tail, pub, sub in {
      tail!(*head) |
      ret!(*pub, *sub) |
      contract sub(l) = {
        new loop, ack in {
          loop!(*head) |
          contract loop(curr) = {
            for (value, next <<- curr) {
              l!(*value, *ack) |
              for (_ <- ack) { loop!(*next) }
            }
          }
        }
      } |
      contract pub(value, ret) = {
        new newTail in {
          for (end <- tail) {
            end!(*value, *newTail) | tail!(*newTail) |
            for (_ <<- tail) { ret!(Nil) }
          }
        }
      }
    }
  } |
  new ack, pair in {
    mq!(*pair) |
    for (pub, sub <- pair) {
      sub!(*listener) |
      pub!("one", *ack) | for (_ <- ack) {
      pub!("two", *ack) | for (_ <- ack) {
      pub!("three", *ack) | for (_ <- ack) {
      pub!("four", *ack) | for (_ <- ack) {
        @"done"!(Nil)
      }}}}
    }
  }
}
"#;

    let expected: Vec<rchain_models::ast::Par> = ["one", "two", "three", "four"]
        .into_iter()
        .map(|s| from_expr(Expr::GString(s.to_string())))
        .collect();

    for mode in [EffectMode::Sequential, EffectMode::RelaxedValidated] {
        let rt = build_runtime_with_mode(true, mode).await;
        // The block-path mode dispatches relaxed and may legitimately raise the Law 24 certificate
        // signal rather than reduce — the same allowance `relaxed_validated_mode_runs_corpus_without_error`
        // makes, and no other error is excused under either mode.
        let res = match rt.evaluate(QUEUE, &fixed_rand()).await {
            Ok(res) => res,
            Err(RholangError::SpeculationInvalid { .. })
                if mode == EffectMode::RelaxedValidated =>
            {
                continue;
            }
            Err(e) => panic!("the queue must not error under {mode:?}: {e}"),
        };
        assert!(
            res.succeeded(),
            "the queue must run to completion under {mode:?}: {:?}",
            res.errors
        );
        // The log holds `(n, value)` pairs, and the **n is what makes this an order assertion**:
        // the listener labels each delivery, so the sequence is carried in the data rather than
        // inferred from the order the tuple space happens to read back. (It reads back prepended —
        // the four arrive reversed by datum — which is a property of the store, not of the queue, and
        // a test about peek semantics should not be pinned to it.)
        let log = rt.get_data_par(&chan("log")).await.unwrap();
        assert_eq!(
            log.len() % 2,
            0,
            "the log is pairs, so an odd count means a delivery was half-written: {log:?}"
        );
        let mut delivered: Vec<(i64, rchain_models::ast::Par)> = log
            .chunks(2)
            .map(|pair| {
                let n = match pair[0].exprs.first() {
                    Some(Expr::GInt(n)) => *n,
                    other => panic!("a log label that is not an integer: {other:?}"),
                };
                (n, pair[1].clone())
            })
            .collect();
        delivered.sort_by_key(|(n, _)| *n);

        assert_eq!(
            delivered.len(),
            expected.len(),
            "all four items must be delivered under {mode:?} — the reported symptom is one to three,              and the log is {log:?}"
        );
        assert_eq!(
            delivered
                .iter()
                .map(|(_, par)| par.clone())
                .collect::<Vec<_>>(),
            expected,
            "and in publish order, which the labels make checkable under {mode:?}"
        );
        assert_eq!(
            delivered.iter().map(|(n, _)| *n).collect::<Vec<_>>(),
            vec![0, 1, 2, 3],
            "with no gap in the sequence, so a lost delivery cannot hide behind a later label,              under {mode:?}"
        );
        assert_eq!(
            rt.get_data_par(&chan("done")).await.unwrap(),
            vec![rchain_models::ast::Par::default()],
            "and the fourth ack must be reached, which a stalled run cannot do under {mode:?}"
        );
    }
}

#[tokio::test]
async fn nested_fresh_send_wakes_both_waiting_peeks() {
    let (rt, _) = common::build_runtime_pair_with_join_cleanup(Some(
        rchain_rspace::rspace::JoinCleanupMode::PreserveWaiting,
    ))
    .await;
    let result = rt
        .evaluate(
            r#"new ex1 in {
              for (@a <<- ex1) { @"n765-reader-a"!(1) } |
              for (@a <<- ex1) { @"n765-reader-b"!(2) } |
              new n in { ex1!(*n) }
            }"#,
            &fixed_rand(),
        )
        .await
        .unwrap();
    assert!(result.succeeded(), "{:?}", result.errors);
    for (name, value) in [("n765-reader-a", 1), ("n765-reader-b", 2)] {
        assert_eq!(
            rt.get_data_par(&chan(name)).await.unwrap(),
            vec![from_expr(Expr::GInt(value))],
        );
    }
}
