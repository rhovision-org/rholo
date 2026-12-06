//! The `amount` layer: the node's ERTP amount math on the cases the generic model answers.
//!
//! `spec/conformance/amount.tsv` is emitted by `lake exe rchain-corpus --layer amount` from
//! `Rchain/AmountCorpus.lean`, where each row's answer comes from `Rchain/AmountMath.lean`: `ℕ`,
//! sets with **disjoint** union, and copy-bags. This file is the other party: it runs
//! `native_state::amount_add` and `amount_subtract`, and the sets' and bags' `is_subset`, on the
//! same amounts, and reports every row where the two disagree, all at once.
//!
//! Two disagreements are expected while the node's design catches up with the model:
//!
//! - a set `add` of two overlapping sets: the node answers the union; the model refuses, since
//!   union forgets the overlap and `(x + y) - y = x` would fail.
//! - a nat `add` past `i64::MAX`: the model's naturals are unbounded; the node's are `NonNegI64`.

use rchain_models::ast::Par;
use rchain_models::rholang::RhoType::{RhoNumber, RhoString};
use rchain_rholang::native_state::{
    amount_add, amount_subtract, Amount, BrandKind, CanonicalBag, CanonicalSet,
};
use rchain_shared::refined::NonNegI64;

/// The corpus's declared size (`Rchain/AmountCorpus.lean`'s `caseCount`).
const AMOUNT_CASES: usize = 543;

/// `{a,b}` → the labels; `{a:2,b:1}` → label, count pairs.
fn braces(text: &str) -> Vec<&str> {
    let inner = text
        .strip_prefix('{')
        .and_then(|t| t.strip_suffix('}'))
        .unwrap_or_else(|| panic!("not a braced amount: {text}"));
    if inner.is_empty() {
        Vec::new()
    } else {
        inner.split(',').collect()
    }
}

/// The amount a row spells, or `None` for a nat the node can't hold.
fn parse(kind: BrandKind, text: &str) -> Option<Amount> {
    match kind {
        BrandKind::Nat => {
            let n: i64 = text.parse().ok()?;
            Some(Amount::Nat(NonNegI64::try_from(n).ok()?))
        }
        BrandKind::Set => {
            let pars: Vec<Par> = braces(text)
                .into_iter()
                .map(|label| RhoString::apply(label.to_string()))
                .collect();
            Some(Amount::Set(
                CanonicalSet::from_pars(pars).expect("a corpus set"),
            ))
        }
        BrandKind::CopyBag => {
            let pairs: Vec<(Par, Par)> = braces(text)
                .into_iter()
                .map(|entry| {
                    let (label, count) = entry.split_once(':').expect("label:count");
                    (
                        RhoString::apply(label.to_string()),
                        RhoNumber::apply(count.parse().expect("a count")),
                    )
                })
                .collect();
            Some(Amount::CopyBag(
                CanonicalBag::from_pairs(&pairs).expect("a corpus bag"),
            ))
        }
    }
}

/// The amount in the corpus's spelling, labels in order.
fn show(amount: &Amount) -> String {
    match amount {
        Amount::Nat(n) => i64::from(*n).to_string(),
        Amount::Set(set) => {
            let mut labels: Vec<&str> = set
                .elements()
                .iter()
                .map(|p| RhoString::unapply(p).expect("a string element"))
                .collect();
            labels.sort_unstable();
            format!("{{{}}}", labels.join(","))
        }
        Amount::CopyBag(bag) => {
            let mut entries: Vec<(String, i64)> = bag
                .pairs()
                .iter()
                .map(|(label, count)| {
                    (
                        RhoString::unapply(label)
                            .expect("a string label")
                            .to_string(),
                        RhoNumber::unapply(count).expect("a count"),
                    )
                })
                .collect();
            entries.sort_unstable();
            let entries: Vec<String> = entries.iter().map(|(l, c)| format!("{l}:{c}")).collect();
            format!("{{{}}}", entries.join(","))
        }
    }
}

/// `y ≤ x`, the node's way: the subset order for sets and bags, `>=` for nats.
fn is_gte(x: &Amount, y: &Amount) -> bool {
    match (x, y) {
        (Amount::Nat(x), Amount::Nat(y)) => i64::from(*x) >= i64::from(*y),
        (Amount::Set(x), Amount::Set(y)) => y.is_subset(x),
        (Amount::CopyBag(x), Amount::CopyBag(y)) => y.is_subset(x),
        _ => panic!("a corpus row mixes kinds"),
    }
}

/// The node's answer to one row, in the corpus's spelling.
fn node_answer(kind: BrandKind, op: &str, x: &Amount, y: &Amount) -> String {
    match op {
        "add" => match amount_add(kind, x, y, "corpus") {
            Ok(sum) => show(&sum),
            Err(_) => "none".to_string(),
        },
        "subtract" => match amount_subtract(kind, x, y, "corpus") {
            Ok(Ok(left)) => show(&left),
            Ok(Err(_)) => "none".to_string(),
            Err(e) => panic!("subtract refused the kind: {e}"),
        },
        "isGTE" => is_gte(x, y).to_string(),
        other => panic!("unknown operation {other}"),
    }
}

#[test]
fn the_node_agrees_with_the_model_on_every_amount_case() {
    let path =
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../spec/conformance/amount.tsv");
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| {
        panic!(
            "read {}: {e}\n(run tools/emit-lean-corpus.sh)",
            path.display()
        )
    });

    let mut cases = 0usize;
    let mut disagreements = Vec::new();
    for (i, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let columns: Vec<&str> = line.split('\t').collect();
        let [layer, kind, op, x, y, expected] = columns[..] else {
            panic!("corpus line {}: expected 6 columns: {line}", i + 1);
        };
        assert_eq!(layer, "amount", "corpus line {}: unexpected layer", i + 1);
        let kind = BrandKind::parse(kind)
            .unwrap_or_else(|| panic!("corpus line {}: unknown kind {kind}", i + 1));
        cases += 1;

        let actual = match (parse(kind, x), parse(kind, y)) {
            (Some(x), Some(y)) => node_answer(kind, op, &x, &y),
            _ => "unrepresentable".to_string(),
        };
        if actual != expected {
            disagreements.push(format!(
                "{} {op} {x} {y}: model {expected}, node {actual}",
                kind.as_str()
            ));
        }
    }

    assert_eq!(
        cases, AMOUNT_CASES,
        "spec/conformance/amount.tsv has {cases} cases; the model declares {AMOUNT_CASES}"
    );
    assert!(
        disagreements.is_empty(),
        "the node disagrees with the model (Rchain/AmountMath.lean) on {} of {cases} cases:\n{}",
        disagreements.len(),
        disagreements.join("\n")
    );
}
