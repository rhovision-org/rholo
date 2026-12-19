# Assertion map

| Clause | Scenario | What must hold |
|---|---|---|
| Real published foreign peer | `identity`, `ertp` | `@endo/ocapn` 1.1.1 completes a WebSocket session to a real `rnode`, verifies the node's challenge signature against the dialled Ed25519 key, and refuses a wrong-key designator. |
| Imported/exported capabilities | `ertp` | Fetch `rho:rchain:ertp`; import brand/mint/issuer; returned issuer/purse/amountMath cross as descriptors; pass the imported brand back to `amountMath.make`; `amountMath.getValue` returns `(true, 10)`; a named unsupported arm returns an ordinary `(false, reason)` value. |
| Attenuation before deployment | `attenuation` | Denied ERTP arm rejects with the allowed-surface reason, chain height is unchanged, and the same session still answers a fixture call. |
| Revocation and held capabilities | `revocation` | Single-facet revocation lists and refuses a new ERTP call without a block; a held purse stays readable; revoke-all refuses the purse; a previously observed block remains readable over HTTP; fixture calls still answer. |
| Resource bounds (per-capability) | `bounds-capability` | Two sessions contending for one capability admit one and promptly refuse the other for the capability share; the admitted call produces a block. |
| Resource bounds (per-session) | `bounds-session` | One session issuing three distinct capability calls without awaiting consumes the two-token burst on the first two (which then break post-budget on a non-Rholang Float64 argument before any deploy) and refuses the third for the session share; chain height is unchanged. The numeric 2/s cap is also covered by the Rust budget unit tests. |
| Session survival/failure isolation | `failure-isolation` | A killed peer's established session does not stop a second peer's held session, a third session, or a native signed deploy landing in a block. |
| Independent control | `conformance` | The OCapN Python conformance suite at `31f0b806108a55d76a6ede5af7e413818dfb9221` passes its modules (live node if supported, otherwise the fixture binary — see `control.txt`). |

Not claimed by these assertions: a foreign session peer over the production `noise` transport (the
published peer speaks WebSocket, not this node's Endo-XX Noise session; see the decision record),
mutual client authentication over WebSocket, node-called peer exports, an exhaustive ERTP surface,
the node-wide 4/s and registration caps (covered by the Rust unit/membrane witnesses), revocation
persistence or consensus enforcement, cancellation of an in-flight deploy when a peer dies, or
multi-host/release/production load.
