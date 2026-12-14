# Committed-effect refinement witness for the pooled REV fixture

The source fixture is unchanged. The test installs an explicitly instrumented
copy in an isolated in-memory RuntimeManager; the only additions to its
installation source expose the private issuer-cell, bucket and pool identifiers
to the host-side test. Never use this source on a deployed network. It reveals
capabilities deliberately confined to the test. Roots are of the instrumented
fixture, not a claim of root equality with the uninstrumented candidate.

The test reads the exact committed root with a fresh play fork. It enumerates
the complete purse map and all sixteen live/spent bucket maps. It reads the
native pool holding by its original private token and the native reserve,
sender and payee vault balances. Missing or multiple required cells fail.
Payment identities are compared by their hashed unforgeable identifiers, and
the withdrawn wrapper's actual ledger token must match the map entry.
The completed-effect boundary requires the serialized issuer cell to be present,
all bucket cells to be present and supply, native pool and reserve to agree.
The source consumes the issuer cell while settling; unresolved settlement gaps
are refused. Funding and payout are zero at these scoped, completed boundaries;
they are not independently observed during the native call.

Each call uses a distinct committed root, result channel and deterministic RNG.
The runtime's normal play and strict replay paths must return the same root,
and observations are re-read at that root. Refused application calls must
preserve the entire extracted accounting state; they need not preserve the
root, because result channels are committed too. The fixture uses the existing
zero-fee test identities and does not establish public admission/signature
validation, exclusive native reserve authority or consensus finality.

The identity-sensitive transition check also constructs connected paths in
RevSettlement.Pooled.Move (rev-settlement-spec@13a2b89). Fund/credit and
earmark/pay are abstract decompositions of a completed operation, not claimed
intermediate runtime snapshots. A change of selected purse is explicit.
The arithmetic path is checked separately from the identity maps; it is not
a new universal Lean proof. The result is a bounded refinement witness for this
instrumented sequence if and only if the test actually passes.

Run from repository root:

    cargo test --locked -p rchain-casper --all-features --test ertp pooled_rev_committed_runtime_refines_accounting_history -- --nocapture

The CI log includes root-bound snapshots, connected model paths, and the final
negative-control marker. A failed test attempt is retained as an artifact.
