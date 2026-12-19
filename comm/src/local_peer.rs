//! The node's own advertised endpoint, shared by every component that emits a protocol sender
//! (issue #769 follow-up).
//!
//! The startup `PeerNode` used to be copied into `RPConf.local`, the transport server, the
//! Kademlia RPC client and the status surfaces. Those copies could not all change together when the
//! node adopted a new advertised host. This handle is that one authoritative value: identity and
//! both ports are immutable, the host changes by compare-and-swap with an epoch, and callers must
//! take an explicit [`LocalPeer::snapshot`] so a stale copy is visible rather than buried.

use std::sync::{Arc, RwLock};

use rchain_shared::lock::Unpoison;

use crate::peer_node::{PeerNode, MAX_HOST_BYTES};

#[derive(Debug)]
struct LocalPeerState {
    peer: PeerNode,
    epoch: u64,
}

/// Why a host replace was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostReplaceError {
    InvalidHost(String),
    EpochMismatch { expected: u64, actual: u64 },
    HostMismatch { expected: String, actual: String },
}

/// A clone-shared, atomically replaceable local `PeerNode`.
#[derive(Clone, Debug)]
pub struct LocalPeer {
    state: Arc<RwLock<LocalPeerState>>,
}

impl LocalPeer {
    pub fn new(peer: PeerNode) -> Self {
        LocalPeer {
            state: Arc::new(RwLock::new(LocalPeerState { peer, epoch: 0 })),
        }
    }

    /// A complete snapshot and its epoch. The snapshot is a copy and may be retained only for the
    /// message it was taken for; future reads observe later replacements.
    pub fn snapshot(&self) -> (PeerNode, u64) {
        let state = self.state.read().unpoison();
        (state.peer.clone(), state.epoch)
    }

    /// The current peer without its epoch, for callers that only need the identity/endpoint.
    pub fn peer(&self) -> PeerNode {
        self.snapshot().0
    }

    /// Replace the advertised host, preserving identity and both ports. Succeeds only when the
    /// caller's view (`expected_epoch`, `expected_host`) is still current; the epoch advances on
    /// success so a delayed round cannot revert a later change.
    pub fn replace_host(
        &self,
        expected_epoch: u64,
        expected_host: &str,
        new_host: impl Into<String>,
    ) -> Result<(PeerNode, PeerNode), HostReplaceError> {
        let new_host = new_host.into();
        if new_host.is_empty() || new_host.len() > MAX_HOST_BYTES {
            return Err(HostReplaceError::InvalidHost(format!(
                "host is {} bytes; expected 1..={MAX_HOST_BYTES}",
                new_host.len()
            )));
        }
        let mut state = self.state.write().unpoison();
        if state.epoch != expected_epoch {
            return Err(HostReplaceError::EpochMismatch {
                expected: expected_epoch,
                actual: state.epoch,
            });
        }
        if state.peer.endpoint.host != expected_host {
            return Err(HostReplaceError::HostMismatch {
                expected: expected_host.to_string(),
                actual: state.peer.endpoint.host.clone(),
            });
        }
        let old = state.peer.clone();
        let new = PeerNode::from(
            old.id.clone(),
            new_host,
            old.endpoint.tcp_port,
            old.endpoint.udp_port,
        );
        state.peer = new.clone();
        state.epoch = state.epoch.saturating_add(1);
        Ok((old, new))
    }
}

impl PartialEq for LocalPeer {
    fn eq(&self, other: &Self) -> bool {
        self.snapshot().0 == other.snapshot().0
    }
}

impl Eq for LocalPeer {}

#[cfg(test)]
mod tests {
    use super::*;
    use rchain_shared::refined::Port;

    use crate::peer_node::NodeIdentifier;

    fn local(host: &str) -> PeerNode {
        PeerNode::from(
            NodeIdentifier::new(vec![1, 2, 3]),
            host.to_string(),
            Port::new(40400),
            Port::new(40404),
        )
    }

    #[test]
    fn replace_host_preserves_identity_and_ports_and_advances_epoch() {
        let peer = LocalPeer::new(local("203.0.113.10"));
        let (snapshot, epoch) = peer.snapshot();
        assert_eq!(epoch, 0);
        assert_eq!(snapshot.endpoint.host, "203.0.113.10");

        let (old, new) = peer
            .replace_host(epoch, "203.0.113.10", "203.0.113.20")
            .expect("the current epoch and host may change");
        assert_eq!(old.endpoint.host, "203.0.113.10");
        assert_eq!(new.endpoint.host, "203.0.113.20");
        assert_eq!(new.id, old.id, "identity is immutable");
        assert_eq!(new.endpoint.tcp_port, old.endpoint.tcp_port);
        assert_eq!(new.endpoint.udp_port, old.endpoint.udp_port);

        let (after, next_epoch) = peer.snapshot();
        assert_eq!(after.endpoint.host, "203.0.113.20");
        assert_eq!(next_epoch, epoch + 1);
    }

    #[test]
    fn a_stale_epoch_or_host_is_refused_without_mutating() {
        let peer = LocalPeer::new(local("203.0.113.10"));
        let (_, epoch) = peer.snapshot();
        assert_eq!(
            peer.replace_host(epoch + 1, "203.0.113.10", "203.0.113.20"),
            Err(HostReplaceError::EpochMismatch {
                expected: epoch + 1,
                actual: epoch,
            })
        );
        assert_eq!(
            peer.replace_host(epoch, "203.0.113.99", "203.0.113.20"),
            Err(HostReplaceError::HostMismatch {
                expected: "203.0.113.99".to_string(),
                actual: "203.0.113.10".to_string(),
            })
        );
        assert!(matches!(
            peer.replace_host(epoch, "203.0.113.10", ""),
            Err(HostReplaceError::InvalidHost(_))
        ));
        assert_eq!(peer.snapshot(), (local("203.0.113.10"), epoch));
    }

    #[test]
    fn a_second_replace_with_the_first_epoch_is_refused() {
        let peer = LocalPeer::new(local("203.0.113.10"));
        let (_, epoch) = peer.snapshot();
        peer.replace_host(epoch, "203.0.113.10", "203.0.113.20")
            .unwrap();
        assert_eq!(
            peer.replace_host(epoch, "203.0.113.10", "203.0.113.30"),
            Err(HostReplaceError::EpochMismatch {
                expected: epoch,
                actual: epoch + 1,
            })
        );
        assert_eq!(peer.snapshot().0.endpoint.host, "203.0.113.20");
    }

    #[test]
    fn clones_share_the_same_endpoint() {
        let peer = LocalPeer::new(local("203.0.113.10"));
        let clone = peer.clone();
        let (_, epoch) = peer.snapshot();
        peer.replace_host(epoch, "203.0.113.10", "203.0.113.20")
            .unwrap();
        assert_eq!(clone.snapshot().0.endpoint.host, "203.0.113.20");
    }
}
