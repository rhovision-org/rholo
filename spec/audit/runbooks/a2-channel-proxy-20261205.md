# A2 channel-proxy D2 subset witness (2026-12-05)

**Issue:** [#711](https://github.com/rhovision-org/rholo/issues/711) (A2, parent #688).
**Gate:** `D2-CHANNEL-PROXY-SUBSET` (D2 remains **partial**).
**Evidence:** `spec/audit/evidence/a2-channel-proxy-20261205/`.
**Source:** `bfa6352df3533d1b40d65c194f42456d33420366`; binary `target/debug/rnode`
`8caab2edfd33a874a673c34bba3c2083953dd8b043691ab08e11cf5b452e2b23`.

## Run

Local loopback, one host, debug build, one test process at a time. Reproduce with
`tools/channel-proxy-drill.sh`; it writes `target/a2-channel-proxy/` and exits non-zero on any arm
failure.

```sh
cargo test -p rchain-casper --lib protocol::channel_proxy -- --test-threads=1 --nocapture
cargo test -p rchain-casper --test channel_proxy_replay -- --test-threads=1 --nocapture
cargo test -p rchain-node --lib \
  configuration::commandline::options::tests::channel_subcommands_parse_their_required_shape \
  -- --test-threads=1 --nocapture
cargo test -p rchain-node --test channel_proxy -- --test-threads=1 --nocapture
cargo test -p rchain-node --test channel_cli -- --test-threads=1 --nocapture
cargo test -p rchain-node --test native_federation -- --test-threads=1 --nocapture
```

## Topology

The two-network arms start a **source** and a **target** standalone node with distinct genesis
identities and network ids, one funded validator each, and funded caller keys on the target. Each
node has its own data directory, ports and discovery port. The target owns the reference
`OwnerGate.rho`; the source is used only for its genesis identity (the wrong-domain arm).

The caller signs a channel term in the **target** genesis domain (D-1) and submits it to the
target's deploy service. A gate refusal is an in-band `("error", reason)` reply; the deploy itself
succeeds. The wrong-domain deploy is signed for the source domain and is refused at the target's
admission.

The reducer-level replay witness needs no node: `RuntimeManager` plays five blocks — install, grant,
caller send/peek/receive/receipt/pending, revoke, post-revoke receipt and refused send — and replays
each from its recorded `ProcessedDeploy` list.

## What was run

| Clause | Test |
| --- | --- |
| Client/gate unit surface | `casper::protocol::channel_proxy::tests` (21 tests) |
| The gate registers a tuple, binds values and has no unreachable admin channel | `owner_gate_template_registers_a_tuple_and_binds_the_installer` |
| `receipt` names the effect's operation ID | `receipt_term_carries_the_effect_operation_id` |
| Owner grant/revoke terms parse and invoke the owner arms | `grant_and_revoke_terms_invoke_the_owner_arms` |
| Play and replay agree for install/grant/calls/revoke | `channel_proxy_replay::play_and_replay_agree_for_channel_gate_terms` |
| The CLI parses the nested subcommands and requires the effect ID | `channel_subcommands_parse_their_required_shape` |
| Package is a local handle; client vs on-chain grants | `channel_proxy::package_grants_and_protected_state` |
| Write-only cannot read; read-only cannot write | same |
| Peek consumes none; destructive receive consumes one | same |
| Denied/no-grant/wrong-domain no disclosure or mutation | same |
| Duplicate intents have one effect | `channel_proxy::dedupe_recovery_and_revocation` |
| Lost reply recovered by `receipt`; fresh client re-derives the ID | same |
| Revocation during a pending receive | same, and the replay witness |
| The CLI drives install/send/peek/receive/receipt/grant/revoke | `channel_cli::the_channel_cli_drives_the_reference_gate_end_to_end` |
| The native caller-signed primitive is unchanged | `native_federation::participant_invokes_native_capabilities_in_both_directions` |

## Findings while building the witness

1. **The reference gate had never been executed.** It registered `bundle+{*gate}` while the client
   destructures `@(_, gate)`; `insertArbitrary` returns the stored value unwrapped, so the call
   missed. It now registers `(0, *gate)`, matching the A4 gate.
2. **Contract value parameters need `@`.** The gate bound `opId` and `payload` as name patterns
   while the client sends byte arrays and values. The signature is now
   `gate(@method, deployerId, reply, @opId, @payload)`; match patterns inside `match` bind values, so
   the other arms were already correct.
3. **The client's own term used `gate!` for a name bound by `@(_, gate)`.** The name is a value in
   that scope; the term must say `@gate!`. This was a client defect, not a gate one.
4. **`adminCmd` was unreachable.** It was a private name created inside the install deploy and
   neither registered nor returned, so no later deploy could grant or revoke. The gate now captures
   the installer's public key from `rho:rchain:deployerId`, authenticates owner-signed
   `grant`/`revoke` arms, and prunes a revoked caller's pending receives with a
   `("error","revoked")` receipt.
5. **The deploy anchor expires.** With `propose-on-deploy` the chain advances several blocks per
   call; a deploy anchored at block 0 is refused after the 50-block lifespan. The witnesses resolve
   the anchor at the node's current height, as `rnode deploy` does when the flag is omitted.
6. **`propose-on-deploy` alone did not settle the install block in this harness.** The arm keeps
   `autopropose = true` as well; the continuous timer is the fallback the attestation path needs.
7. **The installer's key is the only admin key.** There is no owner transfer or rotation. Losing it
   leaves grant/revoke frozen; that is a documented non-claim, not a hidden key.
8. **Receipts and the queue are not garbage-collected.** Revocation prunes pending receives only.
   A production gate should add an owner-only prune arm with a retention policy.
9. **The operation-ID preimage is unchanged.** Grant and revoke are owner commands without an
   `OperationKind`; the frozen golden vector still passes.

## Evidence

`spec/audit/evidence/a2-channel-proxy-20261205/` (gate `D2-CHANNEL-PROXY-SUBSET`, locality
`local-devnet`): `raw/assertions.md` maps every acceptance row to a test and an asserted string;
`raw/channel_proxy_unit.log`, `raw/channel_replay.log`, `raw/cli_args.log`,
`raw/channel_proxy_acceptance.log`, `raw/channel_cli.log` and `raw/native_federation.log` are the six
arms; `raw/command.txt`, `raw/result.txt`, `raw/source-sha.txt`, `raw/binary-sha256.txt` and
`raw/test-binaries.txt` pin the run. Packed with `tools/evidence-pack.py` and verified with
`--require-pins`; `execution_proven` is false.

## Non-claims

- One local loopback host, two in-process nodes, a debug build; not a multi-host, multi-validator,
  production-timing or TLS result. The deploy endpoint is plaintext gRPC.
- **D2 remains partial.** No `remoteCap!(msg)` / `for (x <- remoteCap)` interpreter syntax, no
  in-reducer resolution, no automatic local continuation. `receive` is an asynchronous intent
  resolved by `receipt`.
- No durable client outbox or offline queue; resume is by the caller-supplied operation ID. The CLI
  keeps no state.
- No subscription/join, cross-owner atomicity, child-grant delegation or owner rotation.
- Revocation is on-chain and owner-only; receipts and the queue grow without bound; a revoked
  sender's already-queued messages are finalized effects and are not removed.
- Refusals are not stored as receipts; a retry after a grant change re-evaluates. The package grant
  is a client-side guard; the on-chain grant is authoritative.
- The replay witness asserts deterministic reduction over chain-native channels; the reducer is not
  a sandbox, and no independent implementation is exercised.
- No consensus, genesis, block-format, reducer or system-process change; no RC arm; no D7 change.
  D2 is not ticked on #688.
