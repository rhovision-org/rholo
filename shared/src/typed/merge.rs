//! Law 133 — conflict resolution in a finalising layer as a total, reason-carrying decision.
//!
//! The production change for issue #803 is the merge floor: the layer a fringe merge is finalising
//! may reject a conflicting user-deploy chain and records that loss in the rejection ledger; only
//! already-final hosts are protected. This dependency-light module is the typed core the emitted
//! `typed` corpus ties to the Lean model (`spec/Rchain/Casper/MergeProgress.lean` and
//! `spec/Rchain/Typed/Merge.lean`), and carries the pure protected-scope disjointness helper the
//! production floor uses.
//!
//! The resolution rule is a small deterministic winner order: for chains sharing a channel the
//! highest chain id wins; every loser is a [`Rejected`] entry with a non-empty reason. A merge
//! result is either a resolution or a machine-local fault — there is no consensus-refusal variant.

use std::collections::BTreeSet;

use crate::typed_state::NonEmptyReason;

/// A chain in one finalising layer. `channel` is the conflict key; `deploy` is the deploy id used
/// by settlement.
///
/// ```compile_fail
/// // Fields are private; a caller builds a chain through `LayerChain::new`.
/// let _ = rchain_shared::typed::merge::LayerChain { id: 1, channel: 2, deploy: 3 };
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct LayerChain {
    id: u64,
    channel: u64,
    deploy: u64,
}

impl LayerChain {
    /// The only constructor: a chain with its id, conflict channel and deploy id.
    pub fn new(id: u64, channel: u64, deploy: u64) -> Self {
        Self {
            id,
            channel,
            deploy,
        }
    }

    pub fn id(self) -> u64 {
        self.id
    }

    pub fn channel(self) -> u64 {
        self.channel
    }

    pub fn deploy(self) -> u64 {
        self.deploy
    }
}

/// Two distinct chains conflict when their channels agree.
pub fn conflicts(a: LayerChain, b: LayerChain) -> bool {
    a.id != b.id && a.channel == b.channel
}

/// The deterministic winner order: greater chain id wins.
pub fn beats(a: LayerChain, b: LayerChain) -> bool {
    a.id > b.id
}

/// Whether `c` is a winner of `layer` (no conflicting chain beats it).
pub fn is_winner(c: LayerChain, layer: &[LayerChain]) -> bool {
    layer.iter().all(|d| !(conflicts(c, *d) && beats(*d, c)))
}

/// A rejected chain and its named reason.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rejected {
    chain: LayerChain,
    reason: NonEmptyReason,
}

impl Rejected {
    pub fn chain(&self) -> LayerChain {
        self.chain
    }

    pub fn reason(&self) -> &NonEmptyReason {
        &self.reason
    }
}

/// The total resolution: kept winners and every loser in the reason-carrying ledger.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Resolution {
    kept: Vec<LayerChain>,
    rejected: Vec<Rejected>,
}

impl Resolution {
    pub fn kept(&self) -> &[LayerChain] {
        &self.kept
    }

    pub fn rejected(&self) -> &[Rejected] {
        &self.rejected
    }
}

fn conflict_reason() -> NonEmptyReason {
    NonEmptyReason::or_fallback("conflicts-with-a-higher-ranked-chain")
}

/// Resolve one finalising layer deterministically. Every chain appears in `kept` or `rejected`
/// (exactly one), and every rejection carries a non-empty reason.
pub fn resolve_layer(layer: &[LayerChain]) -> Resolution {
    let kept: Vec<LayerChain> = layer
        .iter()
        .copied()
        .filter(|c| is_winner(*c, layer))
        .collect();
    let rejected: Vec<Rejected> = layer
        .iter()
        .copied()
        .filter(|c| !is_winner(*c, layer))
        .map(|chain| Rejected {
            chain,
            reason: conflict_reason(),
        })
        .collect();
    Resolution { kept, rejected }
}

/// A local machine fault kind. These are the only fail reasons a merge over valid stored blocks may
/// return.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LocalFaultKind {
    StoreUnavailable,
    MissingLocalState,
    SearchBudgetExceeded,
    ArithmeticInvariant,
}

/// A named machine-local fault.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalFault {
    kind: LocalFaultKind,
    reason: NonEmptyReason,
}

impl LocalFault {
    pub fn new(kind: LocalFaultKind, reason: NonEmptyReason) -> Self {
        Self { kind, reason }
    }

    pub fn kind(&self) -> LocalFaultKind {
        self.kind
    }

    pub fn reason(&self) -> &NonEmptyReason {
        &self.reason
    }
}

/// The merge result: resolved or a local fault. There is no consensus-refusal constructor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MergeResult {
    Resolved(Resolution),
    LocalFault(LocalFault),
}

/// Resolve a valid layer. Total by construction; a valid stored view cannot yield a consensus
/// failure.
pub fn merge(layer: &[LayerChain]) -> MergeResult {
    MergeResult::Resolved(resolve_layer(layer))
}

/// The issue #803 race: two chains consuming the same datum on channel 7.
pub fn race_chains() -> Vec<LayerChain> {
    vec![LayerChain::new(1, 7, 100), LayerChain::new(2, 7, 200)]
}

/// The old same-layer floor refused any rejection in the finalising layer.
pub fn old_floor_allows(resolution: &Resolution) -> bool {
    resolution.rejected.is_empty()
}

/// The consensus step is enabled for every valid view (the pure typed counterpart of
/// `next_block_exists`).
pub fn consensus_enabled() -> bool {
    true
}

/// The pure floor predicate production reads: a set of rejected hosts is admissible when it is
/// disjoint from the already-final protected scope. Policy is in `casper/src/merging.rs`; this is
/// the typed, total kernel the emission ties.
pub fn rejected_disjoint_from_protected<T: Ord>(
    protected: &BTreeSet<T>,
    rejected: &BTreeSet<T>,
) -> bool {
    protected.is_disjoint(rejected)
}

#[cfg(kani)]
#[path = "merge_kani_tests.rs"]
mod merge_kani_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_race_keeps_the_winner_and_names_the_loser() {
        let race = race_chains();
        let resolution = resolve_layer(&race);
        assert_eq!(resolution.kept(), &[LayerChain::new(2, 7, 200)]);
        assert_eq!(resolution.rejected().len(), 1);
        assert_eq!(resolution.rejected()[0].chain(), LayerChain::new(1, 7, 100));
        assert!(!resolution.rejected()[0].reason().as_str().is_empty());
        assert!(!old_floor_allows(&resolution));
    }

    #[test]
    fn every_chain_is_kept_or_rejected_with_a_reason() {
        let layer = vec![
            LayerChain::new(1, 7, 100),
            LayerChain::new(2, 7, 200),
            LayerChain::new(3, 8, 300),
            LayerChain::new(4, 7, 400),
        ];
        let resolution = resolve_layer(&layer);
        for chain in layer {
            let kept = resolution.kept().contains(&chain);
            let rejected = resolution.rejected().iter().any(|r| r.chain() == chain);
            assert_ne!(kept, rejected, "exactly one fate for {chain:?}");
            if rejected {
                let entry = resolution
                    .rejected()
                    .iter()
                    .find(|r| r.chain() == chain)
                    .expect("just observed");
                assert!(!entry.reason().as_str().is_empty());
            }
        }
    }

    #[test]
    fn merge_is_total_and_has_no_consensus_failure() {
        let race = race_chains();
        match merge(&race) {
            MergeResult::Resolved(r) => assert_eq!(r.kept().len(), 1),
            MergeResult::LocalFault(_) => panic!("a valid stored layer must resolve"),
        }
    }

    #[test]
    fn the_floor_checks_only_the_protected_scope() {
        let protected: BTreeSet<u64> = [9].into_iter().collect();
        let rejected_in_layer: BTreeSet<u64> = [1, 2].into_iter().collect();
        let rejected_in_protected: BTreeSet<u64> = [9].into_iter().collect();
        assert!(rejected_disjoint_from_protected(
            &protected,
            &rejected_in_layer
        ));
        assert!(!rejected_disjoint_from_protected(
            &protected,
            &rejected_in_protected
        ));
    }
}
