//! Law 132 — the small typed-state vocabulary shared by the node's state machines.
//!
//! A `Machine` has one state type, one event type and a pure `reduce`. Every outcome is either an
//! `Advanced` state or carries a reason the state machine can publish; there is no `None` or `()`
//! branch that a caller can drop silently. Rust has no dependent phase-indexed families, so the
//! node's slices represent a phase as an opaque one-hot state or a consuming typestate and keep
//! the transition path private. This module supplies the vocabulary, not the proof: the Lean
//! models are `spec/Rchain/Typed/*.lean` and the emitted corpus is tied to the slice decisions.

use std::fmt;

/// A reason for a non-advancing outcome. The only way to construct one is [`NonEmptyReason::new`],
/// which refuses the empty string. Domain state uses typed reason enums where it can; this newtype
/// is for reasons that must carry an external diagnostic string.
/// ```compile_fail
/// // The tuple field is private: a blank reason cannot be constructed directly.
/// let _ = rchain_shared::typed_state::NonEmptyReason("".to_string());
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct NonEmptyReason(String);

impl NonEmptyReason {
    /// Build a reason, returning `None` for the empty string.
    pub fn new(text: impl Into<String>) -> Option<Self> {
        let text = text.into();
        (!text.is_empty()).then_some(Self(text))
    }

    /// A reason from text, with a named fallback when the text is empty. This is the total
    /// constructor for a caller that must produce a reason without a panic; the fallback is still a
    /// named reason, never an empty one.
    pub fn or_fallback(text: impl Into<String>) -> Self {
        let text = text.into();
        let text = if text.is_empty() {
            "unnamed reason".to_string()
        } else {
            text
        };
        Self(text)
    }

    /// The reason's text. The value is non-empty by construction.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for NonEmptyReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// The result of one machine reduction.
///
/// The non-advancing variants all carry a reason. `Observed` is the explicit way to report a
/// duplicate, stale or irrelevant event: it is observable, so it is not a silent no-op.
#[must_use = "a refused, deferred or observed outcome carries a reason that must not be dropped"]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome<S, R> {
    /// The machine moved to a new state (possibly at a new phase in a typestate wrapper).
    Advanced(S),
    /// A bounded wait; the state is kept and the wait is named.
    Deferred { state: S, reason: R },
    /// A refusal; the state is kept and the refusal is named.
    Refused { state: S, reason: R },
    /// An event that changed nothing, still named so a caller cannot mistake it for silence.
    Observed { state: S, reason: R },
    /// A terminal halt with no automatic exit from this step.
    Halted { reason: R },
}

impl<S, R> Outcome<S, R> {
    /// Whether this outcome advanced.
    pub fn is_advanced(&self) -> bool {
        matches!(self, Outcome::Advanced(_))
    }

    /// The reason carried by a non-advancing outcome.
    pub fn reason(&self) -> Option<&R> {
        match self {
            Outcome::Advanced(_) => None,
            Outcome::Deferred { reason, .. }
            | Outcome::Refused { reason, .. }
            | Outcome::Observed { reason, .. }
            | Outcome::Halted { reason } => Some(reason),
        }
    }

    /// The state carried by the outcome, when it has one.
    pub fn state(&self) -> Option<&S> {
        match self {
            Outcome::Advanced(state)
            | Outcome::Deferred { state, .. }
            | Outcome::Refused { state, .. }
            | Outcome::Observed { state, .. } => Some(state),
            Outcome::Halted { .. } => None,
        }
    }
}

/// A pure machine reduction. Implementations keep their state representation private and expose
/// transitions through methods that call this reducer; the `State` here is the already-owned
/// representation, not a raw mutable cell.
pub trait Machine {
    type State;
    type Event;
    type Reason;

    fn reduce(state: Self::State, event: Self::Event) -> Outcome<Self::State, Self::Reason>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_non_advancing_outcome_names_a_reason() {
        let reason = NonEmptyReason::new("refused-by-test").expect("non-empty");
        let outcomes = [
            Outcome::<u8, NonEmptyReason>::Deferred {
                state: 1,
                reason: reason.clone(),
            },
            Outcome::Refused {
                state: 2,
                reason: reason.clone(),
            },
            Outcome::Observed {
                state: 3,
                reason: reason.clone(),
            },
            Outcome::Halted {
                reason: reason.clone(),
            },
        ];
        for outcome in outcomes {
            assert!(!outcome.is_advanced());
            assert_eq!(outcome.reason(), Some(&reason));
        }
        let advanced = Outcome::<u8, NonEmptyReason>::Advanced(4);
        assert!(advanced.is_advanced());
        assert_eq!(advanced.reason(), None);
    }

    #[test]
    fn a_reason_cannot_be_empty() {
        assert!(NonEmptyReason::new("").is_none());
        assert_eq!(NonEmptyReason::new("named").unwrap().as_str(), "named");
    }
}
