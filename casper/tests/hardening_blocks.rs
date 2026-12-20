//! Block-path matrix for the hardening contract suite.
//!
//! Each case in `rholang/tests/hardening/manifest.json` runs as one signed user deploy in a block.
//! The test checks the declared observations from the post-state, recomputes the block through
//! validation/replay, and replays it through reporting. The cleanup policy is forced explicitly;
//! the shipped schedule and activation constant are unchanged.

mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use rchain_casper::block_random_seed::BlockRandomSeed;
use rchain_casper::genesis::contracts::Vault;
use rchain_casper::reporting::{rho_reporter, ReportingCasper};
use rchain_casper::runtime_manager::JoinCleanupPolicy;
use rchain_casper::system_deploy::SystemDeploy;
use rchain_crypto::hash::blake2b512_random::Blake2b512Random;
use rchain_crypto::public_key::PublicKey;
use rchain_models::ast::{Expr, Par};
use rchain_models::block::state_hash::StateHash;
use rchain_models::block_hash::BlockHash;
use rchain_models::casper::protocol::casper_message::{
    BlockMessage, DeployData, ProcessedDeploy, ProcessedSystemDeploy, RholangState,
    SignedDeployData,
};
use rchain_models::par_ops::from_expr;
use rchain_models::sorted::SortedProc;
use rchain_models::validator::Validator;
use rchain_rholang::native_state::PosGenesis;
use rchain_rholang::reporting_runtime::create_reporting_rspace_with_cleanup;
use rchain_rholang::system_processes::BlockData;
use rchain_rholang::util::rev_address::RevAddress;
use rchain_rspace::rspace::JoinCleanupMode;
use rchain_shared::refined::{BlockHeight, NonNegI64};
use serde_json::Value;

const COLLECTOR: &str = "__hardening_collector__";

fn suite_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../rholang/tests/hardening")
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
    preserve: Outcome,
    legacy: Outcome,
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
        Some(v) => Some(
            v.as_array()
                .ok_or_else(|| "one_of must be an array".to_string())?
                .iter()
                .map(|alt| parse_strings(alt, "one_of entry"))
                .collect::<Result<Vec<_>, _>>()?,
        ),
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
        .map(|value| {
            let id = value
                .get("id")
                .and_then(Value::as_str)
                .expect("case id")
                .to_string();
            let contract = value
                .get("contract")
                .and_then(Value::as_str)
                .expect("case contract")
                .to_string();
            let preserve = parse_outcome(value.get("preserve").expect("case preserve"))
                .unwrap_or_else(|e| panic!("{id}: {e}"));
            let legacy = match value.get("legacy") {
                Some(v) => parse_outcome(v).unwrap_or_else(|e| panic!("{id}: {e}")),
                None => preserve.clone(),
            };
            Scenario {
                id,
                contract,
                preserve,
                legacy,
            }
        })
        .collect()
}

fn channel_par(channel: &str) -> Par {
    from_expr(Expr::GString(channel.to_string()))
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

fn fringe_state(seed: u8) -> rchain_crypto::hash::blake2b256_hash::Blake2b256Hash {
    rchain_crypto::hash::blake2b256_hash::Blake2b256Hash::create(&[seed])
}

fn seeded_vault() -> Vault {
    Vault {
        rev_address: RevAddress::from_public_key(&PublicKey::new(vec![0u8; 65]))
            .expect("valid rev address"),
        initial_balance: NonNegI64::try_from(1_000_000_000).unwrap(),
    }
}

fn deploy(term: &str) -> SignedDeployData {
    SignedDeployData {
        data: DeployData {
            attachments: Vec::new(),
            term: term.to_string(),
            timestamp: 0,
            phlo_price: 1,
            phlo_limit: 50_000_000,
            valid_after_block_number: 0,
            shard_id: "root".to_string(),
        },
        deployer: vec![0u8; 65],
        sig: Vec::new(),
        sig_algorithm: "secp256k1".to_string(),
    }
}

fn block_shell(height: i64) -> BlockMessage {
    BlockMessage {
        version: 1,
        shard_id: "root".to_string(),
        block_hash: BlockHash::new([0x33; 32]),
        block_number: height.try_into().expect("height"),
        sender: Validator::new([0u8; 65]),
        seq_num: 1.try_into().expect("seq 1"),
        pre_state_hash: StateHash::new([0u8; 32]),
        post_state_hash: StateHash::new([0u8; 32]),
        justifications: vec![BlockHash::new([0x44; 32])],
        bonds: BTreeMap::new(),
        rejected_deploys: BTreeSet::new(),
        rejected_blocks: BTreeSet::new(),
        rejected_senders: BTreeSet::new(),
        state: RholangState::default(),
        sig_algorithm: "secp256k1".to_string(),
        sig: Vec::new(),
        timestamp: 0,
    }
}

fn processed_user(
    results: Vec<rchain_casper::rholang::UserDeployRuntimeResult>,
) -> Vec<ProcessedDeploy> {
    results.into_iter().map(|r| r.deploy).collect()
}

fn processed_sys(
    results: Vec<rchain_casper::rholang::SystemDeployRuntimeResult>,
) -> Vec<ProcessedSystemDeploy> {
    results.into_iter().map(|r| r.deploy).collect()
}

async fn run_case(
    scenario: &Scenario,
    mode: JoinCleanupMode,
    outcome: &Outcome,
) -> Result<(), String> {
    let term = fs::read_to_string(suite_dir().join("cases").join(&scenario.contract))
        .map_err(|e| format!("read {}: {e}", scenario.contract))?;
    let (rm, store_manager) = common::build_runtime_manager_and_store_with_mode(
        rchain_rholang::scheduler::EffectMode::Sequential,
    )
    .await;
    let policy = JoinCleanupPolicy::Force(mode);
    let rm = rm.with_join_cleanup_policy(policy);
    let genesis_rand = Blake2b512Random::from_init(&[0u8; 32]);
    let (_pre, genesis_post, _) = rm
        .compute_genesis(
            &[],
            &genesis_rand,
            BlockData::empty(),
            &PosGenesis::default(),
            &[seeded_vault()],
        )
        .await
        .map_err(|e| format!("compute_genesis: {e:?}"))?;

    let mut block = block_shell(1);
    block.pre_state_hash = StateHash::new(*genesis_post.as_bytes());
    let block_rand =
        BlockRandomSeed::random_generator_from_block(&block).expect("valid block seed");
    let block_data = BlockData::from_block(&block);
    let system = SystemDeploy::close_block(1, fringe_state(1), BTreeMap::new(), block_rand.clone());
    let (post, user_results, sys_results) = rm
        .compute_state(
            &genesis_post,
            &[deploy(&term)],
            &[system],
            &block_rand,
            block_data.clone(),
            &fringe_state(1),
        )
        .await
        .map_err(|e| format!("compute_state: {e:?}"))?;
    if !user_results.iter().all(|r| r.eval_result.succeeded()) {
        return Err(format!(
            "deploy failed: {:?}",
            user_results
                .iter()
                .map(|r| r.eval_result.errors.clone())
                .collect::<Vec<_>>()
        ));
    }
    let processed_deploys = processed_user(user_results);
    let processed_sys = processed_sys(sys_results);
    let post_hash = StateHash::new(*post.as_bytes());

    let collected = rm
        .get_data(&post_hash, &channel_par(COLLECTOR))
        .await
        .map_err(|e| format!("read collector: {e}"))?;
    check_collector(&collected, outcome)?;

    for (channel, expected) in &outcome.data {
        let actual = rm
            .get_data(&post_hash, &channel_par(channel))
            .await
            .map_err(|e| format!("read {channel}: {e}"))?;
        let expected = expected.iter().map(datum_par).collect::<Vec<_>>();
        if !same_multiset(&actual, &expected) {
            return Err(format!("{channel}: got {actual:?}, expected {expected:?}"));
        }
    }

    for (channel, expected) in &outcome.waiters {
        let actual = rm
            .get_continuation(&post_hash, &[channel_par(channel)])
            .await
            .map_err(|e| format!("read waiter on {channel}: {e}"))?;
        if actual.len() != *expected {
            return Err(format!(
                "{channel}: {} waiting continuations, expected {expected}",
                actual.len()
            ));
        }
    }

    let (replayed_post, _) = rm
        .replay_compute_state(
            &genesis_post,
            &processed_deploys,
            &processed_sys,
            &block_rand,
            block_data,
            &fringe_state(1),
            &BTreeMap::new(),
            true,
            &PosGenesis::default(),
            &[],
        )
        .await
        .map_err(|e| format!("replay_compute_state: {e:?}"))?;
    if post != replayed_post {
        return Err(format!(
            "play and replay roots differ: {post:?} vs {replayed_post:?}"
        ));
    }

    block.post_state_hash = post_hash;
    block.state = RholangState {
        deploys: processed_deploys,
        system_deploys: processed_sys,
    };
    let reporter = rho_reporter(
        {
            let store_manager = store_manager.clone();
            move |height: BlockHeight| {
                let store_manager = store_manager.clone();
                async move {
                    create_reporting_rspace_with_cleanup(&*store_manager, policy.mode_at(height))
                        .await
                }
            }
        },
        SortedProc::default(),
        |_block| async move { Ok((fringe_state(1), BTreeMap::new(), BTreeSet::new())) },
    );
    let report = reporter
        .trace(block)
        .await
        .map_err(|e| format!("reporting replay: {e:?}"))?;
    if report.post_state_hash != post_hash {
        return Err(format!(
            "reporting root {:?} != block root {:?}",
            report.post_state_hash, post_hash
        ));
    }
    Ok(())
}

#[tokio::test]
async fn hardening_cases_hold_through_block_play_replay_and_reporting() {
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
        "block hardening failures:\n{}",
        failures.join("\n")
    );
}
