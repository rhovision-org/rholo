# Packaged native channel proxies (A2, client subset)

**Status: client module and reference owner gate.** This is the first slice of A2 in
[#711](https://github.com/rhovision-org/rholo/issues/711). It does not add reducer syntax and does not
change consensus, encoding, signatures or genesis state.

The native primitive is a caller-signed remote deploy: see [Cross-shard invoke](../node/shard-invoke.md).
A2 packages that primitive into a channel handle. The package names an owner gate, a shard and a
genesis domain; the client compiles `send`, `receive`, `peek` and `receipt` into ordinary deploys that
call the gate's arms.

## The package

`casper::protocol::channel_proxy::ChannelPackage` (v1) carries:

| field | meaning |
|---|---|
| `genesis_hash` | the owner network's genesis block hash, hex; every deploy is signed in this domain |
| `shard_id` | the owner shard; the deploy service rejects a mismatch |
| `endpoint` | the owner deploy-service endpoint (client routing; not signed) |
| `target_uri` | the registry URI of the owner gate contract |
| `interface` | `rholo-channel-v1` |
| `namespace` | owner-defined operation-ID namespace |
| `grant` | `send`, `receive`, `peek` booleans |

A package with no genesis, no target or no grant is refused before a term is built or signed.

## Operation IDs

`OperationId::derive` is a Blake2b-256 over a domain-separated, length-prefixed preimage:

```text
"rholo-channel-op-v1" ‖ owner-genesis ‖ shard ‖ target-uri ‖ namespace
                       ‖ caller-pubkey ‖ sequence ‖ payload-digest ‖ kind
```

The format is frozen by a golden vector in `casper/src/protocol/channel_proxy.rs`. **A retry must
reuse the same operation ID.** The owner gate stores the receipt under it and returns the stored
receipt on a duplicate, so a lost reply is recovered with `receipt`, not by repeating the effect.
A fresh ID for a retry defeats the dedupe.

## The gate call

Each arm is an ordinary deploy that binds the caller's `rho:rchain:deployerId` and the deploy's own
`rho:rchain:deployId` (the reply channel):

```rholang
new lookup(`rho:registry:lookup`), deployId(`rho:rchain:deployId`),
    deployerId(`rho:rchain:deployerId`), cap in {
  lookup!(`rho:id:gate`, *cap) |
  for (@(_, gate) <- cap) {
    gate!("send", *deployerId, *deployId, opId, payload)
  }
}
```

The owner gate derives the caller's public key from the unforgeable `deployerId`, checks the grant,
deduplicates by `(public key, operation id)` and replies on the deploy's channel. The reference
template is `examples/channel-proxy/OwnerGate.rho`: a contract with a private admin channel for
`grant`/`revoke`, a single linear state channel, a queue, receipts and pending receives.

## What this slice does and does not do

- **Does:** build and sign the four calls; reject a call outside the package grant; sign in the
  owner's genesis domain (D-1); parse the reference gate; and expose the types needed by a CLI or
  client.
- **Does not yet:** wire the CLI, run the two-network D2 acceptance suite, implement a durable client
  outbox, or resume a local continuation. `receive` returns a pending receipt that the caller resolves
  with `receipt`.
- **Never in this slice:** `remoteCap!(msg)` / `for (x <- remoteCap)` syntax in the unmodified
  interpreter; in-reducer proxy resolution; subscription or join; cross-owner atomicity. Those are
  post-Mainnet and, for in-reducer syntax, fork-class.

## Failure semantics

A timeout is an unknown outcome, not a failed write. Read the receipt by operation ID; if it is
absent, retry the same operation ID. `("error", reason)` is an ordinary Rholang value, so failure
composes with local code rather than hanging.

## Evidence

The D2 acceptance record lands under `spec/audit/evidence/a2-channel-proxy-YYYYMMDD/` when the
two-network suite passes. Until then this page claims only the client module and gate template, not
end-to-end packaged-channel acceptance.
