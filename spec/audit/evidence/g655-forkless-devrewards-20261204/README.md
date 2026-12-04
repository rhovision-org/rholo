# g655-forkless-devrewards-20261204

**Evidence locality.** `local-devnet`

## Scope

The G655 §7 census on a **four-validator production genesis** (no `--dev-mode`) plus one read-only
observer with reporting enabled, developer share 500 bp, a 2-of-2 reserve over validator keys 0 and
1, and a funded deployer. It answers the gate's pass condition: on the same binaries and genesis,
the developer reserve activates after genesis as ordinary deploys, one threshold-authorized payout
is settled to a deployer-named beneficiary from a manifest built by an **independent** observer,
injected service crashes converge to exactly-once balances, and every validator reports one
protocol identity and one finalized block.

The harness is `tools/devrewards-experiment.py run`; the live steps are `tools/devrewards_live.py`.
The four crash arms SIGKILL the live driver's process group at named checkpoints and resume it from
its fsynced JSONL journal; the chain's own `already accepted` / `already paid` guards make the retry
exactly-once.

## Provenance

| | |
|---|---|
| gate | `G655-FORKLESS-DEVREWARDS` |
| source | `b74939b317ab610a5675a6edcd05696c89488580` (image `GIT_HEAD_COMMIT`; the tooling commit that ran it is the PR head) |
| binary | `f8cb1cbecbe753d69a7a8de5841edf9006d703fd82ec1b47a6c66f56b2ef51b9` (`rnode:devrewards` image id) |
| run | local loopback run; no GitHub Actions URL exists for this arm |
| reference | this record; the census tooling is `tools/devrewards-experiment.py::verdict` |
| packaged | `2026-12-04T01:24:09+00:00` |
| verdict | **PASS** |

Every file listed in `manifest.json` is hashed in `SHA256SUMS.json`. **`execution_proven` is
false**: the digests prove the bytes are the bytes, not that the run happened or that its verdict is
sound.

## Result

`verdict.json` is `{"result": "pass", "failed": [], "not_run": []}` — **18 of 18 required arms**.
The measured readings:

| arm | reading |
|---|---|
| production genesis / zero-share control | accepted; a zero `--developer-share` is refused with the named reason |
| finality | a finalized block before the deadline |
| install | the install deploy landed and published `@"devrewards/treasury-address"` |
| reserve funding | the reserve's quorum transfer of **4535** (V0) + V1's confirm, after funding V1's own vault for pre-charge |
| inactive-pay-refused | a claim before activation refused `treasury inactive` |
| activation | 2-of-2 over `blake2b256("devrewards-activate-v1" ‖ treasuryAddress)` |
| claim-once | **125748** paid once; target balance 0 → 125748 |
| replayed-claim-refused | the same claim refused `already paid` |
| overclaim (negative control) | amount+1 refused `invalid proof` |
| conflicting-manifest-refused | a second manifest for the epoch refused `conflicting manifest` |
| independent observer (epoch 1) | Rust observer root `8efabd1a…22ba8`, digest `1e34a169…7b280`; Python builder identical |
| independent observer (epoch 2) | root `09b23825…fdb2c`, digest `9abd558a…f9390`; Python builder identical |
| restart-neither-duplicates-nor-loses | validator 3 stopped/started; finality advanced; balance unchanged through the restart |
| benchmarks | the identical no-op term cost **128 = 128** |
| protocol/finalized census | all four validators: one identity (`rholo node 0.1.0 (b74939b…)`, testnet, `/root`, same genesis hash) and the same finalized block `[174, aa61e64b…]` |
| service-crash-before-accept | killed before submission; the resumed run accepted exactly once |
| service-crash-after-accept-before-claim | killed after the accept, before the claim; the resumed run paid |
| repeated-crash-loop | two further kills before the claim; the resumed claim paid |
| payments-exactly-once-after-crashes | epoch-2 amount **386835**; balance 125748 → 512583 (+386835 exactly); a replay refused `already paid` |

`raw/` carries the verdict, both observer exports and manifest inputs, the node census (initial and
converged), the live-step results, and the crash journal with the killed checkpoints.

## What this does not establish

- One local loopback run on a debug image: no mainnet scale, timing, fee-market or
  economic-soundness claim. The reward algorithm's soundness and collusion resistance are not shown.
- `execution_proven` is false, as above.
- The treasury's funding is the reserve's 2-of-2 transfer plus a **stated** deployer top-up (the 5 %
  reserve is by construction a fraction of each burn and cannot cover the installer's own leaf).
- The crash arms kill the off-chain **service** (the live driver), not a consensus validator; the
  validator-restart arm is separate. A crash of a validator between a deploy and its reply is
  covered only by the restart arm's finality recovery, not by an injected SIGKILL of a node.
- Four validators are the largest topology this runbook tests; an observer is not a bond.

## Reproduce

```sh
RNODE_IMAGE=rnode:devrewards tools/devnet.sh build --fresh   # once, pinned above
python3 tools/devrewards-experiment.py self-test
python3 tools/devrewards-experiment.py run --image rnode:devrewards --skip-build \
  --prefix g655-d4 --grpc-base 42402 --http-base 42403 --admin-base 42405 \
  --validators 4 --observers 1 --out spec/audit/evidence/g655-forkless-devrewards-20261204
```

`run` exits 0 only when `verdict.json` is `pass`; `not-run` is never a pass. The image's node bytes
are source `b74939b317ab610a5675a6edcd05696c89488580`; the harness commits after it are in the PR.
