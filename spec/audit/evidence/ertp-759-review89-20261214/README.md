# Findings 8 and 9 — invalid settlement and false conflicts

PR head 3471d80129c53d3a36405affeffa6a62b648d806.
CI checkout 268458de47cfa7b5aa6410a48210d8322eba9a01.
CI https://github.com/rhovision-org/rholo/actions/runs/49305740140
Runtime job https://github.com/rhovision-org/rholo/actions/runs/49305740140/job/151709568379

Five main jobs passed. Artifact checksum and five logged source hashes
verified against PR head. Eight focused tests passed, including invalid
settlement in 1.48s and the expanded merge witness in 7.61s. Workspace
tests passed. Earlier zero redemption and interoperation tests reran.

Six invalid settlement deploys per implementation fail without replies;
purse/reserve/sender/payee remain 10/10/90/0. Negative, string and promoted
BigInt amounts exercised on both settlement verbs.

Old consume/re-emit read control rejects one sibling. Peek reads accept
both, preserving both payments live. Independent writes still reject
one: left/right 0/11, first payment live (7), second consumed, total 18.
The competing-deposit witness still rejects one true double spend and
converges in both orders. This is bounded fixture evidence, not a
universal conflict-free or serializability proof. Finding 9 is partially
mitigated; shared accounting state still limits independent writes.
Finding 6 remains a verified interoperability decision constraint.
No production genesis, native dispatch or law-register modification.
No fresh benchmark or production qualification claimed.

Recover byte-identical raw log with gzip -dc runtime.log.gz > runtime.log,
then sha256sum -c SHA256SUMS. Observations are a projection of the log.
The local offline dependency failure is retained.
