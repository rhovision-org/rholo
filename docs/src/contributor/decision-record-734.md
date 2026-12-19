# Decision record: OCapN foreign-peer acceptance (#734)

**Status: accepted on `fix/734-foreign-peer`.** This record answers
[rhovision-org/rholo#734](https://github.com/rhovision-org/rholo/issues/734), the OCapN interop
request split from #249 and #713, and records the scope of the remaining A5/D5 foreign-peer
acceptance row. It adds no consensus, state, wire or Lean-law change.

## Why this record exists

The A5 membrane slice (#715, #733) delivered transport qualification, published-arm attenuation,
per-session spend and registration bounds, runtime revocation and native-path isolation. The one
row left open was: **at least one real foreign CapTP/OCapN peer plus an independent control pass**,
exercising imported/exported capabilities, identity, attenuation, revocation, resource bounds and
failure isolation. #734 is the home of that residual.

The published foreign implementation available is Agoric's `@endo/ocapn` **1.1.1** from npm, over its
`websocket` and `tcp-testing-only` netlayers. It is also the stack the request came from. There is
**no published foreign implementation that speaks this node's Endo-XX `noise` session protocol**:
Agoric's `@endo/ocapn-noise` is unpublished and ships no netlayer, and the OCapN project's test
suite added a different `Noise_XK` meta-netlayer over another transport. Those are not the same
wire protocol, and this record does not conflate them.

## Decisions

1. **The real foreign peer is Agoric's published `@endo/ocapn` 1.1.1 over its WebSocket netlayer.**
   The harness pins the exact npm package and its lockfile, runs it as a separate process against a
   real `rnode`, and does not substitute a hand-written socket or an in-tree fixture for the peer.
2. **The independent control is the OCapN project's Python conformance suite at pinned commit
   `31f0b806108a55d76a6ede5af7e413818dfb9221`, driven against a live node over
   `tcp-testing-only`.** The node publishes the suite's fixtures, so the control is a real foreign
   protocol/session implementation against the node, not only the standalone fixture binary. It
   controls the protocol implementation; it does not corroborate ERTP argument handling,
   attenuation, revocation or bridge budgets.
3. **One fresh node per scenario.** Identity, ERTP capabilities, attenuation, revocation,
   per-capability and per-session bounds, and failure isolation each start a fresh data directory,
   identity and ephemeral ports. Tokens, revocations and chain state cannot leak between
   observations. The shell drill records a source pin and binary digest, does not copy identity
   files or private keys into evidence, and fails on an unexpected refusal without retrying.
4. **What the acceptance covers.** Node identity is verified as the WebSocket server's in-band
   challenge signature against the dialled `base32(Ed25519)` designator; a wrong-key designator is
   refused by the client. ERTP capabilities cross as descriptors, a capability is passed back as an
   argument, an unsupported ERTP arm is an ordinary `(false, reason)` value, a denied published arm
   breaks before a deploy with height unchanged, revocation refuses new calls while a returned purse
   and an observed block stay readable, the peer observes per-capability and per-session refusals,
   and killing one peer does not stop another session, a third session, or a native signed deploy.
5. **The per-session live observation is bounded by the node's session model.** A bridged deploy is
   awaited inside the session loop, so one node session does not process two bridge deploys
   concurrently. The live peer observes the session refusal through a post-budget, pre-deploy
   argument refusal on three distinct capabilities; the numeric 2/s cap is additionally covered by
   the Rust budget unit tests. The acceptance does not claim two concurrent live deploys on one
   session.
6. **D5 is not ticked.** The foreign-websocket acceptance row and independent control are delivered,
   but D5 still names a published session-level foreign `noise` peer and that peer does not exist.
   The missing foreign `noise` session and session-to-deployer binding (Law 63a / AUDIT C221)
   remain non-claims. Registry GC, durable revocation and a reconnect-resistant per-peer bound
   remain out of scope.
7. **No Lean law is added.** The work is a committed harness, evidence record, runbook and
   documentation update. The formal law register and consensus/state semantics are unchanged; the
   existing Law 63a decision remains the authority on session-to-deployer attribution.

## Evidence

`spec/audit/evidence/a5-ocapn-foreign-peer-20261219/` (gate `A5-OCAPN-FOREIGN-PEER`, locality
`local-devnet`, source and binary pins, `execution_proven` false) and
`spec/audit/runbooks/a5-ocapn-foreign-peer-20261219.md`; harness `tools/ocapn-foreign-peer/` and
`tools/ocapn-foreign-peer-drill.sh`. The D5 row in [decision-record-688.md](decision-record-688.md)
and the CapTP non-claims in [network-architecture.md](network-architecture.md) record the delivered
row and the remaining `noise` residual.

## Non-claims

- No foreign session peer over the production `noise` transport; the `noise` handshake against
  Agoric's Noise core remains core-level evidence, not a live session.
- WebSocket authenticates only the server; this is not mutual client authentication, peer
  authorisation or peer identity on chain.
- The node does not call capabilities exported by the foreign peer (the JavaScript client exports
  no server object); imported/exported means the node's exports imported and passed back by the
  peer.
- No exhaustive ERTP surface, node-wide 4/s or registration-cap cap witnessed through the peer
  (those remain Rust unit/membrane witnesses), no revocation persistence or consensus enforcement,
  and no claim about cancelling an in-flight deploy when a peer disappears.
- One loopback host, debug build, dev-mode node; no multi-host, production-load, release-binary or
  public-testnet claim.
