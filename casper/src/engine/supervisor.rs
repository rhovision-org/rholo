//! Law 131 — the pure supervisor fallback decisions (the `supervisor` conformance layer).
//!
//! `spec/Rchain/Supervisor.lean` models a validator supervisor whose non-progress phases carry a
//! named reason and a fallback, whose wait is bounded, whose one automatic reset per episode is
//! safe (it composes Law 128 and Law 122), and whose second refusal is a loud halt. This module is
//! the Rust half of the fallback decisions: the fallback bounds, the escalation rule and the next
//! action for a refused stall. The runtime wiring of these decisions lives in the proposer and the
//! own-record reconciler; this module keeps the decision pure so the corpus can tie it to Lean.
//!
//! The bound values mirror the constants the node owns:
//! * `RETRY_BOUND_TICKS` — an immediate retry (no wait);
//! * `RETIRE_BOUND_TICKS` — `OWN_RECORD_ATTEMPTS` (30 ticks of `OWN_RECORD_TICK` = 2 s) in
//!   `casper/src/engine/node_launch.rs`;
//! * `RESET_BOUND_TICKS` — the supervisor's finite reset bound; the implementation derives its
//!   wall-clock value from measurement and records the choice beside the call site.

/// A fallback after a refusal or a named wait (the Lean `Rchain.Supervisor.Fallback`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fallback {
    /// The next attempt is due immediately.
    RetryNow,
    /// The durable own record is retired, then the next attempt is due.
    RetireRecordAndRepropose,
    /// Local unfinalized state is reset to the last finalized anchor, then the next attempt is due.
    ResetToAnchor,
    /// The episode escalates to a loud operator halt that names its reason.
    OperatorHalt,
}

/// An immediate retry waits no ticks.
pub const RETRY_BOUND_TICKS: u64 = 0;

/// The own-record reconciler's 30 asks at 2 s (`OWN_RECORD_ATTEMPTS`).
pub const RETIRE_BOUND_TICKS: u64 = 30;

/// The supervisor's finite reset bound.
pub const RESET_BOUND_TICKS: u64 = 1;

impl Fallback {
    /// How long this fallback may wait before its step is enabled.
    pub fn bound_ticks(self) -> u64 {
        match self {
            Fallback::RetryNow => RETRY_BOUND_TICKS,
            Fallback::RetireRecordAndRepropose => RETIRE_BOUND_TICKS,
            Fallback::ResetToAnchor | Fallback::OperatorHalt => RESET_BOUND_TICKS,
        }
    }

    /// The wire name used by the corpus (`spec/conformance/supervisor.tsv`).
    pub fn wire(self) -> &'static str {
        match self {
            Fallback::RetryNow => "retryNow",
            Fallback::RetireRecordAndRepropose => "retire",
            Fallback::ResetToAnchor => "reset",
            Fallback::OperatorHalt => "halt",
        }
    }

    /// Parse the corpus wire name.
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "retryNow" => Some(Fallback::RetryNow),
            "retire" => Some(Fallback::RetireRecordAndRepropose),
            "reset" => Some(Fallback::ResetToAnchor),
            "halt" => Some(Fallback::OperatorHalt),
            _ => None,
        }
    }
}

/// The escalation rule: one automatic reset per episode. Once the episode's reset has been spent,
/// every further refusal is the loud halt; an operator halt keeps its reason.
pub fn chosen_fallback(reset_used: bool, requested: Fallback) -> Fallback {
    if reset_used {
        Fallback::OperatorHalt
    } else {
        requested
    }
}

/// The next action of a refused stall: `tick` below the bound, the fallback's action at or above
/// it, and `halt` for a reset whose episode has already spent its automatic reset.
pub fn action(reset_used: bool, stall: u64, fallback: Fallback) -> &'static str {
    if stall < fallback.bound_ticks() {
        "tick"
    } else {
        match fallback {
            Fallback::RetryNow => "retry",
            Fallback::RetireRecordAndRepropose => "retire",
            Fallback::ResetToAnchor => {
                if reset_used {
                    "halt"
                } else {
                    "reset"
                }
            }
            Fallback::OperatorHalt => "halt",
        }
    }
}

/// The corpus name of the fallback chosen for a refusal: a second refusal after the automatic
/// reset names the loud halt.
pub fn refusal_fallback_name(reset_used: bool, requested: Fallback) -> &'static str {
    chosen_fallback(reset_used, requested).wire()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_spent_reset_escalates_every_refusal_to_halt() {
        for fb in [
            Fallback::RetryNow,
            Fallback::RetireRecordAndRepropose,
            Fallback::ResetToAnchor,
            Fallback::OperatorHalt,
        ] {
            assert_eq!(chosen_fallback(true, fb), Fallback::OperatorHalt);
            assert_eq!(chosen_fallback(false, fb), fb);
        }
    }

    #[test]
    fn the_bound_separates_tick_from_the_fallback_step() {
        assert_eq!(
            action(false, 29, Fallback::RetireRecordAndRepropose),
            "tick"
        );
        assert_eq!(
            action(false, 30, Fallback::RetireRecordAndRepropose),
            "retire"
        );
        assert_eq!(action(false, 0, Fallback::RetryNow), "retry");
        assert_eq!(action(false, 1, Fallback::ResetToAnchor), "reset");
        assert_eq!(action(true, 1, Fallback::ResetToAnchor), "halt");
    }
}
