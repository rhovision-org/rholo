//! RP (protocol) configuration.
//!
//! Mirrors `comm/src/main/scala/coop/rchain/comm/rp/RPConf.scala`.

use std::time::Duration;

use crate::local_peer::LocalPeer;
use crate::peer_node::PeerNode;

/// Connection-clear configuration (port of `ClearConnectionsConf`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClearConnectionsConf {
    pub num_of_connections_pinged: usize,
}

/// The rp configuration (port of `RPConf`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RPConf {
    /// The node's own advertised endpoint. Clone-shared so every sender/ack/status reader observes
    /// an in-place host adoption; take `.snapshot()` (or `local_peer()`) per message.
    pub local: LocalPeer,
    pub network_id: String,
    pub bootstrap: Option<PeerNode>,
    pub default_timeout: Duration,
    pub max_num_of_connections: usize,
    pub clear_connections: ClearConnectionsConf,
}

impl RPConf {
    /// One snapshot of the node's current advertised endpoint.
    pub fn local_peer(&self) -> PeerNode {
        self.local.peer()
    }
}
