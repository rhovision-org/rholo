# Findings 6 and 7 — direct native compatibility and zero redemption

PR head af72bafeac64a417a3bc1e98bdda9226feae2894.
CI checkout 310da8530a86cf23765c3c3dde720ec79a3ef6cf.
CI https://github.com/rhovision-org/rholo/actions/runs/49298164168
Runtime job https://github.com/rhovision-org/rholo/actions/runs/49298164168/job/151683034306

Five main CI jobs passed. Artifact and five logged source hashes verified
against the PR head. Seven focused tests passed; zero redemption 3.71s,
direct compatibility 1.54s. Full workspace tests passed.

Both implementations return the same zero-redemption balances before
funding, after funding another purse, on a funded purse, and after
draining. Final sender/payee/reserve are 90/10/0. Value and reply parity,
not identical native writes or event traces.

Direct native operations on the actual public withdrawal token succeed
on shipped ERTP, but fail on the pooled fixture. Shipped left/right/split/
payee/reserve are 6/1/1/2/8; pooled 6/4/0/0/10. Both conserve the 100
units including sender 90. The original payment is deposited once.
This PASS establishes a difference, not native compatibility. Finding 6
requires an explicit architecture choice under #758; preserve the
shipped baseline until that decision. Finding 7 is fixed in the fixture.
No production changes. Historical measurements remain scoped to
their original source hashes. Local offline dependency failure retained.

Recover raw bytes with gzip -dc runtime.log.gz > runtime.log;
then sha256sum -c SHA256SUMS. observations.json is a log projection.
