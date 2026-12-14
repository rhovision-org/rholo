# ERTP comparison for #759 · 14 December 2026

[Source](https://github.com/rhovision-org/rholo/commit/dfdbab70063745ec90b8a181b3c121a53708f84f) · [Workspace CI](https://github.com/rhovision-org/rholo/actions/runs/49262716437) · [Formal gate](https://github.com/rhovision-org/rholo/actions/runs/49262713398) · [Decision thread](https://github.com/rhovision-org/rholo/issues/758)

[Results](results.json) contains the named outcomes from both ERTP runs, the separate sibling test, selected formal log lines, job links and source digests. The previous draft failed eight cases. The new run passed all 28 cases and the sibling test with zero ignored or filtered. The formal run passed all 448 Rust witnesses and the protocol corpus check.

The PR workflow tested GitHub's integration ref `192ac3e8` with parents `bf6a71ff` and `dfdbab70`. The manually dispatched formal workflow tested `dfdbab70` directly. The six recorded file hashes match both checkouts. The comparison base `c9465acd` is the common ancestor used to compare test sources. Each upstream test hash covers the Rust source from its test attribute through its closing brace and newline. The helper functions that select the contract are outside those hashes.

## Reproduce the runtime checks

At the source revision, run the following command.

```sh
cargo test --locked -p rchain-casper --test ertp --test ertp_merge_758
```

The public-purse test runs the same three zero-fee deploys against each issuer. It checks that a second purse with 4 units cannot redeem 5 from a pool of 10, that a spent payment cannot be deposited again, and that redeeming 3 leaves balances of 6 and 1 backed by 7. The direct caller separately splits 2 out of 5 and can redeem those 2 only once. These values are enforced by assertions in the linked source. The sibling case uses a Nat payment.

Production dispatch and the law register are unchanged. The three named calls are literal ledger sends in the test fixture. This run does not enforce a reduced production method set, prove reserve authority, cover every concurrent execution or qualify a release.
