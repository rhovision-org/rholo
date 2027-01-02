# C417 — a merge dropped the refund of a deploy that wrote its own payer's vault (issue #825)

## Defect

Issue #825: a deploy that transfers from its own deployer's vault was not refunded its unused
phlo. The sidecar carries the deploy body's write to that slot — after `pre_charge`, before
`refund` — and `compose_cost_accounting` skipped every move of the chain on a slot its own host
block won, assuming the value held the charge and the refund. Only the charge was inside it, so
the refund was dropped and the total supply fell by it.

Measured by jimscarver on a block with a transfer of 7, limit 500,000 and cost 801:

| | the block | after the merge | difference |
|---|---|---|---|
| payer | 999,999,192 | 999,499,993 | **-499,199** |
| payee | 1,000,000,007 | 1,000,000,007 | 0 |
| producer | 200 | 200 | 0 |
| staking vault | 601 | 601 | 0 |

The same mistake had other effects, each reproduced by a test before the fix: a later deploy in the
block by the payer or the payee was not charged to its vault while validators were still credited
for it; a transfer to the block's producer made the producer lose its fee; with several transfers
from one payer a block's older vault value could replace a newer one (a whole transfer was lost —
the chain's writes were ordered by deploy id, and by the chain's first ordinal rather than the
deploy's); and a payment that brought a vault back to exactly its pre-block balance after a charge
was dropped as "no change" by the Law 17e no-op filter.

**The failed-deploy half (fixed in the same change; issue comment 8311403361 left it open).**
`BlockIndex::apply` builds no chain for a failed deploy (the Scala's `filterNot(isFailed)`), so its
`cost_moves` were attached to nothing: a merge dropped its charge, its burn and the producer's fee
— the supply was unchanged, the deploy was free. Each failed deploy with non-zero moves now gets a
carrier `DeployChainIndex` with an empty event log and an empty state change (`deploys_with_cost`
names the deploy; `are_conflicting` over an empty index is false and `depends` needs an overlap),
so resolution is unchanged and the moves compose at the deploy's ordinal.

## The fix

Records which deploy in the block wrote each slot value (`CostMoves.ordinal`, `native_ordinals` on
`DeployChainIndex`, `NativeWriterAt` as the fold's winner) and adds exactly the moves that value
does not hold: in one block the pre-charge iff `w >= d` and the post moves (refund and
`pay_executor`) iff `w > d`; another block contains every move of a host it saw. The fold orders a
block's writes by the effect's deploy ordinal, and `effective_native_effects` keeps a write to a
slot this block's cost accounting moved. The rule is modelled in
`spec/Rchain/Casper/MergeAccounting.lean`: `composition_reaches_the_sequential_value` and the
decided counterexample `the_old_rule_loses_the_refund` (charge 500, refund 400 at ordinal 0 → the
old rule is 400 low). Decision:
[decision-record-825-cost-composition.md](../../../docs/src/contributor/decision-record-825-cost-composition.md).

## Tests

- `casper/tests/own_vault_cost_accounting.rs` (jimscarver, branch
  `claude/project-thread-19hspf`, commits `978341a13e` and `613dee90d9`): nine round trips —
  `plain_deploys_are_charged_their_cost` (the control),
  `a_transfer_from_the_deployers_own_vault_is_refunded`, `a_later_deploy_by_the_same_payer_is_charged`,
  `an_earlier_deploy_by_the_same_payer_is_charged_once`,
  `a_payee_that_deploys_later_in_the_block_is_charged`,
  `a_producer_that_is_paid_by_a_transfer_keeps_its_fee`,
  `the_last_writer_of_a_chain_is_the_last_deploy_and_not_the_largest_id`,
  `interleaved_chains_keep_the_last_write`, `a_payment_equal_to_an_earlier_charge_is_not_dropped`.
  Eight fail without the fix (the ninth is the control); all nine pass on this branch.
- `casper/tests/deploy_native_write.rs::a_merged_block_charges_a_failed_deploy` (added here): on the
  issue branch without the carrier chain it fails with
  `assertion left == right failed: the merged state of a lone block must equal the block's own post-state`
  (captured 2027-01-02); with the carrier chain it passes.

Runs on this branch (2027-01-02):

```
$ cargo test -p rchain-casper --test own_vault_cost_accounting --test deploy_native_write
test a_merged_block_charges_a_failed_deploy ... ok
test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 5 filtered out
test a_producer_that_is_paid_by_a_transfer_keeps_its_fee ... ok
... (nine tests) ...
test result: ok. 9 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out
```

## Non-claims

The evidence is the in-repo round-trip tests, not a run on a multi-validator network. The change
alters merged states, so every node of a network must take it together, and it does not replay a
chain that merged such a deploy under the old rule. A block's own post-state from `compute_state`
is unchanged. Failed deploys take no part in the conflict relation: only their cost-accounting
moves are composed.
