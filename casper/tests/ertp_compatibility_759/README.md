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
See findings 8 and 9 below.

No change to production genesis, dispatch, or the law register. All
observations are disposable fixture tests. Historical benchmarks and
previous raw evidence remain scoped to their original source hashes.

## Finding 8: invalid settlement amounts

Negative, non-integer string and promoted BigInt amounts are forwarded to
the existing native settlement parser, before a state cell is removed or
any funds can move. Both revFund and revRedeem must fail the deploy, with
the same native error category and no reply, rather than return a local
refusal tuple. Public withdraw validates a branded amount pair separately
and retains its existing refusal semantics. The differential checks six
bad deploys per implementation, then reads the unaffected purse and
vault balances. This does not claim equivalence for every malformed input.

## Finding 9: false conflicts

The fixture now uses peeks for balance and isLive instead of consuming and
re-emitting the accounting cells. isLive touches only the payment bucket.
The sibling test compares reconstructed old linear reads with the new
peek reads, using actual block/DAG merge and output observations. A separate
pair deposits distinct live payments into distinct purses: the remaining
shared accounting cell can reject an otherwise independent write. The
existing competing-deposit test still requires rejection of a real double
spend. CI requires all three cases, including the known independent-write
limitation, to be explicitly observable. This is not a general claim of
serializability or conflict freedom; read/write interactions and independent
writes need further architecture work. Per-holder state plus a conservation
protocol would change the refinement model and benchmark basis; do not
mark the pooled design a drop-in production replacement or infer a Phlo
improvement from these tests. No new benchmark measurement is claimed.
