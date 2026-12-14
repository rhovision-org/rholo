# Pooled REV completed-effect refinement, December 14

PR head: 76f373b8514760feef4e3d99110f140f68f75bcc.
CI checkout reported by the log: 19959d887a4cc14c3e4007b7ac715ec08d8f2135.
Runtime: https://github.com/rhovision-org/rholo/actions/runs/49275167752/job/151603320335
Formal: https://github.com/rhovision-org/rholo/actions/runs/49275216500

The downloaded runtime.log and original SHA256SUMS were verified. The
observations file is a projection of the log, not an independently executed
runtime. Eight play/replay transitions agree; the intermediate live payment
is 4, then spent. Final purse balances are 6 and 1, reserve 7, sender 90,
payee 3. The focused test passed (1 passed, 28 filtered; 2.40 s), followed
by the successful full workspace job. The ten evidence controls passed
inside that test. local-blocked.log preserves the earlier Cargo cache failure.

This is an instrumented fixture with root-bound completed-effect reads.
Funding and payout intermediates in the model are abstract decompositions,
not sampled runtime roots. Refusals preserve the extracted accounting,
not the full root. No universal refinement, production deployment, reserve
authority or native interface decision follows. This directory is a retained
multi-source record, not a single-binary evidence-pack.py run pack.
