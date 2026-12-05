# rc-1-bond-leave-20261205-835117e

**Evidence locality.** `local-devnet`

## Scope

This is the `RC-1/bond-leave` arm at the frozen candidate source `835117ef4a63`. It answers whether a bond and a withdrawal settle, activate at an epoch boundary, pay after quarantine, and the settlement marker is retained.

## Provenance

| | |
|---|---|
| gate | `RC-1` |
| source | `835117ef4a6381e073c3b35e9f91aaa528ee5309` |
| binary | `0cdb37d96fc4c3ab5505bb6a443d30ef421f5fc8837fcc590c3e1118cd9a3ebe` |
| run | local `tools/release-check.py run`; no actions run |
| reference | not applicable (local arm) |
| packaged | `2026-12-05T15:33:26+00:00` |
| verdict | **PASS** |

Every file listed in `manifest.json` is hashed in `SHA256SUMS.json`. **`execution_proven` is
false**: the digests prove the bytes are the bytes, not that the run happened or that its verdict is
sound.

## Result

The claim test's own predicate returned **pass** over the run record. The raw record is `raw/claim.json`; the harness output and observations are under `raw/`. The run pins source `835117ef4a6381e073c3b35e9f91aaa528ee5309` and binary `0cdb37d96fc4c3ab5505bb6a443d30ef421f5fc8837fcc590c3e1118cd9a3ebe`. This arm shares the bond-leave campaign result with RC-2/validator-set and RC-4/returner.

## What this does not establish

A local-devnet measurement of this arm only. It is not the public/live arm, not a release authorization, not a go/no-go, and `execution_proven` is false: a digest chain proves the bytes are the bytes, not that the run happened. The host was shared with other builds while this ran; the reading is this run's, not a claim about an isolated host.

## Reproduce

From the frozen candidate worktree (clean tree, `rnode:local` revision label equal to `835117ef4a6381e073c3b35e9f91aaa528ee5309`):

```
python3 tools/release-check.py run --claim RC-1 --arm bond-leave --campaign-result target/rc730/bond-leave-campaign --out target/rc730/run/RC-1/bond-leave
```

Then `python3 tools/release-check.py record --claim RC-1 --arm bond-leave --record target/rc730/run/RC-1/bond-leave --into spec/audit/evidence/rc-1-bond-leave-20261205-835117e`.
