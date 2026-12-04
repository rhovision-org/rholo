# G655 runbook — forkless developer rewards on a local production genesis

**Scope.** Run the DevRewards service on a four-validator **production-genesis** devnet and prove the
gate's arms. This is a local-devnet witness, not mainnet-scale evidence.

**Status of the arm (updated 2026-12-04).** **G655 is `met`.** The full 18-arm census passes on a
four-validator production genesis plus one independent observer; the record is
`spec/audit/evidence/g655-forkless-devrewards-20261204/` (`verdict.json` = pass). The earlier
2026-11-24 run (`spec/audit/evidence/g655-forkless-devrewards-20261124/README.md`) measured the
service's first half; the 2026-12-04 run adds the four injected **service** crash arms (the live
driver is SIGKILLed at checkpoints and resumed from its journal, converging to exactly-once
balances), the per-validator protocol/finalized census, and the benchmarks, with
`tools/devrewards-experiment.py::run_gate` driving every arm rather than recording them `not-run`.

The command below is the earlier manual path; the census is one command:

```bash
python3 tools/devrewards-experiment.py run --image rnode:devrewards --skip-build \
  --prefix g655-d4 --grpc-base 42402 --http-base 42403 --admin-base 42405 \
  --validators 4 --observers 1 --out target/g655-d4
```

`run` exits 0 only when every required arm is `pass`; `not-run` is never a pass.

## Preconditions

- Docker with the node image built from the tree under test:
  `RNODE_IMAGE=rnode:devrewards tools/devnet.sh build --fresh`
- `rnode` CLI in the image; the devnet's four throwaway validator keys (published at the top of
  `tools/devnet.sh`) are the reserve signers and the attestors.
- 16 GB available; the four-validator default is the highest this runbook tests.

## Run

```bash
# 1. Production genesis: no --dev-mode, a 5% reserve, 2-of-2 over two validator keys, funded deployer.
RNODE_IMAGE=rnode:devrewards tools/devnet.sh up --validators 4 --fresh \
  --production-genesis --deployer \
  --developer-share 500 \
  --developer-reserve-keys <pub0>,<pub1> --developer-reserve-quorum 2

# 2. Finality.
tools/devnet.sh cli devnet-validator-1 last-finalized-block

# 3. The service is an ordinary deploy. Attestors = two validator keys, threshold 2.
python3 tools/devrewards_install.py --attestor <pub0> --attestor <pub1> --threshold 2 \
  > examples/devrewards/install.rendered.rho
tools/devnet.sh deploy devrewards/install.rendered.rho

# 4. Fund the treasury from the reserve (quorum transfer), register the beneficiary, build the
#    manifest, accept it, activate, claim. The exact deploy terms are in
#    `docs/src/node/developer-rewards.md`; the orchestration is
#    `tools/devrewards-experiment.py run`.
```

## Expected

- `up` prints a genesis accepted, four nodes, and the bootstrap's autopropose produces blocks.
- `last-finalized-block` prints a block before the 300 s deadline.
- The install deploy exits 0 and `@"devrewards/treasury-address"` holds a REV address.
- The experiment writes `verdict.json` with `"result": "pass"` **only** when every required arm is
  `pass`. Exit 0 means pass; 1 means fail or not-run; 2 means the harness could not start.

## NO-GO

- Any arm `fail` — stop; do not promote G655.
- Any arm `not-run` (including the independent observer, the restart drills and the benchmarks) — the
  gate is **not** met. `not-run` is not a pass.
- `check-mainnet-gates.py --check` not green, or the launch gate exiting anything other than 3 on the
  other open rows.

## Rollback

Stop the devnet: `tools/devnet.sh down --volumes`. This is a disposable local chain; there is no
chain state to restore. The reserve is held by the genesis-created `MultiSigRevVault`; if it was
funded in the run, the funds are on the disposable chain.

## What this does not claim

No mainnet-scale, timing or economic-soundness claim; no public validation; Docker is never sole
evidence (the Rust integration suites and the Python encoding tests are in the record). Promoting
G655 does not close #428 and does not authorize a mainnet date.
