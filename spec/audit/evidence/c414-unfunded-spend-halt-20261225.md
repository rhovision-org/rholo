# C414 — an unfunded charge in a real block halted every proposer (#789)

## Defect

An account is funded in one block and deploys before that funding is final. When the merge sets the
funding block aside, the base holds nothing for the account, and `compose_cost_accounting` refuses
the charge. `MergeScope::merge` then tried to drop every chain of the spender's host block. That
always includes the block's `CloseBlock` chain, which may not be dropped (C344), so the merge failed.
The inputs are stored blocks, so every validator fails the same way and a restart does not help.

Testnet's logs and blocks 15 and 17 on
[#789](https://github.com/rhovision-org/rholo/issues/789) show the same error: block 15 funds the
account, block 17 carries its deploy at cost 98,686, and the refusal reads `current 0 delta -98686`.
That is consistent with this mechanism. It is not a replay: the archived blocks have not been used to
show that the funding block was set aside, or what the close chain of block 17 depends on.

## Observed locally, 2026-12-25

Four native validators on loopback, 250 stake each, epoch length 10, `--propose-on-deploy`, each
peered with the other three. The load funds a fresh account and deploys from it after a short delay.

| Run | Build | Result |
|---|---|---|
| Load at 0.3 s delay | `c3e15ee8` | all four stop with the cost-accounting refusal at tip 38, finalized 34 |
| Restart on that data, one deploy | `c3e15ee8` | refuses again; tip stays 38 |
| Restart on a copy of the same data, one deploy | `c3e15ee8` + fix | all four reach tip 45, finalized 41 |
| 28 rounds, delays 0 to 1.5 s | `c3e15ee8` + fix | no refusal; all four at tip 136, finalized 132 |
| 18 rounds, balances read on two nodes | `c3e15ee8` + fix | no refusal; every account kept its funding |
| Restart on another copy of that data, one deploy | `6aeab209` + fix | all four reach tip 45, finalized 41 |
| 21 rounds, balances read on two nodes | `6aeab209` + fix | no refusal; every account kept its funding; all four at tip 108, finalized 104 |
| 25 rounds in which the new account's deploy calls `fundPot` or an untrusted `bond` | `6aeab209` + fix | no refusal; 13 `fundPot` calls read back as successful; tip 215, finalized 211 |

In the 18-round run, 9 deploys were recorded in a block as errored, `preCharge: insufficient funds`:
they ran before their funding was visible to that proposer. That is the ordinary refusal and this
change does not alter it.

## Witness

The three regression arms are adopted from @aixaria0's independent repair of the same defect
([`e244e551`](https://github.com/rhovision-org/rholo/commit/e244e5517df0f5d00401bb9422ee1f4e0faa9afd)).

- `unfundable_spender_preserves_independent_same_host_system_and_user_chains`: the spender's block also
  hosts a user chain and a close chain, each with its own native write. Exactly the spender is
  rejected, both writes survive, and neither the staking vault nor the producer is credited. The
  previous code fails here with `cost accounting would take a vault to -500`.
- `unfundable_spender_with_dependent_system_chain_still_refuses_merge`: a close chain that depends on
  the spender still refuses the merge, through the merge path.
- `a_spend_whose_funding_chain_lost_is_rejected_rather_than_halting_the_merge`: the C405 arm, unchanged
  in shape, now with the exact rejected set.

## Non-claims

A trusted `bond` from a newly funded account was not tried.

The four hosts were one machine. The Testnet restart has not been observed. A close chain that itself
depends on the unfundable spender still refuses the merge, as C344 requires. The rule that sets the
funding block aside is unchanged.
