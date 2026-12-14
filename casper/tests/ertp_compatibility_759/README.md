# Public REV payment compatibility and zero redemption (#759)

Finding 6 is a contract-boundary decision, not just an omitted test.
Run identical public funding and withdrawal calls against the shipped
genesis ERTP and the experimental pooled fixture. Extract the actual
public payment ledger token. Exercise native balance, isLive, revRedeem
and revWithdraw on that token; then deposit the same payment through
the public issuer and refuse a duplicate deposit. Read the native
holding and vault balances from the resulting committed state.

Expected differential: shipped ERTP supports those direct native calls;
the pooled fixture's local token does not name a native holding. Native
redemption and split must not move funds in the pooled case. Both arms
must account for the outstanding claims and conserve the funded REV.
A passing differential test establishes the incompatibility, not parity.
The pooled design therefore cannot replace shipped REV ERTP as a
drop-in compatible implementation unless the architecture decision
explicitly permits that narrower contract or chooses a compatible
representation. Retaining raw revWithdraw alone is insufficient to
make issuer-local tokens native holdings. Do not expose the private
pool or create shadow holdings (double claims on the same reserve).

Finding 7 is a local behavior correction. A zero redemption on a valid
purse with a string destination now returns its unchanged balance
without requiring a previously funded pool. Test fresh, funded other
purse, funded selected purse and drained purse against shipped ERTP;
read reserve, sender and payee balances after each prefix. This checks
public reply and value semantics, not identical native leaf creation,
event traces or Phlo. Nonzero settlement still calls native revRedeem.
Invalid amount semantics and false merge conflicts are separate review
findings, not resolved here.

No change to production genesis, dispatch, or the law register. All
observations are disposable fixture tests. Historical benchmarks and
previous raw evidence remain scoped to their original source hashes.
