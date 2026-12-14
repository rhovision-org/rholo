# Patrick review findings 2 and 3: runtime evidence

PR head: b1dda48a8181ebb61b9549f03684e4c4bbccf2f9.
CI checkout reported by log: 0391da5abbca872a6b405c7e67bb5422efda7e22.
CI: https://github.com/rhovision-org/rholo/actions/runs/49283330943
Runtime job: https://github.com/rhovision-org/rholo/actions/runs/49283330943/job/151631670514

All five main jobs passed. The original artifact checksum was verified.
Four focused tests passed (refinement 3.13s; reset 4.17s; enumeration
0.75s; history-backed boundary 1.16s); each selected one test with 29
filtered. Full workspace tests passed in the same job. Two independent
replicas performed six cross-root resets each, following indices
2,1,0,1,2,3 over four distinct roots. The actual candidate Nat brand
had native total zero after mint and deposit in an uncheckpointed
runtime; a later same-brand native mint control returned seven.
The separate history-backed enumeration refusal is not a total.
The local Cargo cache failure is preserved.

The direct-runtime diagnostic replaces only fixture registration with a
test handle; it is not a production genesis or consensus proof. Reset
checks are for the observed fixture histories. No merge or deployment.
The prior evidence-only commit's CI was cancelled when this revision
was pushed; the cancellation is not retroactively a pass.

The original runtime log is retained byte-for-byte in runtime.log.gz.
Recover it with gzip -dc runtime.log.gz > runtime.log, then run
sha256sum -c SHA256SUMS. The original checksum file is unchanged.
