//! **The consensus outbox validator agrees with the CapTP bridge** (#688 A6/D6).
//!
//! `rholang` is compiled for `wasm32-unknown-unknown` and cannot depend on `rchain-ocapn`, so the
//! outbox's "can this payload cross?" rule is a mirror of `par_value::par_to_value`. A mirror that
//! drifts is worse than no check: an intent accepted by consensus would fail in a worker with no
//! state to report it against. This test pins the two over every arm of the rule, including the
//! nested ones, in both directions of acceptance.
//!
//! It is a corpus, not a proptest: the rule is a total function of the AST shape, and the corpus
//! names each refusal arm so a failure says which one disagreed.

use rchain_models::ast::{
    Bundle, EList, ETuple, Expr, GUnforgeable, Par, ParMap, ParSet, Send, Var,
};
use rchain_ocapn::par_value::par_to_value;
use rchain_rholang::outbox::outbox_args_are_crossable;

fn ground(expr: Expr) -> Par {
    Par {
        exprs: vec![expr],
        ..Default::default()
    }
}

fn list(items: Vec<Par>) -> Par {
    ground(Expr::EList(EList {
        ps: items,
        ..Default::default()
    }))
}

fn tuple(items: Vec<Par>) -> Par {
    ground(Expr::ETuple(ETuple {
        ps: items,
        ..Default::default()
    }))
}

fn map(items: Vec<(Par, Par)>) -> Par {
    ground(Expr::EMap(ParMap {
        kvs: items,
        ..Default::default()
    }))
}

/// Every shape the rule distinguishes, accepted or refused.
fn corpus() -> Vec<Par> {
    let s = |v: &str| ground(Expr::GString(v.to_string()));
    let i = |v: i64| ground(Expr::GInt(v));
    vec![
        // Accepted.
        ground(Expr::GBool(true)),
        i(7),
        ground(Expr::GBigInt(
            "1180591620717411303424".parse().expect("a big integer"),
        )),
        s("text"),
        ground(Expr::GUri("rho:x".to_string())),
        ground(Expr::GByteArray(vec![1, 2, 3])),
        list(vec![i(1), s("two"), ground(Expr::GBool(false))]),
        list(Vec::new()),
        tuple(vec![i(1), s("two")]),
        tuple(Vec::new()),
        map(vec![(s("a"), i(1)), (s("b"), s("two"))]),
        map(Vec::new()),
        list(vec![tuple(vec![map(vec![(s("deep"), list(vec![i(9)]))])])]),
        // Refused.
        Par::default(), // Nil
        Par {
            exprs: vec![Expr::GInt(1), Expr::GInt(2)],
            ..Default::default()
        }, // parallel composition
        Par {
            unforgeables: vec![GUnforgeable::GSysAuthToken],
            ..Default::default()
        },
        Par {
            bundles: vec![Bundle {
                body: Box::new(Par::default()),
                write_flag: false,
                read_flag: false,
            }],
            ..Default::default()
        },
        Par {
            sends: vec![Send {
                chan: Box::new(Par::default()),
                data: Vec::new(),
                persistent: false,
                ..Default::default()
            }],
            ..Default::default()
        },
        ground(Expr::ESet(ParSet {
            ps: vec![i(1)],
            ..Default::default()
        })),
        ground(Expr::EList(EList {
            ps: Vec::new(),
            remainder: Some(Box::new(Var::Wildcard)),
            ..Default::default()
        })),
        ground(Expr::EMap(ParMap {
            kvs: vec![(i(1), s("value"))],
            ..Default::default()
        })),
        ground(Expr::EMap(ParMap {
            kvs: Vec::new(),
            remainder: Some(Box::new(Var::Wildcard)),
            ..Default::default()
        })),
        ground(Expr::ENot(Box::new(ground(Expr::GBool(true))))),
        ground(Expr::EMethod(rchain_models::ast::EMethod {
            method_name: "nth".to_string(),
            target: Box::new(list(vec![i(1)])),
            arguments: Vec::new(),
            ..Default::default()
        })),
        // A nested refusal must propagate from every container.
        list(vec![ground(Expr::ESet(ParSet {
            ps: vec![i(1)],
            ..Default::default()
        }))]),
        tuple(vec![Par {
            unforgeables: vec![GUnforgeable::GSysAuthToken],
            ..Default::default()
        }]),
        map(vec![(
            s("k"),
            ground(Expr::ENot(Box::new(ground(Expr::GBool(true))))),
        )]),
    ]
}

#[test]
fn the_consensus_outbox_validator_agrees_with_the_captp_bridge() {
    for par in corpus() {
        let ours = outbox_args_are_crossable(&par);
        let bridge = par_to_value(&par);
        assert_eq!(
            ours.is_ok(),
            bridge.is_ok(),
            "the outbox mirror and the CapTP bridge disagree on {par:?}:\n  outbox: {ours:?}\n  bridge: {bridge:?}"
        );
        if let Err(reason) = ours {
            assert!(
                reason.starts_with("outbox:"),
                "an outbox refusal names its rule: {reason}"
            );
        }
    }
}
