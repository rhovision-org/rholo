# Decision record: the merge composes a cost move only when the winning write does not contain it (C417, issue #825)

**Status: proposed; the implementation is in the same pull request. Merging it accepts this record.**

## Decision

A deploy's cost accounting is composed by the merge in two phases, and a move is skipped only when
the fold's winning native write for that slot already contains it:

- **pre-charge** — deployer vault `−charge`, staking vault `+charge`; contained iff the winning
  write is by the same block at deploy ordinal `w` with `w >= d` (the deploy's ordinal is `d`), or
  by a block that saw the host block;
- **post** (refund and producer payment) — deployer vault `+refund`, staking vault
  `−refund − payment − reserved`, executor vault `+payment`, reserve vault `+reserved`; contained
  iff `w > d`, or the winning block saw the host block.

`w == d` is a write by the deploy's own body: it ran after `pre_charge` and before `refund`, so it
contains the charge and not the refund.

The merge records which deploy wrote each slot's surviving value (`native_ordinals` on the chain,
`CostMoves.ordinal`, the fold's `NativeWriterAt` winner), orders a block's writes by the deploy that
made them (not by deploy id or the chain's first ordinal), and `effective_native_effects` keeps a
write to a slot this block's cost accounting moved, so a payment that restores a vault to its
pre-block balance is not dropped as "no change".

A failed deploy's cost moves also compose. A failed deploy has no deploy chain, so its moves used
to be attached to nothing; they now ride a carrier chain with an empty event log and empty state
change, kept or rejected with its host's chains and given no conflict or dependency edge.

## Why

Issue #825: a deploy that spent from its own deployer's vault — a `revVault` transfer, a `bond`, a
`delegate` — was not refunded its unused phlo. The sidecar carries the deploy body's write to the
slot (after the charge, before the refund) and the old rule skipped every move of the chain on a
slot its own host block won, so the charge stayed inside the value and the refund was dropped;
total supply fell by it (transfer 7, limit 500,000, cost 801 → the payer's balance fell by 499,199
more than the block did).

The same mistake also: skipped the charge of a later deploy in the block by the payer or the payee
while still crediting validators; made a producer paid by a transfer lose its fee; let an older
vault value replace a newer one when several transfers from one payer met (a whole transfer lost);
and dropped as "no change" a payment that brought a vault back to exactly its pre-block balance
after a charge. And a failed deploy's charge and burn, which the block charges, were dropped by the
merge entirely because a failed deploy has no chain.

## Alternatives

- **Post-window sidecar values.** Have `drain_native` attribute a deploy's own write as the slot's
  end-of-window value (after its refund and producer payment), then skip all moves up to and
  including the winner ordinal. Rejected: it changes what a stored sidecar means, so existing
  sidecars would have to be re-indexed, and the merge still needs the winner's ordinal.
- **Carry cost accounting in the block sidecar again.** Rejected: restores the universal
  `pos:vault` overlap with every concurrent sibling that C207 removed, which rejected whole blocks
  and lost user deploys' own writes.
- **Attach a failed deploy's moves to its block's `CloseBlock` chain.** Rejected: the close chain
  is consensus-mandated and never droppable (C344), so an unfunded failed-deploy charge would halt
  every proposal instead of being rejected with the chain; a carrier chain keeps the normal
  rejection path.
- **Index failed deploys like ordinary deploys.** Rejected: their event logs are reverted and
  untrustworthy; only the cost-accounting moves are real.

## Activation

This changes the merged state of a scope: a node without the fix computes a different state for a
scope containing a block whose deploy body wrote a cost-accounted slot or that carries a failed
deploy. **Hard fork, #51 category A**: every validator of a network takes it in a lockstep
upgrade, and it does not replay a chain that merged such a deploy under the old rule (Testnet
would need a fresh genesis or a start from a checkpoint after the last affected block — not tried).
No new genesis is needed for a chain with no such merge in its history, and a block's own
post-state from `compute_state` is unchanged. The `pre_charge` affordability guard and the fee
split are unchanged.

## Law register

Law 97c is amended in place: its statement gives the phase/ordinal rule and the neighbours; the
model in `spec/Rchain/Casper/MergeAccounting.lean` gains `Phase`, `OrderedMove`, `beforeBody`,
`afterBody`, `composition_reaches_the_sequential_value` (the composed value reaches the sequential
value) and `the_old_rule_loses_the_refund` (the decided counterexample: charge 500, refund 400,
residual 400). The Rust witnesses are the `own_vault_cost_accounting` round trips and the failed
deploy's `a_merged_block_charges_a_failed_deploy`. The finding is C417, pass §201.

## Non-claims

- No live-network measurement is made here; the evidence is the in-repo round-trip tests.
- Failed deploys take no part in the conflict relation: only their cost-accounting moves are
  composed.
- Permissionless `bond`/`delegate` full-path tests are not added; the unit rule covers the staking
  vault write.
- The `pre_charge` guard's refusal path and the developer reserve's share are unchanged.
