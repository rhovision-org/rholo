# Patrick review findings 1 and 10: DAG merge and genesis replay

PR head: 6af6395d477be231744a35332c586a0aa59af909.
CI checkout reported by log: 8456cff9585776ec3bcdb8d926c81d64eb06399f.
CI: https://github.com/rhovision-org/rholo/actions/runs/49290253684
Runtime job: https://github.com/rhovision-org/rholo/actions/runs/49290253684/job/151655534121

All five main jobs passed. Original artifact checksum and all three source
file hashes were checked against the PR head. The five focused tests passed:
refinement 4.19s, reset 5.31s, enumeration 0.94s, history-backed boundary
1.49s, sibling merge 6.54s. Full workspace tests passed in the same job.

Two independent DAG/runtime stores have different first-arrival merge
observations (7,0) and (0,7), then converge after both siblings arrive.
Four forced replay fallbacks reproduce the original mergeable and native
sidecars; four cache evictions are checked by a warm hit, empty-store miss
and reconstruction. Both stored genesis bodies replay to the same root.
Final root: 306807feba68b3d8da5f911e2dcd0b99f1565f4f593c35adb72a95a92721e276.
Left deposit rejected; right accepted; exactly seven units in the right
purse, original payment spent. The test also compares full rejection sets.

This is bounded in-memory fixture evidence using synthetic block identities,
not network admission, consensus finality, or a universal merge proof.
No production genesis, native dispatch, or law-register modification.
The original local dependency-cache failure is preserved.

Recover the byte-identical log with gzip -dc runtime.log.gz > runtime.log,
then run sha256sum -c SHA256SUMS. observations.json is a projection of
the observed log, not an independent runtime execution.
