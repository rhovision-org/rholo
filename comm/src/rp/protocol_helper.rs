//! Protocol message builders (pure helpers).
//!
//! Mirrors `comm/src/main/scala/coop/rchain/comm/rp/ProtocolHelper.scala`.

use rchain_models::comm::protocol::{
    protocol, Disconnect, Header, Heartbeat, Node, Packet, Protocol, ProtocolHandshake,
    ProtocolHandshakeResponse,
};

use crate::errors::{CommErr, CommError};
use crate::peer_node::PeerNode;
use crate::transport::chunker::Blob;

/// Why a raw wire value was refused admission to the domain.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EnvelopeError {
    MissingHeader,
    MissingSender,
    MissingMessage,
    EmptyHeader,
    EmptyPayload,
    Malformed(String),
}

impl EnvelopeError {
    /// The named reason, suitable for a log or a `CommunicationResponse`.
    pub fn reason(&self) -> String {
        match self {
            EnvelopeError::MissingHeader => "missing-header".to_string(),
            EnvelopeError::MissingSender => "missing-sender".to_string(),
            EnvelopeError::MissingMessage => "missing-payload".to_string(),
            EnvelopeError::EmptyHeader => "empty-header".to_string(),
            EnvelopeError::EmptyPayload => "empty-payload".to_string(),
            EnvelopeError::Malformed(detail) => format!("malformed:{detail}"),
        }
    }
}

impl From<EnvelopeError> for CommError {
    fn from(error: EnvelopeError) -> Self {
        match error {
            EnvelopeError::MissingHeader => CommError::HeaderNotAvailable,
            EnvelopeError::MissingSender => CommError::SenderNotAvailable,
            EnvelopeError::MissingMessage => {
                CommError::UnexpectedMessage("protocol message is missing".to_string())
            }
            EnvelopeError::EmptyHeader => {
                CommError::ProtocolException("protocol header is empty".to_string())
            }
            EnvelopeError::EmptyPayload => {
                CommError::ProtocolException("protocol payload is empty".to_string())
            }
            EnvelopeError::Malformed(detail) => CommError::ProtocolException(detail),
        }
    }
}

/// **Law 132b — an admitted wire envelope.** The raw generated `Protocol` has optional header and
/// payload fields. Domain dispatch consumes this value instead, so a headerless or payloadless
/// wire value is a named refusal at the boundary and is not representable inside the handler.
#[derive(Clone, Debug, PartialEq)]
pub struct InboundEnvelope {
    sender: PeerNode,
    network_id: String,
    message: protocol::Message,
}

impl InboundEnvelope {
    /// Validate a raw wire value. The transport receiver has already checked the sender against
    /// the TLS certificate before this boundary; this constructor checks the envelope structure.
    pub fn admit(protocol: Protocol) -> Result<Self, EnvelopeError> {
        let header = protocol
            .header
            .as_ref()
            .ok_or(EnvelopeError::MissingHeader)?;
        if header.network_id.is_empty() {
            return Err(EnvelopeError::EmptyHeader);
        }
        let sender = sender(&protocol).map_err(|e| match e {
            CommError::HeaderNotAvailable => EnvelopeError::MissingHeader,
            CommError::SenderNotAvailable => EnvelopeError::MissingSender,
            other => EnvelopeError::Malformed(other.message()),
        })?;
        let message = match protocol.message.as_ref() {
            None => return Err(EnvelopeError::MissingMessage),
            Some(protocol::Message::Packet(packet)) if packet.type_id.is_empty() => {
                return Err(EnvelopeError::EmptyPayload);
            }
            Some(message) => message.clone(),
        };
        Ok(Self {
            sender,
            network_id: header.network_id.clone(),
            message,
        })
    }

    /// The admitted sender. Reading it is infallible once the envelope exists.
    pub fn sender(&self) -> &PeerNode {
        &self.sender
    }

    /// The admitted payload.
    pub fn message(&self) -> &protocol::Message {
        &self.message
    }

    /// The admitted network id.
    pub fn network_id(&self) -> &str {
        &self.network_id
    }

    /// Reconstruct the raw protocol at a declared codec/reply boundary. The domain never reads the
    /// optional fields back from this value; they are populated from the admitted fields.
    pub fn protocol(&self) -> Protocol {
        Protocol {
            header: Some(Header {
                sender: Some(self.sender.to_node()),
                network_id: self.network_id.clone(),
            }),
            message: Some(self.message.clone()),
        }
    }

    /// A short name for the inbound log line.
    pub fn message_name(&self) -> &'static str {
        match self.message() {
            protocol::Message::Heartbeat(_) => "Heartbeat",
            protocol::Message::ProtocolHandshake(_) => "ProtocolHandshake",
            protocol::Message::ProtocolHandshakeResponse(_) => "ProtocolHandshakeResponse",
            protocol::Message::Disconnect(_) => "Disconnect",
            protocol::Message::Packet(_) => "Packet",
        }
    }
}

pub fn to_protocol_bytes(x: &str) -> Vec<u8> {
    x.as_bytes().to_vec()
}

pub fn header(src: &PeerNode, network_id: &str) -> Header {
    Header {
        sender: Some(src.to_node()),
        network_id: network_id.to_string(),
    }
}

pub fn node(n: &PeerNode) -> Node {
    n.to_node()
}

pub fn sender(proto: &Protocol) -> CommErr<PeerNode> {
    let header = proto.header.as_ref().ok_or(CommError::HeaderNotAvailable)?;
    let sender = header
        .sender
        .as_ref()
        .ok_or(CommError::SenderNotAvailable)?;
    PeerNode::from_node(sender)
}

pub fn to_peer_node(n: &Node) -> CommErr<PeerNode> {
    PeerNode::from_node(n)
}

pub fn protocol(src: &PeerNode, network_id: &str) -> Protocol {
    Protocol {
        header: Some(header(src, network_id)),
        message: None,
    }
}

pub fn protocol_handshake(src: &PeerNode, network_id: &str) -> Protocol {
    Protocol {
        message: Some(protocol::Message::ProtocolHandshake(
            ProtocolHandshake::default(),
        )),
        ..protocol(src, network_id)
    }
}

pub fn to_protocol_handshake(proto: &Protocol) -> CommErr<ProtocolHandshake> {
    match &proto.message {
        Some(protocol::Message::ProtocolHandshake(h)) => Ok(h.clone()),
        other => Err(CommError::UnknownProtocolError(format!(
            "Was expecting ProtocolHandshake, got {other:?}"
        ))),
    }
}

pub fn protocol_handshake_response(src: &PeerNode, network_id: &str) -> Protocol {
    Protocol {
        message: Some(protocol::Message::ProtocolHandshakeResponse(
            ProtocolHandshakeResponse::default(),
        )),
        ..protocol(src, network_id)
    }
}

pub fn heartbeat(src: &PeerNode, network_id: &str) -> Protocol {
    Protocol {
        message: Some(protocol::Message::Heartbeat(Heartbeat {})),
        ..protocol(src, network_id)
    }
}

pub fn to_heartbeat(proto: &Protocol) -> CommErr<Heartbeat> {
    match &proto.message {
        Some(protocol::Message::Heartbeat(h)) => Ok(*h),
        other => Err(CommError::UnknownProtocolError(format!(
            "Was expecting Heartbeat, got {other:?}"
        ))),
    }
}

pub fn packet(src: &PeerNode, network_id: &str, packet: Packet) -> Protocol {
    Protocol {
        message: Some(protocol::Message::Packet(packet)),
        ..protocol(src, network_id)
    }
}

pub fn to_packet(proto: &Protocol) -> CommErr<Packet> {
    match &proto.message {
        Some(protocol::Message::Packet(p)) => Ok(p.clone()),
        other => Err(CommError::UnknownProtocolError(format!(
            "Was expecting Packet, got {other:?}"
        ))),
    }
}

pub fn disconnect(src: &PeerNode, network_id: &str) -> Protocol {
    Protocol {
        message: Some(protocol::Message::Disconnect(Disconnect {})),
        ..protocol(src, network_id)
    }
}

pub fn to_disconnect(proto: &Protocol) -> CommErr<Disconnect> {
    match &proto.message {
        Some(protocol::Message::Disconnect(d)) => Ok(*d),
        other => Err(CommError::UnknownProtocolError(format!(
            "Was expecting Disconnect, got {other:?}"
        ))),
    }
}

/// Build a `Blob` from a sender, type id and raw content (port of `ProtocolHelper.blob`).
pub fn blob(sender: PeerNode, type_id: String, content: Vec<u8>) -> Blob {
    Blob {
        sender,
        packet: Packet { type_id, content },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::peer_node::NodeIdentifier;

    fn peer() -> PeerNode {
        PeerNode::from(
            NodeIdentifier::new(vec![1, 2, 3]),
            "host".into(),
            rchain_shared::refined::Port::new(40400),
            rchain_shared::refined::Port::new(40404),
        )
    }

    #[test]
    fn handshake_round_trips() {
        let proto = protocol_handshake(&peer(), "testnet");
        assert_eq!(sender(&proto), Ok(peer()));
        assert_eq!(
            to_protocol_handshake(&proto).unwrap().nonce,
            Vec::<u8>::new()
        );
    }

    #[test]
    fn packet_round_trips() {
        let p = Packet {
            type_id: "BlockMessage".to_string(),
            content: vec![1, 2, 3],
        };
        let proto = packet(&peer(), "testnet", p.clone());
        assert_eq!(to_packet(&proto).unwrap(), p);
    }
    #[test]
    fn a_headerless_wire_is_refused() {
        let raw = Protocol {
            header: None,
            message: Some(protocol::Message::Heartbeat(Heartbeat {})),
        };
        assert_eq!(
            InboundEnvelope::admit(raw),
            Err(EnvelopeError::MissingHeader)
        );
    }

    #[test]
    fn a_payloadless_wire_is_refused() {
        let raw = Protocol {
            header: Some(header(&peer(), "testnet")),
            message: None,
        };
        assert_eq!(
            InboundEnvelope::admit(raw),
            Err(EnvelopeError::MissingMessage)
        );
    }

    #[test]
    fn an_admitted_wire_has_an_infallible_sender_and_payload() {
        let raw = heartbeat(&peer(), "testnet");
        let envelope = InboundEnvelope::admit(raw).expect("a complete heartbeat is admitted");
        assert_eq!(envelope.sender(), &peer());
        assert_eq!(envelope.message_name(), "Heartbeat");
        assert!(matches!(
            envelope.message(),
            protocol::Message::Heartbeat(_)
        ));
    }
}
