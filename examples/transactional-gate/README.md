# TransactionalGate — a generalized 2PC participant

`TransactionalGate.rho` is the reference participant for A4's generalized native two-phase commit.
It is an ordinary deployed Rholang contract; it is not genesis, not a system process, and it changes
no consensus rule.

## What it holds

One linear state cell: `(version, value, reservation, receipts)`.

- `version` advances by one per committed write; a prepare names the version it read.
- `value` is the resource; the reference participant applies a signed integer `delta`.
- `reservation` is `Nil` or `(txnHex, resource, expectedVersion, delta, digest, callerPk,
  coordinatorPk)` for the one prepared transaction.
- `receipts` maps `txnHex` to `"committed"` or `"aborted"`; it is the idempotency record.

Every arm consumes and re-produces the state, so calls serialize. The gate is one resource: deploy a
gate per resource.

## The arms

The gate is called as
`gate!(arm, *deployerId, *deployId, a, b, c, d, e, f, g)`.

| arm | data arguments |
| --- | --- |
| `prepare` | `txnHex, resource, expectedVersion, delta, preimage, callerPk, callerSig` |
| `commit` | `txnHex, intentDigest, coordinatorSig, Nil, Nil, Nil, Nil` |
| `abort` | `txnHex, Nil, Nil, Nil, Nil, Nil, Nil` |
| `read` | `resource, Nil, Nil, Nil, Nil, Nil, Nil` |

Replies are `"ready"`, `"committed"`, `"aborted"`, a `(version, value)` tuple, or `("error", reason)`.

## The two signatures

The caller signs the **intent digest**; the coordinator signs the **same digest** at commit.

The canonical intent preimage is length-prefixed and domain-separated:

```
"rholo-general-txn-intent-v1" || txnId || shardId || targetUri || resource
    || expectedVersion(i64 LE) || delta(i64 LE) || callerPubKey
```

`intentDigest = blake2b256(preimage)`. The caller signs the 32-byte digest with secp256k1; the
coordinator signs the same digest at commit. The participant verifies both with
`rho:crypto:secp256k1Verify` (a 32-byte prehash and a DER signature) and stores the coordinator key
from the prepare deploy's `deployerId`. A commit from any other key, or over a different digest, is
refused without changing state.

The Rust helpers live in `casper/src/gateway/invoke.rs`: `intent_preimage`, `intent_digest`,
`invoke_prepare_term`, `invoke_commit_term`, `invoke_abort_term`, `invoke_read_term`.

## Conflict detection

The gate implements optimistic concurrency at the participant:

- a prepare while another transaction holds the reservation replies `("abort", "resource already
  reserved")`;
- a prepare whose `expectedVersion` is not the current version replies `("abort", "stale version")`;
- a commit applies the reserved delta exactly once and advances the version; a repeated commit is
  the stored receipt;
- an abort clears the reservation and records an aborted receipt.

This is one resource and one writer. There is no read-set across gates and no serializability
claim; a multi-resource transaction needs one gate per resource.

## Install

Deploy the file. It registers `(0, *gate)` with `rho:registry:insertArbitrary` and reports the fresh
URI on `@"txn-gate:uri"` and on its own deploy id. The `(0, gate)` pair is deliberate: a lookup of an
`insertArbitrary` value returns the value unwrapped, while the transaction term binds `@(_, gate)`.

The example has no access control on who may propose an intent; any caller that can reach the gate
URI can prepare one, but only with a caller signature over the exact intent. The coordinator is the
node's gateway key.
