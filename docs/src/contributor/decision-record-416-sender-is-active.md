# Decision record: only an active validator may make a block (C416)

**Status: proposed; the implementation is in the same pull request. Merging it accepts this record.**

## Decision

A block is valid only if a highest block it justifies names its sender with positive stake
(`validate::sender_is_active`, `casper/src/validate.rs`). "Highest" means of the greatest height among
its justifications; where several share it, one is enough.

- No highest parent names the sender: `sender-not-active`, permanent, not slashable. Checked before the
  deploy signatures and the replay.
- The only ones that do failed validation on this node: `sender-unverified`, a divergence the restoring
  rule can clear. Reported only after the block's own faults, which are the same on every node.

A validator that its round does not name yet builds on the newest messages
(`DagMessageState::parents_for_active_sender`, `block-storage/src/dag/message_state.rs`).

## Why

`validate` proved that the sender signed the block, never that it may make one. A well-formed block from a
key with no stake was replayed and stored by every node that received it.

## Alternatives

- **Any parent.** A retired validator passes by citing an old block beside the newest one.
- **Every parent.** Refuses honest blocks whose parents straddle the block that activated the sender.
- **The newcomer waits for the next round.** With a third of the new stake or more, the round cannot
  close without it, so neither moves and finality stops at the activation.
- **One permanent refusal.** A node that had wrongly failed a parent kept refusing every later block after
  the parent recovered.

## Activation

This changes block validity: a node without the rule accepts a block that a node with it refuses. Every
validator of a network therefore takes it together, as a coordinated restart on the same data; no new
genesis is needed for the two public networks, because the rule
[refuses none of their blocks](https://github.com/rhovision-org/rholo/tree/dev/spec/audit/evidence/c416-sender-scan-20270102).
There is no activation height: until every validator of a network runs the rule, an outsider's block can
split it. When each network takes it is its operator's decision.

## Law register

No law statement changes here. The finding is filed as `candidate:only-a-validator-makes-blocks`. Law 16d
is about the bonds cache and does not state this rule. Giving it a row, with a Lean statement, mutant and
falsifier, is a separate step.

## Non-claims

- A retired validator can still extend blocks from before it retired. Such a block looks the same as an
  honest late one.
- It does not stop an active validator from signing two blocks; that is the equivocation handling.
- Blocks already stored are not checked again.
- The joining path is tested against the node's own parent selection and finalizer, not on a live network.
