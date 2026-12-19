# Issue #769 follow-up — explicit observed-endpoint exchange

Evidence for the follow-up hardening PR: an authenticated read-only Kademlia observation RPC, one
shared `LocalPeer` endpoint with compare-and-swap host replacement, a pure quorum/validation policy,
and an endpoint-maintenance task that adopts in place only when peer observations and the external
probe agree.

## Red/green relation

- **Before (on #770):** `RPConf.local` was a plain `PeerNode` copied into `RPConf`, `CommState`,
  the transport server/receiver, `GrpcKademliaRpc`, status and node-list; a live advertised host
  could not be changed coherently. There was no peer-observation source, and a probe-only change
  triggered a restart on one probe reading. Nothing distinguished peer evidence from proof of
  inbound reachability.
- **After:** `TlsIo`/`PeerConnectionInfo` carries the accepted socket address beside the
  certificate-proven peer id; the Kademlia server's `ObserveEndpoint` is read-only, requires a
  proven certificate, checks network id, uses its own per-identity rate limiter, canonicalises
  IPv4-mapped IPv6, omits unusable addresses, and returns IP bytes only. `LocalPeer` provides one
  authoritative, clone-shared endpoint with immutable id/ports and CAS host replacement. The
  maintenance loop queries a bounded fixed peer sample each round, requires >=3 distinct agreeing
  ids, a strict majority of the fixed sample, two consecutive fresh rounds, same address family and
  locality class, and external-probe corroboration; a probe-unavailable or disagreeing round holds
  and logs; probe-only fallback restart requires two probe rounds and no peer disagreement; an
  adopted host is announced through ordinary heartbeats and Kademlia pings. `/health` and
  peer-liveness signals are unchanged.

## Tests

- **Pure policy** (`comm/src/observed_endpoint.rs`): wire decode lengths / IPv4-mapped
  canonicalisation; unusable unicast rejection; family/locality-class guard; >=3 distinct quorum,
  strict majority over fixed denominator, duplicate-id dedup, dissent/tie/malformed/unsupported;
  two-round confirmation; probe agreement/unavailable/disagreement; epoch reset; cooldown; probe
  fallback with no peer disagreement.
- **RPC/client** (`comm/src/discovery/grpc_kademlia_rpc_server.rs`,
  `comm/src/discovery/grpc_kademlia_rpc.rs`): read-only handler returns accepted socket IP without
  mutating handlers; missing certificate refused; wrong network / missing remote / unusable
  addresses yield no observation; dedicated observation limiter independent of ping; real mutual-TLS
  loopback round trip returns `127.0.0.1` rather than the client's claimed `203.0.113.7`; client maps
  `UNIMPLEMENTED` to `Unsupported`, malformed bytes to `Malformed`, wrong network/missing oneof to
  `Unavailable`.
- **Local endpoint** (`comm/src/local_peer.rs`, `comm/src/transport/transport_layer_syntax.rs`,
  `comm/src/transport/grpc_transport_receiver.rs`, `node/src/web/status_info.rs`): snapshot/CAS/epoch,
  immutable identity and ports, shared clones, protocol sender and ACK use the adopted host, and
  `/api/status` address follows the adoption.
- **Maintenance** (`node/src/runtime/dynamic_ip.rs`): corroborated change adopts once in place and
  announces; unavailable probe holds peer candidate with no adoption; probe disagreement holds and
  suppresses restart; no peer observations falls back to restart only after two probe rounds;
  stop wins during confirmation; sample selection distinct/bounded/rotated; announcement sends
  heartbeat with new sender and Kademlia pings to distinct peers.
- **Existing #769 tests** retained for config refusal and peer-table same-id endpoint replacement;
  #770's three watch-loop tests were superseded by the maintenance tests and the policy tests.

## Security and consensus non-claims

- No consensus, block, Rholang, state-transition, identity, TLS trust, bonding or wire-block
  change; node id, validator key and ports are unchanged.
- Peer observation is evidence of the outbound source address, not proof of inbound reachability;
  peer-only adoption is disallowed; `--host` is never overridden; same-family/class guard prevents
  locality-class flipping.
- No third-party endpoint gossip, no dial-back/scanning, no `/health` change, no unauthenticated
  endpoint authority. Old peers answer `UNIMPLEMENTED` and remain compatible.

## Commands run

```sh
cargo fmt --all -- --check
cargo test -p rchain-comm --lib
cargo test -p rchain-node --lib runtime::dynamic_ip
cargo test -p rchain-node --lib web::status_info
cargo test -p rchain-node --lib configuration::configuration::tests::dynamic_ip_is_accepted_without_host_and_refused_with_host
cargo test -p rchain-casper --lib protocol::comm_util
cargo test -p rchain-node --test shutdown
cargo test -p rchain-node --tests --no-run
make check-docs
```

Results: comm 184 passed; node `runtime::dynamic_ip` 7 passed; `web::status_info` 5 passed;
configuration dynamic-ip test 1 passed; casper `protocol::comm_util` 19 passed; shutdown 1 passed;
node integration tests compile; `make check-docs` passed (107 pages, links/counts/inventory/mdbook).
Clippy filtered to changed files showed no new warnings; the full `-D warnings` run is still
blocked by pre-existing lints in untouched files on this toolchain.
