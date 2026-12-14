//! Enumerate the complete native overlay BEFORE any checkpoint. A candidate
//! Nat kit must not allocate native ERTP state. Registration/mint below is a
//! separate positive control at the exact captured brand, after the observation.
use super::*;
use rchain_models::normalizer_env::NormalizerEnv;
use rchain_rholang::accounting::Cost;
use rchain_rholang::native_state::{Amount, BrandKind, NativeSystemState};
use rchain_rspace::native_store::PREFIX_ERTP;

#[test]
fn candidate_nat_native_enumeration_before_checkpoint() {
    with_big_stack(async {
        let rm = build_runtime_manager().await;
        let rt = rm.runtime();
        let store = rt.native_store();
        assert!(!store.has_base_history(), "fresh uncheckpointed store");
        // The only source change is publishing the installer handle instead of
        // signed registry registration, which requires a deployer environment.
        // This is a direct-runtime diagnostic, not a second genesis path.
        let registration = "rs!(state, *deployerId, *uriOut)";
        assert_eq!(CANDIDATE.matches(registration).count(), 1);
        let source = CANDIDATE.replace(registration, "@\"759-enumeration-ertp\"!(bundle+{*ERTP})");
        rt.cost().set(Cost::new(5_000_000, "install"));
        let deploy = deploy_signed_by(&source, ERTP_SEED);
        let env = NormalizerEnv::new(&deploy);
        let result = rt
            .evaluate_with_env(&source, env.to_env(), &fixed_rand())
            .await
            .expect("install");
        assert!(result.succeeded(), "{:?}", result.errors);
        let before = store.live_entries(PREFIX_ERTP);
        assert!(!store.has_base_history());
        let native = NativeSystemState::new(store.clone());
        let term = r#"
for (@ERTP <<- @"759-enumeration-ertp") {
 new k in {
  @ERTP!("makeIssuerKit", *k) |
  for (@(brand, mint, issuer) <- k) {
   @"759-enumeration-brand"!(brand) |
   new p,q in {
    @mint!("mintPayment", (brand,7), *p) |
    @issuer!("makeEmptyPurse", *q) |
    for (@(true,payment) <- p & @(true,purse) <- q) {
     new token,amount in {
      @payment!("getLedgerToken", *token) |
      for (@(true,t) <- token) { @"759-enumeration-payment"!(t) } |
      @issuer!("getAmountOf", payment, *amount) |
      for (@a <- amount) { @"759-enumeration-live"!(a) } |
      @"759-enumeration-handles"!((purse,payment))
     }
    }
   }
  }
 }
}
"#;
        rt.cost().set(Cost::new(5_000_000, "mint"));
        let result = rt
            .evaluate(term, &Blake2b512Random::from_init(&[79; 32]))
            .await
            .expect("mint");
        assert!(result.succeeded(), "{:?}", result.errors);
        assert_eq!(answered_number(&rm, "759-enumeration-live").await, 7);
        let brand_par = one(&rm, "759-enumeration-brand").await;
        let brand = &RhoName::unapply(&brand_par).expect("actual Nat brand").id;
        let token_par = one(&rm, "759-enumeration-payment").await;
        let token = &RhoName::unapply(&token_par)
            .expect("actual payment token")
            .id;
        assert_ne!(*brand, rchain_rholang::system_processes::rev_brand());
        assert!(!store.has_base_history());
        assert_eq!(native.ertp_total_value(brand).await.unwrap(), 0);
        assert!(native.ertp_brand_kind(brand).await.unwrap().is_none());
        assert!(native.ertp_holding(brand, token).await.unwrap().is_none());
        assert_eq!(
            store.live_entries(PREFIX_ERTP),
            before,
            "mint added native ERTP leaves"
        );
        let deposit = r#"
for (@(purse,payment) <<- @"759-enumeration-handles") {
 new d in {
  @purse!("deposit",payment,*d) |
  for (@r <- d) { @"759-enumeration-deposit"!(r) }
 }
}
"#;
        rt.cost().set(Cost::new(5_000_000, "deposit"));
        let result = rt
            .evaluate(deposit, &Blake2b512Random::from_init(&[80; 32]))
            .await
            .expect("deposit");
        assert!(result.succeeded(), "{:?}", result.errors);
        assert_eq!(answered_number(&rm, "759-enumeration-deposit").await, 7);
        assert!(!store.has_base_history());
        assert_eq!(native.ertp_total_value(brand).await.unwrap(), 0);
        assert_eq!(
            store.live_entries(PREFIX_ERTP),
            before,
            "deposit added native ERTP leaves"
        );
        // Same brand, same store, actual native mint: a zero-only or wrong-brand
        // enumeration would fail. The control is deliberately AFTER the checks.
        let authority = b"759-enumeration-control";
        native
            .ertp_register_brand(brand, authority, BrandKind::Nat)
            .await
            .unwrap()
            .unwrap();
        native
            .ertp_mint(
                brand,
                authority,
                token,
                Amount::Nat(NonNegI64::try_from(7).unwrap()),
            )
            .await
            .unwrap()
            .unwrap();
        assert_eq!(native.ertp_total_value(brand).await.unwrap(), 7);
        assert!(
            native
                .ertp_holding(brand, token)
                .await
                .unwrap()
                .unwrap()
                .live
        );
        assert_ne!(store.live_entries(PREFIX_ERTP), before);
        println!("ERTP_ENUMERATION_759 PASS candidate native total 0 after mint/deposit; same-brand positive control 7");
    });
}
