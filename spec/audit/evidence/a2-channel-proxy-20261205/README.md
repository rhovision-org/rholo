# a2-channel-proxy-20261205

**Evidence locality.** `local-devnet`

## Scope

This is the **D2 subset** witness for packaged native channel proxies (A2, issue
[#711](https://github.com/rhovision-org/rholo/issues/711), parent
[#688](https://github.com/rhovision-org/rholo/issues/688)). It answers one question: does the
client module, the owner-authenticated reference gate and the `rnode channel` CLI demonstrate the
acceptance rows #711 claims, with deterministic reduction and without a consensus change?

Two isolated local networks are started with distinct genesis identities. The target network owns
the reference `OwnerGate.rho`; the source network supplies a **wrong** genesis identity. The caller
signs every channel call in the target's genesis domain (D-1), submits it to the target's deploy
service, and reads the reply on the deploy's own channel. A separate reducer-level test installs the
gate, grants a caller, runs send/peek/receive/receipt, starts a pending receive, revokes and replays
every block from its recorded inputs.

## Provenance

| | |
|---|---|
| gate | `D2-CHANNEL-PROXY-SUBSET` |
| source | `bfa6352df3533d1b40d65c194f42456d33420366` |
| binary | `8caab2edfd33a874a673c34bba3c2083953dd8b043691ab08e11cf5b452e2b23` |
| run | `tools/channel-proxy-drill.sh` (local drill; not a CI run) |
| reference | none |
| packaged | `2026-12-05T14:09:58+00:00` |
| verdict | **PASS** |

Every file listed in `manifest.json` is hashed in `SHA256SUMS.json`. **`execution_proven` is
false**: the digests prove the bytes are the bytes, not that the run happened or that its verdict is
sound.

## Result

Six arms, one process at a time; all passed:

| Arm | Log | Reading |
| --- | --- | --- |
| client/gate unit tests | `raw/channel_proxy_unit.log` | 21 passed: package/operation-ID/golden vector, payload parsing, receipt-ID trap, grant/revoke terms, gate template shape |
| replay witness | `raw/channel_replay.log` | 1 passed: install, grant, caller send/peek/receive/receipt, pending receive, revoke, post-revoke receipt and refused send all play and replay to the same post-state hash; recorded terms name no network endpoint |
| CLI argument surface | `raw/cli_args.log` | 1 passed: nested `channel` subcommands and required fields |
| two-network acceptance | `raw/channel_proxy_acceptance.log` | 2 passed: grants/protected state, and dedupe/lost reply/client resume/revocation-during-wait |
| CLI end to end | `raw/channel_cli.log` | 1 passed: real `rnode` install, send, peek, receive, fresh-process receipt, grant, revoke |
| native primitive regression | `raw/native_federation.log` | 1 passed: the caller-signed remote deploy this package wraps is unchanged |

`raw/assertions.md` maps each #711 acceptance row to the test and the asserted text.

The run also fixed four defects the merged reference gate had never executed: the registry tuple
shape, the contract's value parameters, the client's `@gate!` name use, and the unreachable admin
channel (now owner-authenticated grant/revoke with revocation pruning pending receives).

## What this does not establish

- **D2 is not complete.** There is no `remoteCap!(msg)` / `for (x <- remoteCap)` interpreter syntax,
  no in-reducer resolution and no automatic local continuation. `receive` is an asynchronous intent
  resolved by `receipt`.
- No durable client outbox and no offline queue. Resume is by the caller-supplied operation ID; the
  CLI keeps no state and prints the ID.
- No subscription, join, cross-owner atomicity or child-grant delegation.
- No owner transfer or rotation: losing the installer key leaves admin frozen. Receipts and the
  queue grow without bound; revocation prunes only the revoked caller's pending receives, not
  receipts or already-queued messages.
- The package's grant is a client-side guard; the on-chain grant is authoritative. Refusals are not
  stored as receipts, so a retry after a grant change re-evaluates.
- One local loopback host, two in-process nodes, a debug build. Not a multi-host, production-timing
  or TLS claim; the deploy endpoint is plaintext gRPC.
- The replay witness asserts deterministic reduction over chain-native channels; the reducer is not
  a sandbox. It does not prove a network-fault matrix or a second independent implementation.
- No consensus, genesis, block-format, reducer or system-process change; no RC arm; no D7 change.
  **D2 remains unticked on #688.**

## Reproduce

```sh
tools/channel-proxy-drill.sh
python3 tools/evidence-pack.py verify \
  --record spec/audit/evidence/a2-channel-proxy-20261205 --require-pins
```

The drill builds `target/debug/rnode`, writes the source and binary pins, and runs each arm with
`--test-threads=1`. The pins above are the HEAD and binary this record was packed from.
