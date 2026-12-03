# Network architecture decision record

## Selectable execution tiers

This entry records the tier-selection boundary proposed in
[#688](https://github.com/rhovision-org/rholo/issues/688). A client can enter
directly at any tier by selecting the network where the operation should run.
Each tier provides its own execution and persistence boundary.

| Tier | Execution and authority | Operator reference |
| --- | --- | --- |
| Standalone | A local node executes against its own local state. A client can use the local deploy service from the start. | [Start a standalone node](../node/operating.md#start-a-node) |
| Community | An independently operated network uses its own genesis, validators, state and consensus. Its members operate the network on their own authority. | [Create a network](../node/validator-observer-setup.md#5-creating-a-network-the-genesis-master) |
| Mainnet | The production network is the tier for real REV, fees and settlement. Deployment and readiness follow the existing release gates. | [Mainnet release evidence](https://github.com/rhovision-org/rholo/blob/dev/spec/audit/release-campaigns.md) |

For a deploy at any tier, the client uses the selected network's deploy
service and signs in the target genesis domain. Reusing the same key preserves
caller identity. Each network accounts for state and balances independently. See
[native signed invocation](../node/shard-invoke.md) and the
[pre-genesis decision record](decision-record-688.md) for signing and token domains.

An operation persists on the selected network. Publication to another network
is a separate action targeting that network. Cross-shard atomic coordination
follows the [explicit transaction protocol](../formal/cross-shard-transactions.md)
within its documented scope.
