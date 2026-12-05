# Packaged native channel proxies (A2, client subset)

**Status: CLI, owner-authenticated reference gate and the D2 subset acceptance.** This is the
second slice of A2 in [#711](https://github.com/rhovision-org/rholo/issues/711) (parent
[#688](https://github.com/rhovision-org/rholo/issues/688)). It does not add reducer syntax and does
not change consensus, encoding, signatures or genesis state. Full D2 remains partial: the
`remoteCap!(msg)` / `for (x <- remoteCap)` application syntax and automatic local continuation
resume are fork-class and remain post-Mainnet.

The native primitive is a caller-signed remote deploy: see [Cross-shard invoke](../node/shard-invoke.md).
A2 packages that primitive into a channel handle. The package names an owner gate, a shard and a
genesis domain; the client compiles `send`, `receive`, `peek` and `receipt` into ordinary deploys
that call the gate's arms. The owner gate is an ordinary Rholang contract, not genesis and not a
system contract.

## The package

`casper::protocol::channel_proxy::ChannelPackage` (v1) carries:

| field | meaning |
|---|---|
| `genesis_hash` | the owner network's genesis block hash, hex; every deploy is signed in this domain |
| `shard_id` | the owner shard; the deploy service rejects a mismatch |
| `endpoint` | the owner deploy-service endpoint (plaintext gRPC; client routing, not signed) |
| `target_uri` | the registry URI of the owner gate contract |
| `interface` | `rholo-channel-v1` |
| `namespace` | owner-defined operation-ID namespace |
| `grant` | `send`, `receive`, `peek` booleans (a **client-side** guard) |

A package with no genesis, no target or no grant is refused before a term is built or signed. The
package carries no private key and no owner identity. The on-chain grant is authoritative; editing
the package's grant cannot widen it.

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

`receipt` names the **effect's** ID. An ID derived with kind `receipt` is a different preimage and
finds no stored result.

## The CLI

`rnode channel …` is a thin client over the module. It keeps no state; every effect call prints
`operation_id=<hex>` before submitting, and that printed ID is the resume handle.

```sh
# Install the reference gate as the owner and write a package for that owner.
rnode -p 40401 channel install \
  --shard-id /root --endpoint http://127.0.0.1:40401 \
  --package-out owner-package.json --private-key-path validator.hex

# A caller package can be written explicitly when the gate already exists.
rnode channel package --genesis-hash <hex> --shard-id /root \
  --endpoint http://owner:40401 --target-uri rho:id:... --namespace app \
  --grant send,receive,peek --out caller-package.json

rnode channel send --package caller-package.json --sequence 1 \
  --payload '"hello"' --private-key-path caller.hex
rnode channel peek   --package caller-package.json --sequence 2 --private-key-path caller.hex
rnode channel receive --package caller-package.json --sequence 3 --private-key-path caller.hex
rnode channel receipt --package caller-package.json --operation-id <effect-id> \
  --private-key-path caller.hex

# Owner-only administration.
rnode channel grant  --package owner-package.json --target <65-byte-pubkey-hex> \
  --grant send,peek --private-key-path validator.hex
rnode channel revoke --package owner-package.json --target <65-byte-pubkey-hex> \
  --private-key-path validator.hex
```

The CLI refuses to sign for an endpoint whose `chain_domain` differs from the package's genesis. A
timeout is an unknown outcome, not a failed write: read the receipt by operation ID before retrying.
`("error", reason)` is an ordinary Rholang value, so the CLI returns it as an error after printing
the operation ID.

## The owner gate

`examples/channel-proxy/OwnerGate.rho` installs as an ordinary deploy. The **installer is the
owner**: the deploy resolves its own `rho:rchain:deployerId` to a public key and closes the gate
over it. Only that key can grant or revoke; there is no owner transfer or rotation, so losing the
installer key leaves admin frozen.

The gate registers `(0, *gate)` through `rho:registry:insertArbitrary` and reports the fresh URI on
`@"channel-gate:uri"` and on the install deploy's own reply channel as `(uri, ownerPk)`. The
two-element tuple matters: lookup returns the stored value unwrapped, and the client binds
`@(_, gate)`.

State is one linear channel: grants, receipts, a queue and pending receives. Every call consumes the
single state datum and returns exactly one replacement.

- **Grant.** The owner sets a key's `(send, receive, peek)` tuple. Granting with `receive = false`
  also prunes that key's pending receives.
- **Revoke.** The owner sets the key to `(false,false,false)`, removes its pending receives and
  writes `("error","revoked")` under each pruned operation ID. Completed receipts and the queue are
  untouched; a later send cannot be delivered to the revoked caller.
- **Send / receive / peek.** A destructive receive consumes exactly one matching message; a
  non-consuming peek consumes none; a receive on an empty queue stores a durable `"pending"`
  intent. Duplicate operation IDs return the stored result and perform no second effect.

The client's `send_term`, `receive_term`, `peek_term` and `receipt_term` call the gate directly; the
grant/revoke builders are owner commands and do not consult the package's grant.

## What this slice does and does not do

- **Does:** build, sign and submit the four calls; owner-authenticated grant/revoke; revocation
  during a pending receive; the CLI; and the two-network D2 subset witness with a replay witness.
- **Does not yet:** implement `remoteCap!(msg)` / `for (x <- remoteCap)` in the interpreter,
  in-reducer proxy resolution, a local continuation that resumes automatically, a durable client
  outbox, subscriptions/joins, child-grant delegation or owner rotation. `receive` returns a pending
  receipt that the caller resolves with `receipt`.
- **Never in this slice:** cross-owner atomicity. A packaged channel is not a transaction.

## Failure semantics

A timeout is an unknown outcome, not a failed write. Read the receipt by operation ID; if it is
absent, retry the same operation ID. A gate refusal is an ordinary value, so failure composes with
local code rather than hanging. Refusals are not stored as receipts; a retry after a grant change
re-evaluates.

## Evidence

The D2 subset acceptance is
[`spec/audit/evidence/a2-channel-proxy-20261205/`](../../../spec/audit/evidence/a2-channel-proxy-20261205/README.md)
(gate `D2-CHANNEL-PROXY-SUBSET`, locality `local-devnet`). It packs the `rchain-casper` client/gate
tests, the replay witness, the two-network acceptance suite, the CLI end-to-end test and the
native-federation regression; `tools/channel-proxy-drill.sh` reproduces it. The
[runbook](../../../spec/audit/runbooks/a2-channel-proxy-20261205.md) records the topology and findings.

The evidence is local-loopback and a debug build. It is not a multi-host, production-timing or
consensus change. D2 is **not** ticked on #688: a real `remoteCap!` application syntax, automatic
continuation and the full D2 acceptance remain post-Mainnet.
