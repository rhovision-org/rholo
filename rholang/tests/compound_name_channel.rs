//! Regression tests for the pure-Rholang rights amplification used by ERTP.
//!
//! A kit's private unforgeable `guard` is the key of a compound channel
//! `(guard, nonce)`. Only a holder of the guard can construct that channel; a
//! fresh nonce prevents replay, and a proof carries the responder's own
//! unforgeable identity so a relay with a different presented identity is
//! rejected. These pin the runtime semantics the production contract relies on;
//! they are not a mechanized Namespace Logic proof.

mod common;

use rchain_crypto::hash::blake2b512_random::Blake2b512Random;
use rchain_models::ast::Expr;
use rchain_models::par_ops::from_expr;
use rchain_models::sorted::SortedProc;

fn chan(name: &str) -> SortedProc {
    SortedProc::new(from_expr(Expr::GString(name.to_string())))
}

fn fixed_rand() -> Blake2b512Random {
    Blake2b512Random::from_init(&[7u8; 32])
}

async fn evaluate(term: &str) -> Vec<rchain_models::ast::Par> {
    let (rt, _) = common::build_runtime_pair().await;
    let result = rt.evaluate(term, &fixed_rand()).await.expect("evaluate");
    assert!(result.succeeded(), "evaluation errors: {:?}", result.errors);
    rt.get_data_par(&chan("out")).await.unwrap()
}

#[tokio::test]
async fn a_guard_keyed_compound_channel_matches_a_held_name() {
    let out = evaluate(
        r#"new key, holder in {
          holder!(*key) |
          for (@guard <- holder) {
            new nonce in {
              for (@x <- @(guard, *nonce)) { @"out"!(x) } |
              @(*key, *nonce)!(true)
            }
          }
        }"#,
    )
    .await;
    assert_eq!(out, vec![from_expr(Expr::GBool(true))]);
}

#[tokio::test]
async fn a_keyless_player_cannot_reach_the_guard_keyed_channel() {
    let out = evaluate(
        r#"new key, fakeKey, holder in {
          holder!(*key) |
          for (@guard <- holder) {
            new nonce in {
              @(*fakeKey, *nonce)!(false) |
              @(*key, *nonce)!(true) |
              for (@x <- @(guard, *nonce)) { @"out"!(x) }
            }
          }
        }"#,
    )
    .await;
    assert_eq!(out, vec![from_expr(Expr::GBool(true))]);
}

#[tokio::test]
async fn a_relayed_proof_carries_the_genuine_responder_not_the_proxy() {
    let out = evaluate(
        r#"new key, holder in {
          holder!(*key) |
          for (@guard <- holder) {
            new Genuine, Fake, nonce in {
              contract Genuine(@"verify", @nonce) = {
                @(guard, nonce)!((true, *Genuine))
              } |
              for (@(true, responder) <- @(guard, *nonce)) {
                @"out"!(responder == *Fake)
              } |
              Genuine!("verify", *nonce)
            }
          }
        }"#,
    )
    .await;
    assert_eq!(out, vec![from_expr(Expr::GBool(false))]);
}
