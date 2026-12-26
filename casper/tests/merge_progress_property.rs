//! Issue #803's randomized next-block property.
//!
//! Jim's wider requirement: every valid set of stored blocks has a valid next block. The Lean
//! theorem (`Rchain.MergeProgress.law133b`) states it universally; this proptest generates random
//! finalising layers with conflicts and checks that the production typed merge kernel
//! (`rchain_shared::typed::merge`) produces a total, deterministic resolution with no silent drop
//! and an enabled next decision on every generated history.

use proptest::prelude::*;
use rchain_shared::typed::merge::{
    consensus_enabled, merge, old_floor_allows, resolve_layer, LayerChain, MergeResult,
};

fn layer_from(spec: &[(u8, u64)]) -> Vec<LayerChain> {
    spec.iter()
        .enumerate()
        .map(|(i, (channel, deploy))| LayerChain::new(i as u64 + 1, u64::from(*channel), *deploy))
        .collect()
}

fn check_layer(layer: &[LayerChain]) -> Result<(), TestCaseError> {
    let resolution = resolve_layer(layer);
    let again = resolve_layer(layer);
    prop_assert_eq!(&resolution, &again, "conflict resolution is deterministic");
    for chain in layer {
        let kept = resolution.kept().contains(chain);
        let rejected = resolution
            .rejected()
            .iter()
            .any(|entry| entry.chain() == *chain);
        prop_assert_ne!(kept, rejected, "exactly one fate for every chain");
        if rejected {
            let entry = resolution
                .rejected()
                .iter()
                .find(|entry| entry.chain() == *chain)
                .expect("rejected chain has an entry");
            prop_assert!(
                !entry.reason().as_str().is_empty(),
                "no silent drop: every rejection names a reason"
            );
        }
    }
    prop_assert_eq!(
        old_floor_allows(&resolution),
        resolution.rejected().is_empty(),
        "the old floor refuses every rejection, including the finalising layer"
    );
    match merge(layer) {
        MergeResult::Resolved(resolved) => prop_assert_eq!(&resolved, &resolution),
        MergeResult::LocalFault(_) => {
            return Err(TestCaseError::fail(
                "a valid stored layer must resolve; only local faults may fail a merge",
            ))
        }
    }
    prop_assert!(
        consensus_enabled(),
        "every valid view has an enabled next block"
    );
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    #[test]
    fn every_generated_layer_resolves_with_a_next_block(
        spec in prop::collection::vec((0u8..4, 0u64..1000), 0..8)
    ) {
        let layer = layer_from(&spec);
        check_layer(&layer)?;
    }

    #[test]
    fn every_generated_block_history_has_a_next_block(
        history in prop::collection::vec(
            prop::collection::vec((0u8..4, 0u64..1000), 0..6),
            0..5
        )
    ) {
        for (step, layer_spec) in history.iter().enumerate() {
            let layer = layer_from(layer_spec);
            check_layer(&layer).map_err(|e| TestCaseError::fail(format!("step {step}: {e}")))?;
        }
    }
}

#[test]
fn the_issue_race_is_one_kept_one_named_rejected_and_a_floor_allowance() {
    let race = vec![LayerChain::new(1, 7, 100), LayerChain::new(2, 7, 200)];
    let resolution = resolve_layer(&race);
    assert_eq!(resolution.kept(), &[LayerChain::new(2, 7, 200)]);
    assert_eq!(resolution.rejected().len(), 1);
    assert!(!old_floor_allows(&resolution));
}
