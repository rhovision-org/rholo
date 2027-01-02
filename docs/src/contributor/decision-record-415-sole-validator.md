# Decision record: a sole validator's block is final when it is made (C415)

**Status: proposed; the amendment to Law 125 and the implementation are in the same pull request.**

## Decision

The node's finalized read takes one more block: the newest block of the unbroken run up from genesis in
which every height holds one block, signed by the one validator that every block of the run names as the
whole active set (`DagRepresentation::sole_validator_tip`, `block-storage/src/dag/representation.rs`).
Everything it has seen is final with it.

## Why

A block is a vote, and a layer is finalized once about three more sit on top of it. On a one-validator
node that proposes only when a deploy arrives, nothing makes those blocks, so the newest deploys stay
unfinalized until somebody sends another. The public Playground runs this way: on 2027-01-02 its tip was
764 and its finalized block 761, with a deploy in each of the three blocks between.

The project owner asked for an answer that adds no empty blocks. On such a chain there is one:

- **The block already carries every vote.** Three more signatures by the same validator add no voter.
- **It cannot be merged away.** Whoever joins later is active only from a block that names it, so
  everything it signs descends from the whole run.
- **The read does not move back on an extension of the view.** The run ends before the first block that
  names anyone else, and is not resumed when they leave, because a sibling they signed while active may
  still arrive. From there the fringe decides. One case ends the run one height lower: a second block
  at the tip's own height. That is an equivocating sole validator — the fault the non-claim below names
  — and it is pinned by `a_second_block_at_the_tip_height_ends_the_run_lower`: a block once reported
  final at that height stops being read as final until the fringe picks it up.

All 765 Playground blocks (0 to 764) met these conditions when read on 2027-01-02: one block per height,
one validator throughout, no rejected deploy, and each block's pre-state equal to its parent's
post-state.

## Alternatives

- **Follow-up blocks by the lone validator.** Worked in a prototype, at about three empty blocks per quiet
  spell. Rejected by the owner.
- **`--autopropose`.** Empty blocks for ever.
- **Votes that are not blocks.** The general answer for a chain with several validators. It changes the
  wire and the finality rule and needs its own decision; it is not proposed here.

## Non-claims

- Nothing changes for a chain with two or more validators at genesis, the Testnet included: the run is
  empty there. Those chains still finalize by adding blocks.
- It is not protection from the validator itself. One that restores an old copy of its store can sign a
  different history, as it could before.
- A node that joined from a checkpoint and does not hold the chain down to genesis reads the fringe alone
  until its backfill arrives.
- The recorded fringe, block validation, block bytes, the wire, stored data and the checkpoint statement
  are unchanged. The frontier read and the walk's conditions are formalized in
  `Rchain.FinalityRead.sole_validator` (with the fringe-only and run-ignoring mutants); that a later
  block descends from the run rests on the height rule for valid blocks and is tested in Rust rather
  than modelled as parent linkage in Lean.

## What reads it

Everything that reads the finalized block: settlement, `last-finalized-block`, `is-finalized`, the
exploratory read, the outbox, the proposer's distance-from-finality bound, and the reset anchor. A
reset on such a chain keeps the block the read names at the time; a second block at the tip's height
still ends the run one height lower.

Two readers stay on the recorded fringe on purpose and are not moved by this decision:
`current_checkpoint()` (`casper/src/api/block_api_impl.rs`, the checkpoint anchor) and
`finalized_fringe_response` (`casper/src/engine/node_running.rs`, the state-transfer handout). On a
sole-validator chain a checkpoint therefore still anchors at the fringe member, not at the new tip.
