# a5-ocapn-membrane-20261205

**Evidence locality.** `local-devnet`

## Scope

A5's remaining membrane slice (issue [#713](https://github.com/rhovision-org/rholo/issues/713),
parent #688): prove that the **published** OCapN chain capabilities expose exactly their documented
arms and refuse a denied method before any deploy; that a **returned** capability keeps its contract's
own arms; that one connection cannot spend the node's whole bridge budget or register without limit;
that an operator can revoke a facet at runtime while finalized state and already-held capabilities
stay readable; and that native Rholo deploys work with **every** CapTP listener disabled.

The numeric bounds, the revocation-route validation and the registering-builder check are unit tests
in the same run. The foreign controls (the Python OCapN conformance suite and Agoric's Noise core)
are cited from their own records, not re-run: they are independent interoperability evidence, and
they are not a live session-level foreign `noise` peer.

One loopback host, one process at a time, debug build. The exact commands are in `raw/command.txt`;
the assertion-to-log map is `raw/assertions.md`.

## Provenance

| | |
|---|---|
| gate | `A5-OCAPN-MEMBRANE-SLICE` |
| source | `c05b24437c070b7c7488b859726f37a804b24ffc` |
| binary | `4f3c44cb8c6703470a1ce527da28620e4ef3c6adaa09ff02a17e066945f13540` |
| run | not a CI run; `tools/ocapn-membrane-drill.sh` on the recorded source |
| reference | none (local witness) |
| packaged | `2026-12-05T11:20:22+00:00` |
| verdict | **PASS** |

Every file listed in `manifest.json` is hashed in `SHA256SUMS.json`. **`execution_proven` is
false**: the digests prove the bytes are the bytes, not that the run happened or that its verdict is
sound.

## Result

- `membrane_unit.log` — the published ERTP object admits exactly `makeIssuerKit` and `getRevIssuer`
  and refuses another method with a sentence naming the capability and the allowed set; one
  capability cannot take another's share; one session cannot spend the whole budget and a second
  session is served; the per-session and node-wide registration bounds refuse with their own
  sentences; a session-less delivery is refused; a revoked facet and a revoke-all refuse at the
  policy layer.
- `http_revoke.log` — the revoke route answers 404 without a bridge, records and lists a capability
  (with `already` on a repeat), and refuses an empty, ambiguous or oversized request.
- `shard_invoke.log` — the registering builder refuses a method that would close its Rholang literal,
  and still renders an ordinary method.
- `ocapn_membrane.log` — a denied method breaks the call inside 5 s and the chain height does not
  move; a returned issuer still answers `getAmountMath` and `makeEmptyPurse`; a revoked published
  facet refuses new calls while the already-returned purse and the finalized blocks stay readable,
  and revoke-all stops the purse too; native deploys land in a block with all four CapTP listeners
  unset and the dial route off.
- `ocapn_listener.log` — the existing bridge and transport suite still passes, including
  `two_sessions_contend_for_one_capabilitys_share_and_one_gets_nothing` (the W-N8-02 contention arm).
- `ocapn_two_nodes.log`, `deploy_block.log` — the two-node dial and the ordinary deploy path are
  unchanged.

## What this does not establish

- One loopback host, debug build; not a multi-host, multi-validator, production-timing or
  reconnect-resistant result.
- **D5 remains partial.** Attenuation, bounds, revocation and native-path isolation are witnessed; a
  published session-level foreign `noise` peer and an independent interop control beyond the cited
  conformance/Noise records are still missing.
- No session-to-deployer binding (Law 63a / AUDIT C221, closed by decision — the relay is the fix).
  The per-session bound is keyed on the node's fresh per-session identifier: **per connection**, not
  per peer, and a reconnect resets it. The node-wide rate is still the spend bound.
- Registration grows are bounded and refused, never deleted; the node-wide counter is
  process-lifetime, so a restart resets the counter, not the chain entries.
- Revocation is in-memory and node-local: cleared by a restart; it does not revoke peer-held
  descriptors, registry entries, blocks, receipts or already-submitted deploys.
- No returned-object method allowlist; returned capabilities keep their contract's arms.
- No consensus, genesis, block-format, reducer or system-process change; no RC arm; no D7 change.

## Reproduce

```sh
tools/ocapn-membrane-drill.sh
python3 tools/evidence-pack.py verify --record spec/audit/evidence/a5-ocapn-membrane-20261205 --require-pins
```

The drill builds `target/debug/rnode`, pins `git rev-parse HEAD` and `sha256sum target/debug/rnode`,
runs the membrane unit tests, the revocation-route tests, the builder test, the membrane integration
suite, the listener suite, the two-node dial and the ordinary deploy suite one process at a time, and
writes `target/a5-ocapn-membrane/`.
