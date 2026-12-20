# Hardening contract suite

`manifest.json` declares closed Rholang protocols that must be true under both join-cleanup
policies. Contracts send string tokens to `@"__hardening_collector__"`; the runner reads that
channel plus any declared data or waiter counts from the final state, then runs the same program
through fresh replay and requires the committed state root to match.

An outcome has exactly one of:

- `exact`: the complete multiset of collector tokens;
- `one_of`: permitted complete multisets for genuinely nondeterministic selection.

Optional observations:

- `data`: channel name to multiset of expected string or integer data;
- `waiters`: channel name to expected waiting-continuation count.

`preserve` is required. `legacy` records historical cleanup behaviour and defaults to `preserve`
when the policy makes no difference. A corrected case whose `legacy` outcome differs is a negative
control: `the_suite_detects_the_known_765_cleanup_defect` runs the #765 case against the corrected
expectation under `Legacy` and requires it to fail.

Cases run with a fresh in-memory runtime, a fixed seed and a reduction-step budget. Elapsed time is
not an assertion. The same manifest is run through block play, validation replay and reporting by
`casper/tests/hardening_blocks.rs`. Add a contract under `cases/`, declare it in the manifest, and
run:

```sh
cargo test -p rchain-rholang --test hardening
cargo test -p rchain-casper --test hardening_blocks
```
