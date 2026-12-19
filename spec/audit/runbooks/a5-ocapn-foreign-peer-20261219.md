# A5 foreign-peer acceptance (2026-12-19)

**Issue:** [#734](https://github.com/rhovision-org/rholo/issues/734) (A5/D5 residual, parent #688).
**Gate:** `A5-OCAPN-FOREIGN-PEER`. **D5 remains unticked** for the missing foreign `noise` session
peer.
**Evidence:** `spec/audit/evidence/a5-ocapn-foreign-peer-20261219/`.
**Harness:** `tools/ocapn-foreign-peer/` (pinned `@endo/ocapn` 1.1.1 and lockfile),
`tools/ocapn-foreign-peer-drill.sh`.

## Run

```sh
tools/ocapn-foreign-peer-drill.sh
python3 tools/evidence-pack.py verify \
  --record spec/audit/evidence/a5-ocapn-foreign-peer-20261219 --require-pins
```

The drill builds `target/debug/rnode`, installs the pinned Node package with `npm ci`, starts one
fresh standalone dev-mode node per scenario, and writes raw logs to
`target/a5-ocapn-foreign-peer/`. Node/npm versions, the lockfile digest and the exact package
versions are recorded in `raw/peer-pins.txt`; the source commit and binary digest are recorded
before the run. No identity file or private key is copied into the output.

## Topology

- Node: `target/debug/rnode run` with a fresh data directory, identity, validator/deployer test key,
  `propose-on-deploy`, and a loopback `websocket` listener (plus a `tcp-testing-only` listener only
  for the control node).
- Foreign peer: Agoric's published `@endo/ocapn` 1.1.1 over its `websocket` netlayer, run as a
  separate Node process (and separate clients for the two-session bound and failure-isolation
  scenarios).
- Independent control: OCapN project's Python conformance suite at
  `31f0b806108a55d76a6ede5af7e413818dfb9221`, run against a live node over `tcp-testing-only`.
  The suite is cloned into `target/ocapn-test-suite` when `OCAPN_TEST_SUITE` is not supplied.

## What was run

| Clause | Scenario | Observation |
| --- | --- | --- |
| Node identity | `identity` | `@endo/ocapn` verifies the node challenge signature against the dialled `base32(Ed25519)` designator; a wrong-key designator is refused by the client. This is server verification, not client authentication. |
| Imported/exported capabilities | `ertp` | Fetch `rho:rchain:ertp`; `makeIssuerKit('D5','nat')` returns three descriptors; issuer name/kind and mint issuer answer; a returned purse balance is `(true, (brand, 0))`; passing the imported brand back to `amountMath.make(brand, 10n)` resolves and `getValue` returns `(true, 10)`; an unsupported arm returns `(false, reason)`, not a CapTP break. |
| Attenuation before deployment | `attenuation` | A denied arm on published ERTP breaks with the allowed-surface reason; chain height is unchanged; the same session still answers a fixture call. |
| Revocation and held capabilities | `revocation` | Single-facet revocation is listed and refuses a new ERTP call without a block; the already-returned purse still answers; revoke-all refuses the purse; an observed block remains readable through `/api/block/{hash}`; fixture calls still answer. |
| Per-capability bound | `bounds-capability` | Two sessions contend for one capability; one is admitted and produces a block, the other promptly breaks with the 1/s capability-share reason. |
| Per-session bound | `bounds-session` | One session issues three distinct capability calls without awaiting; the first two take the two-token burst and break post-budget on a non-Rholang Float64 argument before any deploy, and the third breaks with the 2/s session-share reason. The numeric cap is also covered by the Rust budget unit tests. |
| Session survival and failure isolation | `failure-isolation` | Peer A is killed after establishing a session; peer B answers on its surviving session; a third session answers; an ordinary signed native deploy lands in a block. |
| Independent control | `control` | The pinned Python suite passes all six modules against the live node over `tcp-testing-only` (24/24), including crossed hellos, promise pipelining, GC and third-party handoffs. |

## What this does not establish

- **No foreign session peer over the production `noise` transport.** `@endo/ocapn-noise` is
  unpublished and ships no netlayer; the OCapN suite's new `Noise_XK` meta-netlayer is a different
  protocol from this node's Endo-XX `noise` transport. The existing Agoric Noise core handshake
  evidence remains core-level evidence, not a live session. D5 is therefore **not ticked**.
- **Not mutual client authentication.** WebSocket has the server sign an in-band challenge; the
  client proves nothing, and the node has no peer identity or authorisation, no session-to-deployer
  binding (Law 63a / AUDIT C221), no registry GC and no durable revocation.
- **Not node-called peer exports.** The peer imports node exports and passes a capability back as
  an argument; this is not the node invoking a capability it imported from the foreign peer.
- **Not an exhaustive bridge-bounds sweep.** The live peer observes one capability-share and one
  session-share refusal; the node-wide 4/s and registration caps remain covered by the Rust unit and
  membrane witnesses. The per-session observation uses the post-budget argument refusal because the
  node handles one bridge deploy at a time in the session loop.
- **Not a production or public-testnet result.** One loopback host, debug build, dev-mode node,
  throwaway keys; no multi-host timing, release binary or production load claim.
- **Not cancellation or rollback.** Killing a peer does not claim its in-flight work is cancelled or
  rolled back; the native deploy is a separate ordinary deploy.

## Non-claims

- The work is harness, evidence and documentation only: no consensus, genesis, block-format,
  reducer, fee-rule, state-leaf, Rholang, CapTP wire or Lean-law change; no RC arm and no D7 change.
- The Python conformance suite controls the protocol/session implementation on
  `tcp-testing-only`; it does not corroborate the ERTP, attenuation, revocation or budget
  observations made through the WebSocket peer.
