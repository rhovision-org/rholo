//! Semantic hardening suite for high-risk Rholang compositions.
//!
//! The cases live under `tests/hardening/cases/`; `manifest.json` declares what each case must
//! announce on the shared collector channel and which data or waiters must remain. The runner
//! executes each case through the real runtime pair under both join-cleanup policies and requires
//! replay to reproduce the committed state. It deliberately does not compare scheduler traces:
//! obligations and observed state are the oracle.

mod common;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use common::build_runtime_pair_with_join_cleanup;
use rchain_crypto::hash::blake2b512_random::Blake2b512Random;
use rchain_models::ast::{Expr, Par};
use rchain_models::par_ops::from_expr;
use rchain_models::sorted::SortedProc;
use rchain_rspace::rspace::JoinCleanupMode;
use serde_json::Value;

/// Contracts announce obligations by sending string tokens here.
const COLLECTOR: &str = "__hardening_collector__";

fn fixed_rand() -> Blake2b512Random {
    Blake2b512Random::from_init(&[0u8; 32])
}

fn chan(name: &str) -> SortedProc {
    SortedProc::new(from_expr(Expr::GString(name.to_string())))
}

#[derive(Clone, Debug)]
enum Datum {
    Str(String),
    Int(i64),
}

#[derive(Clone, Debug)]
struct Outcome {
    exact: Option<Vec<String>>,
    one_of: Option<Vec<Vec<String>>>,
    data: BTreeMap<String, Vec<Datum>>,
    waiters: BTreeMap<String, usize>,
}

#[derive(Clone, Debug)]
struct Scenario {
    id: String,
    contract: String,
    budget: i64,
    preserve: Outcome,
    legacy: Outcome,
}

fn suite_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/hardening")
}

fn parse_strings(value: &Value, field: &str) -> Result<Vec<String>, String> {
    value
        .as_array()
        .ok_or_else(|| format!("{field} must be an array"))?
        .iter()
        .map(|v| {
            v.as_str()
                .map(str::to_string)
                .ok_or_else(|| format!("{field} entries must be strings"))
        })
        .collect()
}

fn parse_datum(value: &Value) -> Result<Datum, String> {
    if let Some(s) = value.as_str() {
        return Ok(Datum::Str(s.to_string()));
    }
    if let Some(i) = value.as_i64() {
        return Ok(Datum::Int(i));
    }
    Err(format!("unsupported datum {value}"))
}

fn parse_outcome(value: &Value) -> Result<Outcome, String> {
    let exact = value
        .get("exact")
        .map(|v| parse_strings(v, "exact"))
        .transpose()?;
    let one_of = match value.get("one_of") {
        Some(v) => {
            let alternatives = v
                .as_array()
                .ok_or_else(|| "one_of must be an array".to_string())?;
            Some(
                alternatives
                    .iter()
                    .map(|alt| parse_strings(alt, "one_of entry"))
                    .collect::<Result<Vec<_>, _>>()?,
            )
        }
        None => None,
    };
    if exact.is_some() == one_of.is_some() {
        return Err("an outcome needs exactly one of `exact` or `one_of`".to_string());
    }

    let mut data = BTreeMap::new();
    if let Some(map) = value.get("data") {
        let map = map
            .as_object()
            .ok_or_else(|| "data must be an object".to_string())?;
        for (channel, values) in map {
            let values = values
                .as_array()
                .ok_or_else(|| format!("data.{channel} must be an array"))?
                .iter()
                .map(parse_datum)
                .collect::<Result<Vec<_>, _>>()?;
            data.insert(channel.clone(), values);
        }
    }

    let mut waiters = BTreeMap::new();
    if let Some(map) = value.get("waiters") {
        let map = map
            .as_object()
            .ok_or_else(|| "waiters must be an object".to_string())?;
        for (channel, count) in map {
            let count = count
                .as_u64()
                .ok_or_else(|| format!("waiters.{channel} must be an unsigned integer"))?;
            waiters.insert(channel.clone(), count as usize);
        }
    }

    Ok(Outcome {
        exact,
        one_of,
        data,
        waiters,
    })
}

fn parse_scenario(value: &Value) -> Result<Scenario, String> {
    let id = value
        .get("id")
        .and_then(Value::as_str)
        .ok_or_else(|| "case id must be a string".to_string())?
        .to_string();
    let contract = value
        .get("contract")
        .and_then(Value::as_str)
        .ok_or_else(|| format!("{id}: contract must be a string"))?
        .to_string();
    let preserve = parse_outcome(
        value
            .get("preserve")
            .ok_or_else(|| format!("{id}: missing preserve outcome"))?,
    )?;
    let legacy = match value.get("legacy") {
        Some(v) => parse_outcome(v)?,
        None => preserve.clone(),
    };
    let budget = value
        .get("budget")
        .and_then(Value::as_i64)
        .unwrap_or(20_000);
    Ok(Scenario {
        id,
        contract,
        budget,
        preserve,
        legacy,
    })
}

fn scenarios() -> Vec<Scenario> {
    let path = suite_dir().join("manifest.json");
    let text = fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    let manifest: Value =
        serde_json::from_str(&text).unwrap_or_else(|e| panic!("parse {}: {e}", path.display()));
    manifest
        .get("cases")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("{} has no cases array", path.display()))
        .iter()
        .map(|v| parse_scenario(v).unwrap_or_else(|e| panic!("{}: {e}", path.display())))
        .collect()
}

fn datum_par(datum: &Datum) -> Par {
    match datum {
        Datum::Str(s) => from_expr(Expr::GString(s.clone())),
        Datum::Int(i) => from_expr(Expr::GInt(*i)),
    }
}

fn token_par(token: &str) -> Par {
    from_expr(Expr::GString(token.to_string()))
}

fn same_multiset(actual: &[Par], expected: &[Par]) -> bool {
    if actual.len() != expected.len() {
        return false;
    }
    let mut used = vec![false; actual.len()];
    for want in expected {
        let Some(index) = actual
            .iter()
            .enumerate()
            .position(|(i, got)| !used[i] && got == want)
        else {
            return false;
        };
        used[index] = true;
    }
    true
}

fn check_collector(actual: &[Par], outcome: &Outcome) -> Result<(), String> {
    let matched = if let Some(expected) = &outcome.exact {
        let expected = expected.iter().map(|t| token_par(t)).collect::<Vec<_>>();
        same_multiset(actual, &expected)
    } else {
        outcome.one_of.as_ref().is_some_and(|alternatives| {
            alternatives.iter().any(|expected| {
                let expected = expected.iter().map(|t| token_par(t)).collect::<Vec<_>>();
                same_multiset(actual, &expected)
            })
        })
    };
    if matched {
        Ok(())
    } else {
        Err(format!(
            "collector mismatch: got {actual:?}, expected {:?}",
            outcome.exact
        ))
    }
}

async fn run_case(
    scenario: &Scenario,
    mode: JoinCleanupMode,
    outcome: &Outcome,
) -> Result<(), String> {
    let term = fs::read_to_string(suite_dir().join("cases").join(&scenario.contract))
        .map_err(|e| format!("read {}: {e}", scenario.contract))?;
    let (rt, replay) = build_runtime_pair_with_join_cleanup(Some(mode)).await;
    rt.set_max_reduce_steps(scenario.budget);

    let before = rt
        .create_checkpoint()
        .await
        .map_err(|e| format!("before checkpoint: {e:?}"))?;
    let result = rt
        .evaluate(&term, &fixed_rand())
        .await
        .map_err(|e| format!("evaluate: {e:?}"))?;
    if !result.succeeded() {
        return Err(format!("evaluation failed: {:?}", result.errors));
    }
    let after = rt
        .create_checkpoint()
        .await
        .map_err(|e| format!("after checkpoint: {e:?}"))?;

    let collected = rt
        .get_data_par(&chan(COLLECTOR))
        .await
        .map_err(|e| format!("read collector: {e:?}"))?;
    check_collector(&collected, outcome)?;

    for (channel, expected) in &outcome.data {
        let actual = rt
            .get_data_par(&chan(channel))
            .await
            .map_err(|e| format!("read {channel}: {e:?}"))?;
        let expected = expected.iter().map(datum_par).collect::<Vec<_>>();
        if !same_multiset(&actual, &expected) {
            return Err(format!("{channel}: got {actual:?}, expected {expected:?}"));
        }
    }

    for (channel, expected) in &outcome.waiters {
        let actual = rt
            .get_continuation_par(&[chan(channel)])
            .await
            .map_err(|e| format!("read waiter on {channel}: {e:?}"))?;
        if actual.len() != *expected {
            return Err(format!(
                "{channel}: {} waiting continuations, expected {expected}",
                actual.len()
            ));
        }
    }

    replay
        .reset(before.root)
        .await
        .map_err(|e| format!("replay reset: {e:?}"))?;
    replay.rig(after.log.clone()).await;
    let replayed = replay
        .evaluate(&term, &fixed_rand())
        .await
        .map_err(|e| format!("replay evaluate: {e:?}"))?;
    if !replayed.succeeded() {
        return Err(format!("replay failed: {:?}", replayed.errors));
    }
    replay
        .check_replay_data()
        .await
        .map_err(|e| format!("replay data check: {e:?}"))?;
    let replay_after = replay
        .create_checkpoint()
        .await
        .map_err(|e| format!("replay checkpoint: {e:?}"))?;
    if replay_after.root != after.root {
        return Err(format!(
            "replay root {:?} != play root {:?}",
            replay_after.root, after.root
        ));
    }
    Ok(())
}

#[tokio::test]
async fn hardening_cases_hold_in_both_modes_and_replay() {
    let mut failures = Vec::new();
    for scenario in scenarios() {
        for (name, mode, outcome) in [
            (
                "preserve",
                JoinCleanupMode::PreserveWaiting,
                &scenario.preserve,
            ),
            ("legacy", JoinCleanupMode::Legacy, &scenario.legacy),
        ] {
            if let Err(error) = run_case(&scenario, mode, outcome).await {
                failures.push(format!("{} [{name}]: {error}", scenario.id));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "hardening suite failures:\n{}",
        failures.join("\n")
    );
}

#[tokio::test]
async fn the_suite_detects_the_known_765_cleanup_defect() {
    let scenario = scenarios()
        .into_iter()
        .find(|case| case.id == "peek-nested-new")
        .expect("peek-nested-new case");
    run_case(
        &scenario,
        JoinCleanupMode::PreserveWaiting,
        &scenario.preserve,
    )
    .await
    .expect("preserve mode must satisfy the corrected expectation");
    assert!(
        run_case(&scenario, JoinCleanupMode::Legacy, &scenario.preserve)
            .await
            .is_err(),
        "legacy cleanup must fail the corrected expectation; otherwise the suite cannot detect #765"
    );
}
