//! Differential checks for Patrick's #759 findings 6 and 7. Public value
//! compatibility is distinct from interoperability with raw native holdings.
use super::*;
use rchain_rholang::native_state::{Amount, NativeSystemState};

#[test]
fn zero_rev_redemption_is_independent_of_pool_funding() {
    with_big_stack(async {
        let fresh = r#"
new r in {
 @ERTP!("getRevIssuer", *r) |
 for (@(_, issuer) <- r) {
  new a,b in {
   @issuer!("makeEmptyPurse", *a) | @issuer!("makeEmptyPurse", *b) |
   for (@(true, empty) <- a & @(true, other) <- b) {
    new z in {
     @empty!("revRedeem", 0, "PAYEE", *z) |
     for (@answer <- z) {
      @"zero-fresh"!(answer) | @"zero-purses"!((empty,other))
     }
    }
   }
  }
 }
}
"#
        .replace("PAYEE", PAYEE);
        let funded = r#"
for (@(empty,other) <<- @"zero-purses") {
 new id(`rho:rchain:deployerId`), f in {
  @other!("revFund", *id, 10, *f) |
  for (@answer <- f) {
   @"zero-funded"!(answer) |
   new a,b in {
    @empty!("revRedeem", 0, "PAYEE", *a) |
    @other!("revRedeem", 0, "PAYEE", *b) |
    for (@x <- a & @y <- b) {
     @"zero-empty-after-fund"!(x) | @"zero-nonempty"!(y)
    }
   }
  }
 }
}
"#
        .replace("PAYEE", PAYEE);
        let drain = r#"
for (@(empty,other) <<- @"zero-purses") {
 new d in {
  @other!("revRedeem", 10, "PAYEE", *d) |
  for (@paid <- d) {
   @"zero-drained"!(paid) |
   new z in {
    @other!("revRedeem", 0, "PAYEE", *z) |
    for (@answer <- z) {
     @"zero-after-drain"!(answer) |
     new a,b in {
      @empty!("getCurrentAmount", *a) | @other!("getCurrentAmount", *b) |
      for (@x <- a & @y <- b) { @"zero-final-empty"!(x) | @"zero-final-other"!(y) }
     }
    }
   }
  }
 }
}
"#
        .replace("PAYEE", PAYEE);
        let drivers = [fresh, funded, drain];
        for (label, source) in [("genesis", ERTP_RHO), ("pooled", CANDIDATE)] {
            let (rm, verdicts) = play_rev_contract(source, &drivers[..1]).await;
            assert_eq!(verdicts, vec![None], "{label} fresh");
            assert_eq!(answered_number(&rm, "zero-fresh").await, 0);
            assert_eq!(
                (
                    reserve_balance(&rm).await,
                    vault_balance(&rm, PAYEE).await,
                    vault_balance(&rm, &rev_deployer_vault().rev_address.to_base58()).await
                ),
                (0, 0, 100)
            );
            let (rm, verdicts) = play_rev_contract(source, &drivers[..2]).await;
            assert_eq!(verdicts, vec![None; 2], "{label} funded");
            assert_eq!(answered_number(&rm, "zero-fresh").await, 0);
            assert_eq!(answered_number(&rm, "zero-funded").await, 10);
            assert_eq!(answered_number(&rm, "zero-empty-after-fund").await, 0);
            assert_eq!(answered_number(&rm, "zero-nonempty").await, 10);
            assert_eq!(
                (
                    reserve_balance(&rm).await,
                    vault_balance(&rm, PAYEE).await,
                    vault_balance(&rm, &rev_deployer_vault().rev_address.to_base58()).await
                ),
                (10, 0, 90)
            );
            let (rm, verdicts) = play_rev_contract(source, &drivers).await;
            assert_eq!(verdicts, vec![None; 3], "{label} drained");
            for tag in [
                "zero-fresh",
                "zero-empty-after-fund",
                "zero-drained",
                "zero-after-drain",
                "zero-final-empty",
                "zero-final-other",
            ] {
                assert_eq!(answered_number(&rm, tag).await, 0, "{label} {tag}");
            }
            assert_eq!(answered_number(&rm, "zero-nonempty").await, 10);
            assert_eq!(
                (
                    reserve_balance(&rm).await,
                    vault_balance(&rm, PAYEE).await,
                    vault_balance(&rm, &rev_deployer_vault().rev_address.to_base58()).await
                ),
                (0, 10, 90)
            );
            println!("ERTP_ZERO_759 source={label} fresh=0 unrelated_fund=0 funded=10 drained=0 sender=90 payee=10 reserve=0");
        }
    });
}

#[test]
fn public_rev_payment_native_interoperability_is_explicitly_measured() {
    with_big_stack(async {
        let issue = r#"
new r, id(`rho:rchain:deployerId`) in {
 @ERTP!("getRevIssuer", *r) |
 for (@(brand,issuer) <- r) {
  new a,b in {
   @issuer!("makeEmptyPurse",*a) | @issuer!("makeEmptyPurse",*b) |
   for (@(true,left) <- a & @(true,right) <- b) {
    new f in {
     @left!("revFund",*id,10,*f) |
     for (@(true,10) <- f) {
      new w in {
       @left!("withdraw",(brand,4),*w) |
       for (@(true,payment) <- w) {
        new t in {
         @payment!("getLedgerToken",*t) |
         for (@(true,token) <- t) {
          @"interop-token"!(token) |
          @"interop-handles"!((brand,issuer,left,right,payment,token))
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
"#
        .to_owned();
        let native_calls = r#"
new ledger(`rho:rchain:ertp:ledger`) in {
 for (@(brand,issuer,_,_,payment,token) <<- @"interop-handles") {
  new a,b,c,d in {
   @issuer!("getAmountOf",payment,*a) | @issuer!("isLive",payment,*b) |
   ledger!("balance",brand,token,*c) | ledger!("isLive",brand,token,*d) |
   for (@va <- a & @vb <- b & @vc <- c & @vd <- d) {
    @"interop-public-before"!(va) | @"interop-public-live"!(vb) |
    @"interop-native-before"!(vc) | @"interop-native-live"!(vd) |
    new redeem in {
     ledger!("revRedeem",token,2,"PAYEE",*redeem) |
     for (@paid <- redeem) {
      @"interop-native-redeem"!(paid) |
      new split in {
       ledger!("revWithdraw",token,1,*split) |
       for (@part <- split) {
        @"interop-native-split"!(part) |
        new after in {
         @issuer!("getAmountOf",payment,*after) |
         for (@v <- after) { @"interop-public-after"!(v) }
        }
       }
      }
     }
    }
   }
  }
 }
}
"#
        .replace("PAYEE", PAYEE);
        let deposit = r#"
for (@(_,issuer,left,right,payment,_) <<- @"interop-handles") {
 new d in {
  @right!("deposit",payment,*d) |
  for (@credited <- d) {
   @"interop-deposit"!(credited) |
   new again,live,balance in {
    @left!("deposit",payment,*again) | @issuer!("isLive",payment,*live) |
    @left!("getCurrentAmount",*balance) |
    for (@a <- again & @l <- live & @b <- balance) {
     @"interop-repeat"!(a) | @"interop-spent"!(l) | @"interop-left"!(b)
    }
   }
  }
 }
}
"#
        .to_owned();
        for (label, source) in [("genesis", ERTP_RHO), ("pooled", CANDIDATE)] {
            let (rm, verdicts) = play_rev_contract(
                source,
                &[issue.clone(), native_calls.clone(), deposit.clone()],
            )
            .await;
            assert_eq!(verdicts, vec![None; 3], "{label}");
            assert_eq!(answered_number(&rm, "interop-public-before").await, 4);
            assert!(answered_boolean(&rm, "interop-public-live").await);
            assert!(!answered_boolean(&rm, "interop-spent").await);
            assert_eq!(
                refused(&rm, "interop-repeat").await,
                "that payment has already been deposited"
            );
            assert_eq!(answered_number(&rm, "interop-left").await, 6);
            let native = NativeSystemState::new(rm.runtime().native_store());
            let brand = rchain_rholang::system_processes::rev_brand();
            let token = one(&rm, "interop-token").await;
            let token = &RhoName::unapply(&token)
                .expect("public payment ledger token")
                .id;
            let holding = native.ertp_holding(&brand, token).await.unwrap();
            let (right, split, payee, reserve) = if label == "genesis" {
                assert_eq!(answered_number(&rm, "interop-native-before").await, 4);
                assert!(answered_boolean(&rm, "interop-native-live").await);
                assert_eq!(answered_number(&rm, "interop-native-redeem").await, 2);
                let part = value(&rm, "interop-native-split").await;
                let part = &RhoName::unapply(&part).expect("native split token").id;
                assert_ne!(part, token);
                let h = native
                    .ertp_holding(&brand, part)
                    .await
                    .unwrap()
                    .expect("split holding");
                assert!(h.live);
                assert_eq!(h.amount, Amount::Nat(NonNegI64::try_from(1).unwrap()));
                let spent = holding.expect("spent original native token");
                assert!(!spent.live);
                assert_eq!(spent.amount, Amount::Nat(NonNegI64::zero()));
                assert_eq!(answered_number(&rm, "interop-public-after").await, 1);
                (1, 1, 2, 8)
            } else {
                assert_eq!(
                    refused(&rm, "interop-native-before").await,
                    "no such holding"
                );
                assert!(!answered_boolean(&rm, "interop-native-live").await);
                assert_eq!(
                    refused(&rm, "interop-native-redeem").await,
                    "no such holding"
                );
                assert_eq!(
                    refused(&rm, "interop-native-split").await,
                    "insufficient funds"
                );
                assert!(
                    holding.is_none(),
                    "local payment must not masquerade as native holding"
                );
                assert_eq!(answered_number(&rm, "interop-public-after").await, 4);
                (4, 0, 0, 10)
            };
            assert_eq!(answered_number(&rm, "interop-deposit").await, right);
            assert_eq!(vault_balance(&rm, PAYEE).await, payee);
            assert_eq!(reserve_balance(&rm).await, reserve);
            assert_eq!(
                vault_balance(&rm, &rev_deployer_vault().rev_address.to_base58()).await,
                90
            );
            assert_eq!(6 + right + split, reserve);
            assert_eq!(90 + payee + reserve, 100);
            println!("ERTP_INTEROP_759 source={label} public_before=4 native_compatible={} left=6 right={right} native_split={split} payee={payee} reserve={reserve}",label=="genesis");
        }
    });
}

/// Settlement takes a raw Nat argument, unlike public withdraw's amount
/// pair (whose existing validation must continue to reply with a refusal).
#[test]
fn invalid_rev_settlement_amounts_fail_deploy_like_shipped_ertp() {
    with_big_stack(async {
        let setup = r#"
new r in {
 @ERTP!("getRevIssuer", *r) |
 for (@(_, issuer) <- r) {
  new p in {
   @issuer!("makeEmptyPurse", *p) |
   for (@(true,purse) <- p) {
    new id(`rho:rchain:deployerId`), f in {
     @purse!("revFund", *id, 10, *f) |
     for (@answer <- f) {
      @"invalid-funded"!(answer) | @"invalid-purse"!(purse)
     }
    }
   }
  }
 }
}
"#
        .to_owned();
        let mut drivers = vec![setup];
        for (index, amount) in ["-1", "\"not-int\"", "9223372036854775807 + 1"]
            .iter()
            .enumerate()
        {
            for verb in ["revFund", "revRedeem"] {
                let args = if verb == "revFund" {
                    format!("*id, ({amount})")
                } else {
                    format!("({amount}), \"{PAYEE}\"")
                };
                drivers.push(format!(
                    r#"
for (@purse <<- @"invalid-purse") {{
 new id(`rho:rchain:deployerId`), r in {{
  @purse!("{verb}", {args}, *r) |
  for (@answer <- r) {{ @"invalid-{verb}-{index}"!(answer) }}
 }}
}}
"#
                ));
            }
        }
        drivers.push(
            r#"
for (@purse <<- @"invalid-purse") {
 new b in {
  @purse!("getCurrentAmount", *b) |
  for (@answer <- b) { @"invalid-final"!(answer) }
 }
}
"#
            .to_owned(),
        );
        let mut errors = Vec::new();
        for (label, source) in [("genesis", ERTP_RHO), ("pooled", CANDIDATE)] {
            let (rm, verdicts) = play_rev_contract(source, &drivers).await;
            assert_eq!(verdicts.len(), 8);
            assert!(
                verdicts[0].is_none() && verdicts[7].is_none(),
                "{label}: {verdicts:?}"
            );
            let mut reasons = Vec::new();
            for i in 0..6 {
                let reason = verdicts[i + 1]
                    .as_ref()
                    .expect("invalid amount must fail deploy");
                let wanted = if i < 2 {
                    "ertp amount must be non-negative"
                } else {
                    "ertp expects an integer amount"
                };
                assert!(reason.contains(wanted), "{label} {i}: {reason}");
                let verb = if i % 2 == 0 { "revFund" } else { "revRedeem" };
                assert!(
                    read(&rm, &format!("invalid-{verb}-{}", i / 2))
                        .await
                        .is_empty(),
                    "invalid input must not reply"
                );
                reasons.push(wanted);
            }
            assert_eq!(answered_number(&rm, "invalid-funded").await, 10);
            assert_eq!(answered_number(&rm, "invalid-final").await, 10);
            assert_eq!(
                (
                    reserve_balance(&rm).await,
                    vault_balance(&rm, PAYEE).await,
                    vault_balance(&rm, &rev_deployer_vault().rev_address.to_base58()).await
                ),
                (10, 0, 90)
            );
            errors.push(reasons);
            println!("ERTP_INVALID_759 source={label} failed=6 replies=0 purse=10 reserve=10 sender=90 payee=0");
        }
        assert_eq!(errors[0], errors[1]);
    });
}
