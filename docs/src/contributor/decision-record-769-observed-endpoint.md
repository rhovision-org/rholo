# Decision record: explicit observed-endpoint exchange for dynamic-IP nodes (#769 follow-up)

**Status: implemented on the follow-up PR to #769/#770.** This record answers the further-hardening
gap left by #769: `who_am_i` notices a guessed address change and asks for a supervised restart,
but a node whose own probe is unavailable or stale cannot learn what address peers see, and an
in-place update needs one shared advertised endpoint rather than the startup copies.

## Decisions

1. **Explicit observation, read-only and authenticated.** A new `ObserveEndpoint` RPC on the
   existing mutual-TLS Kademlia service returns the IP bytes (IPv4 or IPv6, no port, no hostname)
   of the accepted socket the caller connected from. The request has no sender field and the
   handler mutates no peer, routing or connection state; it resolves no names and dials nothing.
   The transport accept path captures the accepted socket address before the TLS handshake and
   carries it beside the certificate-proven peer id (`PeerConnectionInfo`). Missing proof is
   refused; wrong network returns no observation; unspecified/multicast/broadcast/link-local
   addresses are omitted; IPv4-mapped IPv6 is canonicalised. Observation traffic has its own
   per-identity rate limiter, separate from ping/lookup. Older peers answer `UNIMPLEMENTED`, which
   is recorded as `Unsupported` rather than disagreement.
2. **One authoritative local endpoint.** `LocalPeer` is a clone-shared handle whose node id and
   ports are immutable and whose host changes only by compare-and-swap on `(epoch, host)`. It
   replaces the plain `PeerNode` copies in `RPConf.local`, the transport server/receiver acks,
   the Kademlia client sender, Casper's `CommUtil`, status and node-list views. Callers take an
   explicit snapshot per message so a header and embedded sender cannot straddle an adoption.
   After an adoption the node announces through existing authenticated heartbeats and Kademlia
   pings; peers replace the endpoint by node id through `add_conn` / `PeerTable::update_last_seen`.
3. **Evidence is advisory, not a Byzantine quorum.** Peer observation proves the outbound source
   address, not that the address accepts inbound connections; any P-256 self-signed certificate
   can create a peer id, so distinct ids are cheap. A candidate therefore needs at least three
   distinct agreeing proven ids, a strict majority of the fixed pre-dispatch sample, and two
   consecutive fresh rounds with the same candidate and local epoch; duplicate ids count once,
   timeouts/unsupported/malformed answers stay in the denominator, and the observed host must be
   an IP literal in the same address family and locality class (`is_local_address`) as the current
   host. Same-family/class prevents a peer round from flipping `check_peer_on_same_network` or
   downgrading a public node to a private address.
4. **Adoption needs the node's own external probe as corroboration.** An in-place host adoption
   happens only when the external probe reports the same candidate the peers confirmed. If the
   probe is unavailable, the controller logs the candidate and holds; peer-only adoption is not
   allowed because it can move a working node to a proxy/CGNAT egress address that no peer can
   reach. If the probe disagrees, the controller logs and holds, and suppresses the restart
   fallback while the disagreement is current. The #769 probe-only restart path remains as a
   fallback but now requires two consecutive probe readings with no peer disagreement. A failed
   compare-and-swap, an epoch change, late responses or the stop word discard the round; a
   cooldown after an adoption is hysteresis against flapping.
5. **No health-signal change.** `/health`, finality peer-liveness fields and heartbeat semantics
   are untouched. The exchange lives in the authenticated comm RPC; no unauthenticated HTTP health
   probe is consulted for endpoint authority.

## Non-claims and limits

- No consensus, block, Rholang, state-transition, identity, TLS-trust, bonding or wire-block
  change; the node id, validator key and ports are unchanged, and addresses are not consensus data.
- An explicit `--host` (including DNS) is never overridden; only `--host` unset with
  `--dynamic-ip` runs the maintenance task.
- Observed source addresses can be shared egress/proxy addresses, per-destination routing or
  non-dialable NAT addresses; the exchange does not perform a dial-back or prove reachability.
  WireGuard/static VPS and DNS remain the recommended public-validator setups.
- No third-party endpoint gossip and no reputation system: a peer can fabricate its answer, and
  the quorum rule is an availability heuristic, not a proof against Sybil identities. TLS still
  pins the node id, so a wrong advertised address cannot impersonate another validator.
- Older peers without the RPC are supported (no observation, fallback to the external-probe path);
  no mixed-version break is introduced.
