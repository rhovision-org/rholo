# Issue #769 — dynamic-IP hosts and public-validator reachability

Evidence for the `--dynamic-ip` watcher and the operator documentation.

> **Follow-up note:** the single-source watcher described below was later replaced by the
> endpoint-maintenance task (`node/src/runtime/dynamic_ip.rs`), which adds the authenticated
> observed-endpoint exchange, requires two confirmation rounds for the probe-only restart fallback,
> and updates the advertised host in place when peer observations corroborate the external probe.
> The three watch-loop test names listed below from this pack no longer exist on that branch; see
> `spec/audit/evidence/issue-769-observed-endpoint-20261219/README.md` for the current tests.

## Behaviour before / after

- **Before:** `protocol-server.dynamic-ip` was refused as an inert key (`check_inert_config`,
  AUDIT C143), and `comm/src/who_am_i.rs::check_local_peer_node` called `check_all(None, …)`, whose
  fallback to `"localhost"` made an all-sources-failed probe indistinguishable from a real address
  change. Nothing called it, so a node with `--host` unset kept advertising its startup guess for
  ever.
- **After:** `who_am_i::probe_external_address` returns `ExternalAddressProbe::{Found, Unavailable}`
  and `ExternalAddressProbe::check` classifies a probe as `Unchanged`, `Changed { from, to,
  source }` or `Unavailable`; the UPnP fallback is read-only, so the periodic probe does not rewrite
  port mappings. `node/src/runtime/dynamic_ip.rs` retries `Unavailable` and, on a confirmed change,
  logs the old/new address and asks `main` for a graceful restart (drain listeners, print the
  reason, exit non-zero) through the new `shutdown::request_restart` latch. `--dynamic-ip` is
  accepted when `--host` is unset and refused when `--host` is set. A node id whose address changes
  replaces its endpoint in the peer table under the same id.

## Tests (red/green relation)

- `comm/src/who_am_i.rs::tests::probe_reports_unavailable_instead_of_falling_back_to_localhost`
  — a failed probe is `Unavailable`, not a change to `localhost`. Red against the old
  `check_all`-as-change path.
- `comm/src/who_am_i.rs::tests::probe_uses_upnp_after_the_http_sources_fail`,
  `address_check_reports_unchanged_changed_and_unavailable`,
  `address_check_canonicalizes_ipv6_before_comparing` — the classification arms.
- `comm/src/discovery/peer_table.rs::tests::update_last_seen_replaces_the_endpoint_for_the_same_node_id`
  — after restart with a new address, the peer table holds one entry for the node id, with the new
  endpoint.
- `node/src/runtime/dynamic_ip.rs::tests::unavailable_and_unchanged_probes_do_not_request_a_restart`
  — outage and unchanged probes keep watching.
- `node/src/runtime/dynamic_ip.rs::tests::a_confirmed_change_returns_the_old_and_new_addresses`
  — a confirmed change returns the old/new pair the supervisor-facing reason carries.
- `node/src/runtime/dynamic_ip.rs::tests::an_already_requested_stop_ends_the_watch_without_probing`
  — the stop word ends the watcher before a probe.
- `node/src/runtime/shutdown.rs::tests::a_requested_restart_resolves_the_wait_with_the_first_reason`
  — the restart latch, in both directions and with first-reason-wins.
- `node/src/configuration/configuration.rs::tests::dynamic_ip_is_accepted_without_host_and_refused_with_host`
  — the config gate; `a_setting_this_port_does_not_enforce_is_refused` remains the control for the
  other eight C143 keys.

The `main` drain arm that consumes `restart_requested` is thin glue with no unit harness, like the
existing fatal arm; the latch and the watcher outcome it consumes are both tested.

## Documentation

- `docs/src/node/validator-observer-setup.md` §3 adds dynamic IP, home hosts and public validators
  (WireGuard/static VPS recommended, DNS `--host`, `--dynamic-ip` with a restarting supervisor),
  §7 ties reachability to bonding, and §12 adds the checklist item.
- `docs/src/node/testnet.md` cross-references the public-validator reachability note.
- `defaults.conf`, `--dynamic-ip` help text and the `ProtocolServer` field document the new
  behaviour and the `--host` refusal.

## Commands run

```sh
cargo fmt --all -- --check
cargo test -p rchain-comm --lib who_am_i
cargo test -p rchain-comm --lib update_last_seen_replaces_the_endpoint_for_the_same_node_id
cargo test -p rchain-node --lib runtime::dynamic_ip
cargo test -p rchain-node --lib runtime::shutdown
cargo test -p rchain-node --lib configuration::
make check-docs
```

Results: comm `who_am_i` 10 passed; peer table test 1 passed; node `runtime::dynamic_ip` 3 passed;
`runtime::shutdown` 3 passed; `configuration::` 65 passed; `make check-docs` passed (links, counts,
inventory, mdbook). `cargo clippy` filtered to the changed files showed no new warnings; the full
`-D warnings` run is blocked by pre-existing lints in untouched `comm` files on this toolchain.
