# A2 channel-proxy D2-subset assertions

Source `bfa6352df3533d1b40d65c194f42456d33420366`; binary `target/debug/rnode`
`8caab2edfd33a874a673c34bba3c2083953dd8b043691ab08e11cf5b452e2b23`.

| Acceptance row | Test | Log and asserted text |
| --- | --- | --- |
| A package is a local handle; application code sends/receives/peeks without a manual RPC per call | `node/tests/channel_proxy.rs::package_grants_and_protected_state`, `node/tests/channel_cli.rs::the_channel_cli_drives_the_reference_gate_end_to_end` | `channel_proxy_acceptance.log`: package JSON round-trip, `the package carries no key`; `channel_cli.log`: `install`, `package`, `send`, `peek`, `receive` all exit 0 with `reply=` values |
| A write-only grant cannot read; a read-only grant cannot write | `package_grants_and_protected_state` | `channel_proxy_acceptance.log`: `receive not granted` for the send-only caller and `send not granted` for the receive-only caller |
| A destructive receive consumes exactly one; a separately granted peek consumes none | `package_grants_and_protected_state` | `channel_proxy_acceptance.log`: two peeks return `"hello"`, a receive returns `"hello"`, a later peek returns `"nil"` |
| Denied, no-grant and wrong-domain operations neither disclose nor modify protected state | `package_grants_and_protected_state` | `channel_proxy_acceptance.log`: `send not granted` does not contain `secret`; `no grant`; the target refuses a deploy signed for the source genesis; the queue probe stays `"nil"` |
| Duplicate intents/results and a lost reply recover the same result without a duplicate effect | `node/tests/channel_proxy.rs::dedupe_recovery_and_revocation` | `channel_proxy_acceptance.log`: two signed deploys with one operation ID yield one `"one"`; the unread-reply send is recovered by `receipt` → `"sent"`; the queue holds one `"two"` |
| A client restart/resume recovers the operation by ID | `dedupe_recovery_and_revocation`, `the_channel_cli_drives_the_reference_gate_end_to_end` | `channel_proxy_acceptance.log`: the package JSON and the operation ID are re-derived from the record; `channel_cli.log`: the receipt is read in a fresh `rnode` process |
| Replay from recorded inputs produces the same post-state; no external I/O in the reduction | `casper/tests/channel_proxy_replay.rs::play_and_replay_agree_for_channel_gate_terms` | `channel_replay.log`: `ok`; five blocks install/grant/send+peek+receive+receipt/pending/revoke/post-revoke; play == replay hashes; the recorded terms contain no `http://`, `https://`, `ws://` or `rnode://` |
| Revocation during a pending receive | `dedupe_recovery_and_revocation`, `play_and_replay_agree_for_channel_gate_terms` | `channel_proxy_acceptance.log`: the pending receipt becomes `revoked`; the revoked caller gets `receive not granted` and `peek not granted`; a later send is received by another allowed caller. `channel_replay.log`: the pruned receipt and refused send are replayed |
| Unsupported join/subscription cases documented | `docs/src/developer/native-channel-proxies.md` | the page's "What this slice does and does not do" lists `remoteCap!`, automatic continuation, outbox, subscription/join, child-grant delegation and owner rotation |

## Reference-gate findings fixed while building the witness

1. `bundle+{*gate}` registration did not match the client's `@(_, gate)` destructuring; the gate now
   registers `(0, *gate)`.
2. `opId`/`payload` were contract name parameters while the client sends values; the signature is now
   `gate(@method, deployerId, reply, @opId, @payload)`.
3. The client term used `gate!` for a name bound by `@(_, gate)`; it is now `@gate!`.
4. `adminCmd` was unreachable after the install deploy; grant/revoke are now owner-authenticated arms
   on the published gate, with revocation pruning pending receives.

## Non-active controls

`native_federation.log` is the regression that the native caller-signed primitive this package wraps
is unchanged: one test, `ok`.
