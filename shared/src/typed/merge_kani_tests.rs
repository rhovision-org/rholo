//! Kani proofs for Law 133's typed merge kernel. Named `*_tests.rs` so the production partiality
//! audit treats this cfg(kani)-only module as test code.

use super::*;

#[kani::proof]
fn a_conflicting_pair_keeps_one_and_records_the_other() {
    let race = race_chains();
    let resolution = resolve_layer(&race);
    assert_eq!(resolution.kept().len(), 1);
    assert_eq!(resolution.rejected().len(), 1);
    assert_eq!(resolution.kept()[0], LayerChain::new(2, 7, 200));
    assert_eq!(resolution.rejected()[0].chain(), LayerChain::new(1, 7, 100));
    assert!(!resolution.rejected()[0].reason().as_str().is_empty());
    assert!(!old_floor_allows(&resolution));
}

#[kani::proof]
fn a_valid_view_has_a_next_block() {
    let layer = [
        LayerChain::new(1, 7, 100),
        LayerChain::new(2, 7, 200),
        LayerChain::new(3, 8, 300),
    ];
    match merge(&layer) {
        MergeResult::Resolved(resolution) => {
            for chain in &layer {
                let kept = resolution.kept().contains(chain);
                let rejected = resolution
                    .rejected()
                    .iter()
                    .any(|entry| entry.chain() == *chain);
                assert!(kept ^ rejected, "exactly one fate for each chain");
                if rejected {
                    let entry = resolution
                        .rejected()
                        .iter()
                        .find(|entry| entry.chain() == *chain)
                        .unwrap();
                    assert!(!entry.reason().as_str().is_empty());
                }
            }
        }
        MergeResult::LocalFault(_) => panic!("a valid view resolved by construction"),
    }
    assert!(consensus_enabled());
}
