//! Proposal result types (port of `blocks/proposer/ProposeResult.scala`).

use std::fmt;

use rchain_models::casper::protocol::casper_message::BlockMessage;
use rchain_shared::typed_state::NonEmptyReason;

/// The outcome of a proposal (port of `ProposeStatus`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProposeStatus {
    ProposeSuccess,
    /// **A self-replay refusal was recovered by an attestation-only block** (#564). The refused
    /// deploy set stays pooled; the block that was broadcast has no user deploys. This is a success
    /// for liveness and a recorded fault for the operator — not a silent retry.
    SelfReplayRecovered,
    InternalDeployError,
    BugError(String),
    NotBonded,
    NotEnoughNewBlocks,
    TooFarAheadOfLastFinalized,
    NoNewDeploys,
    /// Unfinalized work remains; a bounded automatic attempt must revisit its pacing gate.
    AwaitingFinality,
    /// This validator is active in the newest block, but no highest parent selected for its next
    /// block names it, so every node would refuse that block.
    AwaitingActiveParent,
    /// The node's resource fallback state is `Critical` or `Unavailable`: it has stopped producing
    /// (unit C, barrier B37). The word is the state that withheld the proposal.
    ResourcePressure(String),
    /// A self-replay fault survived the attestation fallback and the reset either is not enabled or
    /// did not clear it. Every proposal trigger is stopped until an operator resumes. This is the
    /// loud terminal state the incident lacked.
    SelfReplayFaultHalted,
    /// **This validator's own key has equivocated** (#576): the DAG refused a block by this key
    /// because a different block by the same key already holds its sequence. Proposing would deepen
    /// the fork, so every trigger refuses — **permanently**: the proof is a durable verdict, not a
    /// transient fault, and `POST /api/v1/autopropose/resume` does not clear it. The reason names
    /// the refused block.
    KeyEquivocationHalted(String),
    /// **A spent restore budget halted production on this shard** (F-U26-02, #658): the node gave up
    /// on a block it could not restore and has no anchor the network has agreed. The node keeps
    /// serving the chain it holds; the only resume is the operator's acknowledgement of this block.
    DivergenceHalted {
        block: String,
        seq: i64,
    },
    /// **The divergence-halt record could not be read** (F-U26-04, #658). Unknown is not absence:
    /// every proposal trigger refuses while the shard's halt state is unknown. Serving continues,
    /// and the operator's resume is refused until a read succeeds and names the halt it finds.
    DivergenceHaltUnreadable {
        shard: String,
    },
    /// **The durable record of this validator's own signatures is ahead of the round snapshot**
    /// (Law 122). A rewind or a light join dropped the block that carried a later sequence, so the
    /// snapshot's next number would duplicate one the network already has — an equivocation the
    /// network slashes. The node waits for the catch-up to re-adopt the block; it never signs below
    /// the record.
    OwnSeqNotReconciled {
        signed: i64,
        signed_height: i64,
        snapshot: Option<i64>,
    },
}

/// A typed disposition of a proposal outcome: the operator-facing reason and the node's next
/// action are exhaustive by construction instead of being re-derived from `ProposeStatus` strings at
/// call sites.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProposalDisposition {
    /// A block was produced (or the attestation fallback recovered a self-replay refusal).
    Progress,
    /// Unfinalized work or a round gate deferred the attempt; `retry` says whether the instance
    /// schedules its own revisit.
    Deferred { reason: NonEmptyReason, retry: bool },
    /// The node's resource state withheld the attempt; it is retried when pressure clears.
    Withheld(NonEmptyReason),
    /// A named refusal that does not automatically retry.
    Refused(NonEmptyReason),
    /// A loud terminal halt; no automatic proposal trigger leaves it.
    Halted(NonEmptyReason),
}

impl ProposeStatus {
    /// Classify the status into the typed disposition. Every non-progress disposition carries a
    /// non-empty named reason, so a status cannot be logged as a blank failure.
    pub fn disposition(&self) -> ProposalDisposition {
        match self {
            ProposeStatus::ProposeSuccess | ProposeStatus::SelfReplayRecovered => {
                ProposalDisposition::Progress
            }
            ProposeStatus::NotEnoughNewBlocks => ProposalDisposition::Deferred {
                reason: NonEmptyReason::or_fallback("not enough new blocks"),
                retry: true,
            },
            ProposeStatus::AwaitingFinality => ProposalDisposition::Deferred {
                reason: NonEmptyReason::or_fallback("unfinalized work awaits finality"),
                retry: true,
            },
            ProposeStatus::AwaitingActiveParent => ProposalDisposition::Deferred {
                reason: NonEmptyReason::or_fallback(
                    "no highest parent names this validator as active yet",
                ),
                retry: true,
            },
            ProposeStatus::OwnSeqNotReconciled {
                signed,
                signed_height,
                snapshot,
            } => ProposalDisposition::Deferred {
                reason: NonEmptyReason::or_fallback(format!(
                    "own record at sequence {signed} (height {signed_height}) ahead of snapshot {snapshot:?}"
                )),
                retry: true,
            },
            ProposeStatus::ResourcePressure(state) => ProposalDisposition::Withheld(
                NonEmptyReason::or_fallback(format!("resource pressure: {state}")),
            ),
            ProposeStatus::BugError(reason) => ProposalDisposition::Refused(
                NonEmptyReason::or_fallback(format!("internal error: {reason}")),
            ),
            ProposeStatus::InternalDeployError => ProposalDisposition::Refused(
                NonEmptyReason::or_fallback("internal deploy error"),
            ),
            ProposeStatus::NotBonded => {
                ProposalDisposition::Refused(NonEmptyReason::or_fallback("validator is not bonded"))
            }
            ProposeStatus::TooFarAheadOfLastFinalized => ProposalDisposition::Refused(
                NonEmptyReason::or_fallback("too far ahead of the last finalized block"),
            ),
            ProposeStatus::NoNewDeploys => {
                ProposalDisposition::Refused(NonEmptyReason::or_fallback("no new deploys"))
            }
            ProposeStatus::SelfReplayFaultHalted => ProposalDisposition::Halted(
                NonEmptyReason::or_fallback("self-replay fault is halted"),
            ),
            ProposeStatus::KeyEquivocationHalted(reason) => ProposalDisposition::Halted(
                NonEmptyReason::or_fallback(format!("this validator's key equivocated: {reason}")),
            ),
            ProposeStatus::DivergenceHalted { block, seq } => ProposalDisposition::Halted(
                NonEmptyReason::or_fallback(format!(
                    "restore budget spent on block {block} (seq {seq})"
                )),
            ),
            ProposeStatus::DivergenceHaltUnreadable { shard } => ProposalDisposition::Halted(
                NonEmptyReason::or_fallback(format!(
                    "divergence halt record for shard {shard} is unreadable"
                )),
            ),
        }
    }
}

/// **What a proposal attempt is allowed to carry** (#564).
///
/// `Normal` selects pooled deploys as usual. `AttestOnly` is the safe recovery transition after a
/// self-replay refusal: the block is built over the same pre-state with **no user deploys** (the
/// system deploys the pre-state requires stay), so it cannot repeat the refused deploy replay and it
/// still moves this validator's latest message. The refused deploys remain in the pool and are
/// retried on a later pre-state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProposalMode {
    Normal,
    AttestOnly,
}

impl fmt::Display for ProposeStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ProposeStatus::ProposeSuccess => write!(f, "Propose succeed: Valid"),
            ProposeStatus::SelfReplayRecovered => {
                write!(
                    f,
                    "Propose succeeded by attestation after a self-replay refusal"
                )
            }
            ProposeStatus::SelfReplayFaultHalted => {
                write!(f, "Proposal halted: self-replay fault")
            }
            ProposeStatus::KeyEquivocationHalted(reason) => {
                write!(
                    f,
                    "Proposal halted: this validator's key equivocated ({reason})"
                )
            }
            ProposeStatus::DivergenceHalted { block, seq } => {
                write!(
                    f,
                    "Proposal halted: the restore budget was spent on block {block} (seq {seq}); \
                     serving continues, and the operator's acknowledgement is the only resume"
                )
            }
            ProposeStatus::DivergenceHaltUnreadable { shard } => {
                write!(
                    f,
                    "Proposal halted: the divergence halt record for shard {shard} could not be \
                     read — an unreadable halt is not an absent one; serving continues, and the \
                     operator resume is refused until a read succeeds"
                )
            }
            ProposeStatus::OwnSeqNotReconciled {
                signed,
                signed_height,
                snapshot,
            } => write!(
                f,
                "Proposal deferred: this validator's own signature is recorded at sequence {signed} \
                 (height {signed_height}) but the round snapshot shows {snapshot:?}; waiting for the \
                 catch-up to re-adopt it rather than sign a duplicate (Law 122)"
            ),
            ProposeStatus::AwaitingFinality => {
                write!(f, "Proposal deferred: unfinalized work awaits its retry")
            }
            ProposeStatus::AwaitingActiveParent => {
                write!(
                    f,
                    "Proposal deferred: no highest parent names this validator as active yet"
                )
            }
            ProposeStatus::NoNewDeploys => write!(f, "Proposal failed: NoNewDeploys"),
            ProposeStatus::InternalDeployError => {
                write!(f, "Proposal failed: internal deploy error")
            }
            ProposeStatus::NotBonded => write!(f, "Proposal failed: ReadOnlyMode"),
            ProposeStatus::NotEnoughNewBlocks => {
                write!(
                    f,
                    "Proposal failed: Must wait for more blocks from other validators"
                )
            }
            ProposeStatus::TooFarAheadOfLastFinalized => {
                write!(
                    f,
                    "Proposal failed: too far ahead of the last finalized block"
                )
            }
            ProposeStatus::BugError(reason) => {
                write!(f, "Proposal failed: internal error ({reason})")
            }
            ProposeStatus::ResourcePressure(state) => {
                write!(f, "Proposal withheld: resource pressure ({state})")
            }
        }
    }
}

/// A proposal result (port of `ProposeResult`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProposeResult {
    pub propose_status: ProposeStatus,
}

/// The result of checking propose constraints (port of `CheckProposeConstraintsResult`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CheckProposeConstraintsResult {
    Success,
    NotBonded,
    NotEnoughNewBlocks,
    TooFarAheadOfLastFinalized,
}

/// The result of creating a block (port of `BlockCreatorResult`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BlockCreatorResult {
    NoNewDeploys,
    /// Unfinalized work remains; a bounded automatic attempt must revisit its pacing gate.
    AwaitingFinality,
    /// No highest parent names this validator as active — see [`ProposeStatus::AwaitingActiveParent`].
    AwaitingActiveParent,
    /// This validator has already produced a block since the last round boundary, and a second one in the
    /// same round would equivocate against itself — see `DagMessageState::has_advanced_past_the_round`. The
    /// proposer takes this only while the round can still close; past the elapsed `ROUND_STALL_ESCAPE` interval it escapes.
    AlreadyProposedThisRound,
    /// The node's tip is beyond the bounded distance above its last finalized block. It must not
    /// extend a chain no peer has accepted; the proposer returns
    /// [`ProposeStatus::TooFarAheadOfLastFinalized`] and the node stops proposing/attesting.
    TooFarAheadOfLastFinalized,
    /// The validator's own signed-sequence record is ahead of the round snapshot (Law 122): the
    /// DAG no longer holds a block this key signed, so the snapshot's next sequence would duplicate
    /// one the network already has. The proposer waits for the catch-up to re-adopt it.
    OwnSeqNotReconciled {
        signed: i64,
        signed_height: i64,
        snapshot: Option<i64>,
    },
    /// A self-replay fault is latched: every proposal trigger is stopped until an operator resumes.
    SelfReplayFaultHalted,
    Created(BlockMessage),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn propose_status_displays() {
        assert_eq!(
            ProposeStatus::NoNewDeploys.to_string(),
            "Proposal failed: NoNewDeploys"
        );
        assert_eq!(
            ProposeStatus::ProposeSuccess.to_string(),
            "Propose succeed: Valid"
        );
        // #576: the sentence names the refused block, and it is the phrase the arm and the
        // operator both read.
        assert_eq!(
            ProposeStatus::KeyEquivocationHalted("block #14".to_string()).to_string(),
            "Proposal halted: this validator's key equivocated (block #14)"
        );
    }

    #[test]
    fn every_status_has_a_typed_disposition_with_a_reason() {
        use ProposalDisposition::{Deferred, Halted, Progress, Refused, Withheld};
        assert_eq!(ProposeStatus::ProposeSuccess.disposition(), Progress);
        assert!(matches!(
            ProposeStatus::AwaitingFinality.disposition(),
            Deferred { retry: true, .. }
        ));
        assert!(matches!(
            ProposeStatus::AwaitingActiveParent.disposition(),
            Deferred { reason, retry: true } if reason.as_str().contains("parent")
        ));
        assert!(matches!(
            ProposeStatus::ResourcePressure(String::new()).disposition(),
            Withheld(reason) if !reason.as_str().is_empty()
        ));
        assert!(matches!(
            ProposeStatus::BugError(String::new()).disposition(),
            Refused(reason) if !reason.as_str().is_empty()
        ));
        assert!(matches!(
            ProposeStatus::SelfReplayFaultHalted.disposition(),
            Halted(reason) if !reason.as_str().is_empty()
        ));
    }
}
