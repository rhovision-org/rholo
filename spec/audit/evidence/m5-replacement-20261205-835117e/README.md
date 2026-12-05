# m5-replacement-20261205-835117e

**Status: PENDING OWNER APPROVAL — the predicate passes; G428-M5 remains `blocked`. This record is not an approval, not a waiver, and not a launch authorization.**

**Evidence locality.** `single-host`

## Scope

The candidate-scoped replacement witness for G428-M5 (finalized state integrity and merge accounting). It asks whether a four-parent boundary merge on the frozen candidate classifies every conflict-scope chain exactly once, names a structural reason for every rejection, reports no unexplained rejection or unapplied kept effect, and lets the accepted effect be read back from the produced checkpoint; the contract half replays the committed on-chain Root install terms and the 820 boundary merge. It is in-process and Docker-free.

## Provenance

| | |
|---|---|
| gate | `G428-M5` |
| source | `835117ef4a6381e073c3b35e9f91aaa528ee5309` |
| binary | `0cdb37d96fc4c3ab5505bb6a443d30ef421f5fc8837fcc590c3e1118cd9a3ebe` |
| run | local `cargo test` and `tools/check-m5-replacement.py`; no actions run |
| reference | not applicable (candidate-scoped, in-process) |
| packaged | `2026-12-05T15:34:15+00:00` |
| verdict | **PASS** |

Every file listed in `manifest.json` is hashed in `SHA256SUMS.json`. **`execution_proven` is
false**: the digests prove the bytes are the bytes, not that the run happened or that its verdict is
sound.

## Result

All witnesses passed at the pinned source and binary. `n420_boundary_merge` ran 12 of 12 tests green; `n420_rcash_replay` ran 2 passed with its sequential single-block leg retained as the expected ignored falsifier; `tools/check-m5-replacement.py check` returned PASS with no problems. The witness ledger reports 5 conflict-scope chains (2 kept, 3 rejected), 0 final-scope rejections, 0 rejections without a conflict, 0 unapplied kept writes/datums/konts, and a readable kept effect. The checker's `self-test` (control plus nine mutations that must fail) also passed.

## What this does not establish

It does not replay the historical 840→841 merge and does not claim to; it names no incident deploy fate. It is not an approval of the replacement criterion, not a closure of G428-M5 (the row stays `blocked`), not a live or candidate-binary installation, and not a release authorization. The witness is a cargo integration-test binary compiled from the pinned source, **not** an execution of the pinned `/usr/local/bin/rnode`; the binary pin identifies the candidate artifact built from the same source. `execution_proven` is false: the digests prove the bytes are the bytes, not that the run happened. The host was shared with other builds while this ran.

## Reproduce

From the frozen candidate worktree with a clean tree:

```
M5_WITNESS_OUT=$PWD/target/m5/witness.json \
M5_SOURCE_SHA=835117ef4a6381e073c3b35e9f91aaa528ee5309 \
M5_BINARY_SHA256=0cdb37d96fc4c3ab5505bb6a443d30ef421f5fc8837fcc590c3e1118cd9a3ebe \
  cargo test --locked -p rchain-casper --test n420_boundary_merge
cargo test --locked -p rchain-casper --test n420_rcash_replay
python3 tools/check-m5-replacement.py check --witness target/m5/witness.json \
  --source-sha 835117ef4a6381e073c3b35e9f91aaa528ee5309 \
  --binary-sha256 0cdb37d96fc4c3ab5505bb6a443d30ef421f5fc8837fcc590c3e1118cd9a3ebe
```

## Approval

- Release owner (M5 replacement criterion): ____________________  date: __________
- Independent reviewer: ____________________  date: __________

Until both signatures exist, G428-M5 keeps its `blocked` status and the existing dated disposition.
