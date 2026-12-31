//! RSpace errors.
//!
//! Hard error type for the rspace crate's declared partiality boundaries (lock poisoning, codec
//! decode, history sum-type invariants, storage commit, replay invariants). Mirrors the typed-fix
//! column of `spec/TYPE-SYSTEM.md` §3.2.

use std::fmt;

use rchain_crypto::hash::blake2b256_hash::Blake2b256Hash;

/// An rspace error.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RSpaceError {
    /// A lock was poisoned (a panic occurred while it was held).
    LockPoisoned,
    /// A codec decode failed at the serialization boundary.
    Codec(&'static str),
    /// A history leaf had an unexpected variant for the requested key.
    UnexpectedLeaf(&'static str),
    /// A history commit failed.
    HistoryCommitFailed,
    /// `install` was attempted outside of startup.
    InstallNotAllowed,
    /// A **different** continuation was installed on a channel that already carries one.
    ///
    /// `installed_continuations` is keyed by the channel and holds one `WaitingContinuation`, so a
    /// second install used to replace the first **silently** — which is how a minted vault handle's
    /// `balance` arm came to have never existed while its `transfer` arm worked (AUDIT C219, and its
    /// law is `Rchain`'s Law 60: an install that cannot take effect is refused rather than dropped).
    /// A contract that serves several methods installs **one** continuation at
    /// `arity: 1, remainder: true` and dispatches on the method inside it, as `rev_vault` and `ertp`
    /// do; an idempotent re-install of the same consume stays a no-op (`locked_install` skips it
    /// before reaching here).
    InstallConflict(&'static str),
    /// A cached key was unexpectedly missing.
    CachedKeyMissing,
    /// A produce matched a continuation index that was not an ordinary continuation (it named the
    /// installed continuation or was absent from the ordinary row). The matcher and the store
    /// disagree; refusing is safer than inventing the join-cleanup guard (Law 130a).
    ContinuationIndexMismatch,
    /// The continuation at the selected index is no longer the one the matcher chose. Cleanup must
    /// not remove joins or data on behalf of a different waiter.
    ContinuationSelectionMismatch,
    /// A consume arrived with a waiter shape that is neither linear, a whole-join peek, nor
    /// persistent (for example a partial peek index set or a persistent peek).
    InvalidWaiterShape,
    /// **A soft checkpoint's revert was refused because the history base moved since the snapshot**
    /// (Law 74b). The snapshot's overlay belongs over the base it was taken over; rebuilding it over
    /// a newer base would apply the old overlay to the wrong trie, so the revert does nothing.
    SoftCheckpointBaseMoved,
    /// A radix action key had an empty prefix.
    EmptyPrefix,
    /// Replay data was expected to be empty at checkpoint.
    ReplayDataNotEmpty,
    /// A recomputed COMM event was not present in the recorded replay trace (a peer-supplied
    /// event log is self-inconsistent — the block is invalid, not a reason to panic).
    ReplayCommNotInTrace,
    /// A scheduled consume had an empty channel set or a channel/pattern arity mismatch (a caller
    /// error at the scheduling boundary, not an internal invariant to panic on).
    ConsumeArity(&'static str),
    /// The matcher itself failed, as opposed to the pattern not matching the datum.
    ///
    /// The oracle's `Match.get` returns `F[Option[A]]` (`rspace/.../Match.scala:11`), so "no match"
    /// and "the match could not be decided" are different answers; the port's trait returned a bare
    /// `Option`, which made them the same one (AUDIT C52). The payload is the message from the layer
    /// that knows — `RholangError::BugFoundError` for a pattern whose declared `free_count` outruns
    /// what the matcher bound.
    MatcherFailed(String),
    /// A history read failed at the store/trie boundary (Law 136): the failure is named rather than
    /// collapsed into a codec error or an empty channel.
    HistoryRead(String),
    /// **Law 136.** The history trie resolves the key to a cold leaf that the cold store does not
    /// hold. Under the strict read policy this is a named error; it is never read as an empty
    /// channel.
    MissingLeaf {
        prefix: u8,
        key: Blake2b256Hash,
        leaf: Blake2b256Hash,
    },
}

impl fmt::Display for RSpaceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RSpaceError::LockPoisoned => write!(f, "lock poisoned"),
            RSpaceError::Codec(what) => write!(f, "decode {what} failed"),
            RSpaceError::UnexpectedLeaf(what) => {
                write!(f, "unexpected leaf while looking for {what}")
            }
            RSpaceError::HistoryCommitFailed => write!(f, "history commit failed"),
            RSpaceError::InstallNotAllowed => write!(f, "installing can be done only on startup"),
            RSpaceError::InstallConflict(what) => {
                write!(
                    f,
                    "a channel already carries a different installed continuation: {what}"
                )
            }
            RSpaceError::CachedKeyMissing => write!(f, "cached key must be present"),
            RSpaceError::ContinuationIndexMismatch => write!(
                f,
                "matched continuation index was not an ordinary continuation"
            ),
            RSpaceError::ContinuationSelectionMismatch => write!(
                f,
                "the continuation at the selected index is not the selected waiter"
            ),
            RSpaceError::InvalidWaiterShape => write!(
                f,
                "waiter shape is neither linear, a whole-join peek, nor persistent"
            ),
            RSpaceError::SoftCheckpointBaseMoved => write!(
                f,
                "soft checkpoint base moved since the snapshot; revert refused (Law 74b)"
            ),
            RSpaceError::EmptyPrefix => write!(f, "prefix must be non-empty"),
            RSpaceError::ReplayDataNotEmpty => write!(f, "replay data must be empty at checkpoint"),
            RSpaceError::ReplayCommNotInTrace => {
                write!(f, "COMM event was not contained in the trace")
            }
            RSpaceError::ConsumeArity(what) => write!(f, "invalid scheduled consume: {what}"),
            RSpaceError::MatcherFailed(what) => write!(f, "matcher failed: {what}"),
            RSpaceError::HistoryRead(what) => write!(f, "history read failed: {what}"),
            RSpaceError::MissingLeaf { prefix, key, leaf } => write!(
                f,
                "cold store is missing leaf referenced by history trie (prefix=0x{prefix:02x}, trie_key={}, cold_key={})",
                key.to_hex(),
                leaf.to_hex()
            ),
        }
    }
}

impl std::error::Error for RSpaceError {}

/// Convenience result alias.
pub type Result<A> = std::result::Result<A, RSpaceError>;

#[cfg(test)]
mod tests {
    use super::*;

    /// Every variant renders, and the three that carry a `&'static str` interpolate it — an error
    /// that dropped its detail would leave a reader with "decode  failed" and no idea which decoder.
    #[test]
    fn every_variant_renders_and_the_carrying_variants_keep_their_detail() {
        let cases: [(RSpaceError, &str); 15] = [
            (RSpaceError::LockPoisoned, "lock poisoned"),
            (RSpaceError::Codec("rnd"), "decode rnd failed"),
            (
                RSpaceError::UnexpectedLeaf("produces"),
                "unexpected leaf while looking for produces",
            ),
            (RSpaceError::HistoryCommitFailed, "history commit failed"),
            (
                RSpaceError::InstallNotAllowed,
                "installing can be done only on startup",
            ),
            (
                RSpaceError::InstallConflict("install one continuation at arity 1"),
                "a channel already carries a different installed continuation: install one \
                 continuation at arity 1",
            ),
            (RSpaceError::CachedKeyMissing, "cached key must be present"),
            (
                RSpaceError::ContinuationIndexMismatch,
                "matched continuation index was not an ordinary continuation",
            ),
            (
                RSpaceError::ContinuationSelectionMismatch,
                "the continuation at the selected index is not the selected waiter",
            ),
            (
                RSpaceError::InvalidWaiterShape,
                "waiter shape is neither linear, a whole-join peek, nor persistent",
            ),
            (RSpaceError::EmptyPrefix, "prefix must be non-empty"),
            (
                RSpaceError::ReplayDataNotEmpty,
                "replay data must be empty at checkpoint",
            ),
            (
                RSpaceError::ReplayCommNotInTrace,
                "COMM event was not contained in the trace",
            ),
            (
                RSpaceError::ConsumeArity("2 channels, 1 pattern"),
                "invalid scheduled consume: 2 channels, 1 pattern",
            ),
            (
                RSpaceError::SoftCheckpointBaseMoved,
                "soft checkpoint base moved since the snapshot; revert refused (Law 74b)",
            ),
        ];

        for (error, expected) in cases {
            assert_eq!(error.to_string(), expected);
            // The detail is not a constant: two errors of the same variant differ.
            assert!(
                !error.to_string().contains("{}"),
                "no unformatted placeholder"
            );
        }
        assert_ne!(
            RSpaceError::Codec("a").to_string(),
            RSpaceError::Codec("b").to_string()
        );
    }

    /// It is a real `Error` value (so `?` into `Box<dyn Error>` works) and it compares structurally,
    /// which is what lets callers assert on a specific failure.
    #[test]
    fn it_is_an_error_value_that_compares_structurally() {
        let boxed: Box<dyn std::error::Error> = Box::new(RSpaceError::EmptyPrefix);
        assert_eq!(boxed.to_string(), "prefix must be non-empty");

        assert_eq!(RSpaceError::Codec("x"), RSpaceError::Codec("x"));
        assert_ne!(RSpaceError::Codec("x"), RSpaceError::Codec("y"));
        assert_ne!(
            RSpaceError::CachedKeyMissing,
            RSpaceError::HistoryCommitFailed
        );
    }
}
