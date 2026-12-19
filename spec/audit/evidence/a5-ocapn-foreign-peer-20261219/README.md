# a5-ocapn-foreign-peer-20261219

**Evidence locality.** `local-devnet`

## Scope

Foreign-peer acceptance for the remaining A5/D5 row of
[issue #734](https://github.com/rhovision-org/rholo/issues/734) (parent #688): at least one real
foreign CapTP/OCapN peer plus an independent control pass, exercising imported/exported
capabilities, identity, attenuation, revocation, resource bounds and failure isolation. The foreign
peer is Agoric's published `@endo/ocapn` 1.1.1 over its WebSocket netlayer; the independent control
is the OCapN project's Python conformance suite at
`31f0b806108a55d76a6ede5af7e413818dfb9221` against a live node over `tcp-testing-only`. The harness
is committed at `tools/ocapn-foreign-peer/` with runbook
`spec/audit/runbooks/a5-ocapn-foreign-peer-20261219.md` and scope
`docs/src/contributor/decision-record-734.md`.

## Provenance

| | |
|---|---|
| gate | `A5-OCAPN-FOREIGN-PEER` |
| source | `615489f976f40260591fec38b6a2d8ef2e7f2c26` |
| binary | `13b2f1d025140b1adb76761f884767c6e86fbd4734a0907eca9df3c21daf964d` |
| run | local drill — `tools/ocapn-foreign-peer-drill.sh` (not a CI run) |
| reference | `@endo/ocapn` 1.1.1 npm package; OCapN test suite `31f0b806108a55d76a6ede5af7e413818dfb9221`; Agoric Noise core cited in `spec/audit/evidence/ocapn-noise/` (not re-run here) |
| packaged | `2026-12-19T14:33:59+00:00` |
| verdict | **PASS** |

Every file listed in `manifest.json` is hashed in `SHA256SUMS.json`. **`execution_proven` is
false**: the digests prove the bytes are the bytes, not that the run happened or that its verdict is
sound.

The peer pins are in `raw/peer-pins.txt` (Node v24.23.0, npm 11.21.3, exact `@endo/ocapn` 1.1.1 and
`@endo/pass-style` 1.8.2, lockfile sha256); the harness is at commit `615489f976` with a clean
source tree (`raw/source-clean.txt`). No identity file or private key is in the pack.

## Result

- `raw/identity.log` — `@endo/ocapn` dialled the node by `base32(Ed25519 verifying key)`, verified
  the WebSocket in-band challenge signature, and refused a wrong-key designator
  (`Connection closed during handshake.` / `Invalid signature`). This is client verification of
  the server, not client authentication.
- `raw/ertp.log` — fetched `rho:rchain:ertp`; `makeIssuerKit('D5','nat')` returned three
  descriptors; issuer name/kind and mint issuer answered; `getCurrentAmount` returned
  `(true, (brand, 0))`; passing the imported brand back to `amountMath.make(brand, 10n)` resolved,
  and `getValue` returned `(true, 10)`; `getCurrentAmountNotifier` was an ordinary `(false, reason)`
  value, not a CapTP break.
- `raw/attenuation.log` — a denied ERTP arm broke with `the capability rho:rchain:ertp does not
  expose that method; it exposes getRevIssuer, makeIssuerKit`; chain height was unchanged; the same
  session still answered a fixture echo.
- `raw/revocation.log` — single-facet revocation recorded and listed, a new ERTP call refused
  without moving the chain, the already-returned purse still answered, revoke-all refused the
  purse, a previously observed block remained readable through `/api/block/{hash}`, and fixture
  calls still answered.
- `raw/bounds-capability.log` — two sessions contending for one capability admitted one (which
  produced a block) and refused the other with `one capability may take at most 1 of the chain
  bridge's 4 deploys per second`.
- `raw/bounds-session.log` — one session issuing three distinct capability calls hit
  `this session may take at most 2 of the chain bridge's 4 deploys per second`. Because the node
  handles one bridge deploy at a time in the session loop, the first two calls consumed the
  two-token burst and broke post-budget on a non-Rholang Float64 argument before any deploy; the
  numeric cap is also covered by the Rust budget unit tests.
- `raw/failure-isolation*.log` — peer A was killed after establishing a session; peer B answered on
  its surviving session; a third session answered; an ordinary signed native deploy landed in a
  block (`height 1 -> 2`).
- `raw/conformance.log` — the pinned Python conformance suite against the live node over
  `tcp-testing-only`: `op_abort` 1/1, `op_start_session` 5/5, `op_deliver` 4/4, `op_listen` 3/3,
  `op_gc` 4/4, `third_party_handoffs` 7/7 (24/24). This controls the protocol/session
  implementation; it does not corroborate ERTP, attenuation, revocation or budget observations.

**D5 is not ticked.** The foreign-websocket acceptance row and independent control are delivered;
the production `noise` transport still has no published foreign session peer. The work adds no
consensus, genesis, block-format, reducer, fee-rule, state-leaf, Rholang, CapTP-wire or Lean-law
change.

## What this does not establish

- **No foreign session peer over the production `noise` transport.** `@endo/ocapn-noise` is
  unpublished and has no netlayer; the OCapN suite's new `Noise_XK` meta-netlayer is a different
  protocol from this node's Endo-XX `noise`. The Agoric Noise core handshake
  (`spec/audit/evidence/ocapn-noise/`) is core-level evidence, not a live session; it was cited,
  not re-run in this pack. D5 remains unticked.
- **Not mutual client authentication or peer identity.** WebSocket authenticates only the server;
  the node does not identify the peer, bind a session to a deployer key (Law 63a / AUDIT C221),
  delete registry entries, persist revocations, or enforce a reconnect-resistant per-peer bound.
- **Not node-called peer exports.** The peer imports node exports and passes a capability back as
  an argument; the JavaScript client exports no server object the node invoked.
- **Not an exhaustive ERTP surface or bridge-bounds sweep.** The node-wide 4/s and registration
  caps remain Rust unit/membrane witnesses. The per-session observation uses the post-budget
  argument-refusal path, not two live concurrent deploys on one session.
- **Not an in-flight cancellation or rollback claim.** Killing peer A does not claim its in-flight
  work was cancelled; the native deploy is a separate ordinary deploy.
- **Not a production, release-binary, multi-host or public-testnet result.** One loopback host,
  debug build, dev-mode node, throwaway keys; no timing or throughput claim.

## Reproduce

From the pinned source commit `615489f976f40260591fec38b6a2d8ef2e7f2c26` (clean tree):

```sh
tools/ocapn-foreign-peer-drill.sh
python3 tools/evidence-pack.py verify \
  --record spec/audit/evidence/a5-ocapn-foreign-peer-20261219 --require-pins
```

The drill builds `target/debug/rnode`, runs `npm ci` in `tools/ocapn-foreign-peer/` (pinned
`@endo/ocapn` 1.1.1 lockfile), starts one fresh node per scenario with an ephemeral WebSocket
listener, and runs the pinned Python suite against a live node over `tcp-testing-only` (cloning the
suite into `target/ocapn-test-suite` when `OCAPN_TEST_SUITE` is unset). It writes
`target/a5-ocapn-foreign-peer/` and exits non-zero on any failed assertion.
