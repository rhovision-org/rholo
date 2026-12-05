# Release campaign runbook — 2026-12-05

The operator sequence for a measured local campaign under
[`release-campaign-protocol-20261205.md`](../release-campaign-protocol-20261205.md). A campaign is
not a qualification and not a release authorisation.

## Preconditions

1. The freeze commit is on `origin/dev` (or the stack is recorded explicitly) and the tree is
   clean.
2. Build once at the freeze: `tools/devnet.sh build`. The image's
   `org.opencontainers.image.revision` label must equal `git rev-parse HEAD`; record the image ID,
   in-image `/usr/local/bin/rnode` digest and `/version`.
3. No devnet residue: `docker ps -a` must show no `bondleave-*`, `acceptance-*`, `stall-*`,
   `restartload-*`, `releaserc3-*`, `n457join-*`, `m2cap-*` or `rc7mix-*` container. Remove an
   orphan with `docker rm -f`, its network and its volumes; verify the ports are free.
4. `load1 <= max(4, 0.5*nproc)` on the host. The campaign refuses above it.
5. One campaign at a time: `target/release-campaign.lock` must be free.

## Run

```sh
python3 tools/release-check.py campaign \
  --attempts 3 \
  --campaign-id <freeze7>-<YYYYMMDD>-01 \
  --out target/campaign/<campaign-id>
```

The runner sets `RELEASE_CAMPAIGN=1` for every arm, so each arm's preflight re-checks load, image
label, clean tree and residue. Groups (a shared campaign counts once): RC-1/local, RC-2/local,
RC-2/stall + RC-3/stall, RC-3/local, RC-4/local, the bond-leave campaign (RC-1/bond-leave,
RC-2/validator-set, RC-4/returner), RC-5/local, RC-5/transport, RC-6/local. RC-7/local is not
measurable without the operator's prior image and is recorded `precondition`.

## Outcomes and abort policy

- Every attempt is retained under `target/campaign/<campaign-id>/attempt-N/<claim>/<arm>/`.
- `PASS` requires all three attempts `PASS`; any `FAIL` quarantines the arm.
- An `ENVIRONMENT` or `HARNESS_ERROR` aborts the campaign. Fix the environment, then restart at
  attempt 1; an aborted attempt is never counted as a pass.
- The summary is `target/campaign/<campaign-id>/campaign.json`: outcomes, durations,
  `attempts_safe`, `flakiness_rate` and the abort record.

## Close-out

1. Pack only arms with `attempts_safe == attempts_planned == 3`; `evidence-pack.py verify
   --require-pins`.
2. Regenerate the tracker (`tools/build-mainnet-gates.py`); `check-release-campaigns.py --check`.
3. Record the candidate, the windows, the attempts and the non-claims. Do not infer any public,
   live or operator arm from a local run; do not edit a register status or disposition.
