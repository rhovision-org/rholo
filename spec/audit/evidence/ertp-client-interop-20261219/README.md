# Issue #735 client-side interop close-out

Evidence for the client half of #735. The on-chain half is PR #762, merged at
`e36203ab3130b887ed2133bd06a68c2c1069946c`: generic issuer ledgers and the nat/set/copyBag
lifecycle live in Rholang state, native REV reserve settlement remains, and Law 129 is tied to the
emitted corpus.

This pack records the additive HTTP/docs/test work in source commit
`0fb97ec3d48eddd98117ef5f62b93493c3a7e322` (the code commit before this evidence file). No ERTP
contract, consensus rule, state leaf, Rholang semantics or CapTP wire shape changed. No new Lean
law was added: Law 129 and its #762 corpus tie remain the formal home.

## Red/green relation

- **Before:** the default `POST /deploy` response was the only form, a JSON string containing
  `"Success!\nDeployId is: <hex>"`; `deploy-status` had no wait option; the served OpenAPI
  `DeployExecStatus` described flat objects while the wire emitted PascalCase variant wrappers; and
  there was no executable account of the remaining Agoric-shaped translations.
- **After:** the default deploy response is unchanged and `?response=structured` returns
  `{deployId, message}`; `deploy-status?wait=<seconds>` waits up to 30 seconds and returns the
  latest status on timeout; the OpenAPI schema describes the tagged wire and the new query
  parameters; the compatibility matrix and a local-validator transcript pin the client translations
  and the current bounded limits.

## Tests and results

- `raw/http.log` — `cargo test -p rchain-node --lib web::http`: **80 passed**. Covers structured and
  legacy deploy responses, unknown-query refusal, long-poll terminal/timeout behaviour, and the
  OpenAPI schema/query-parameter assertions.
- `raw/dto.log` — `cargo test -p rchain-node --lib deploy_wire_shape`: **2 passed**. Pins the
  externally tagged `DeployExecStatus` wire shape and `DeploySubmission` fields.
- `raw/client_compat.log` — `cargo test -p rchain-node --test ertp_client_compat -- --nocapture`:
  **1 passed**. Boots a local validator, submits a deploy through
  `POST /api/v1/deploy?response=structured`, checks the legacy default string, exercises
  `deploy-status?wait` while proposing the block, and runs the ERTP contract. The transcript
  asserts kit and amount tuple-to-record translations, `(true, value)` / `(false, reason)` replies,
  the #735 accessors, `receive`, `isLive` and `burn`.
- `raw/ocapn_par_value.log` — `cargo test -p rchain-ocapn --lib par_value`: **15 passed**, including
  `a_set_is_refused`, the evidence for the matrix's set-over-CapTP row.
- `raw/api_surface.log` — `cargo test -p rchain-node --test api_surface`: **1 passed**.
- `raw/fmt.log` — `cargo fmt --all -- --check`: exit 0.
- `raw/docs.log` — `make check-docs`: passed (links, inventory/counts, mdbook).
- `raw/clippy_changed.txt` — filtered Clippy output for the changed paths. The full
  `cargo clippy -p rchain-node --lib --tests --no-deps -- -D warnings` run is still blocked by
  pre-existing lints in untouched files; no warning is reported for the new compatibility test.
  The listed lines in the touched files are pre-existing code.

The transcript also corrects one stale detail in the #735 report: after #735/#762 the balance and
amount-returning methods answer `(true, (brand, value))`, not a bare `Int`; the matrix records the
current shape and the client no longer needs the bare-Int wrapper.

## Security and scope non-claims

- No consensus, block, Rholang, state-transition, identity, bonding or CapTP change. No new asset
  kind, state leaf, wire block or validator rule.
- The structured response is opt-in and preserves the default string; the long-poll is a bounded
  read over the existing status query and does not promise inclusion or change block timing.
- The compatibility matrix is a shape test, not a claim that `@agoric/ertp` runs unchanged.
  `displayInfo`, notifiers, recovery, arbitrary-precision `BigInt`, unforgeable amount values,
  CapTP set amounts and a typed copyBag wire form remain outside the surface.
- OpenAPI correction changes documentation only; the tagged status wire was already in use.

## Commands run

```sh
cargo test -p rchain-node --lib web::http
cargo test -p rchain-node --lib deploy_wire_shape
cargo test -p rchain-node --test ertp_client_compat -- --nocapture
cargo test -p rchain-ocapn --lib par_value
cargo test -p rchain-node --test api_surface
cargo fmt --all -- --check
make check-docs
```

No Lean build was run: no formal semantics changed.
